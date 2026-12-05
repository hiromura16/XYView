use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::*;

mod plan;
mod recycle;
pub(crate) mod times;
mod transfer;
pub(crate) use plan::{CollisionPolicy, plan_drop};
pub(crate) use plan::{
    PhotoSetAction, PhotoSetFile, PhotoSetKind, photo_set_files, photo_set_key, plan_photo_set,
};
pub use plan::{Plan, plan, plan_renames};
pub(crate) use plan::{ReservedPreview, preview_reserved_moves, preview_reserved_moves_while};
pub(crate) use plan::{plan_copy_with_suffix, plan_import};
use transfer::{StagedCopy, Transfer};

pub(crate) fn quarantine_folder(root: &Path) -> PathBuf {
    root.join("quarantine")
}

#[derive(Clone)]
pub enum Request {
    Move {
        sources: Vec<PathBuf>,
        destination: PathBuf,
    },
    Copy {
        sources: Vec<PathBuf>,
        destination: PathBuf,
    },
    Quarantine {
        sources: Vec<PathBuf>,
        root: PathBuf,
        reason: String,
        session: Option<QuarantineSession>,
    },
    Recycle(Vec<PathBuf>),
    Rename {
        source: PathBuf,
        name: String,
    },
    RenameFolder {
        source: PathBuf,
        name: String,
    },
    CreateFolder {
        parent: PathBuf,
        name: String,
    },
    Undo,
    UndoItem {
        item: HistoryItem,
        alternate_folder: Option<PathBuf>,
    },
    RestoreQuarantineBatch(HistoryItem),
    RestoreQuarantineSelection {
        items: Vec<HistoryItem>,
        alternate_folder: Option<PathBuf>,
    },
    Recover,
    Apply(Plan),
}

#[derive(Clone, Copy)]
pub struct Options {
    pub cross_volume: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { cross_volume: true }
    }
}

#[derive(Default)]
pub struct Report {
    pub changes: Vec<Change>,
    pub copies: Vec<(PathBuf, PathBuf)>,
    pub created: Vec<PathBuf>,
    pub recycled: Vec<PathBuf>,
    pub error: Option<String>,
    pub(crate) import_reference: Option<crate::intake_check::ImportReference>,
    pub(crate) catalog_files: Vec<(PathBuf, bool)>,
}

#[derive(Debug)]
pub struct Change {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub folder: bool,
}

#[derive(Clone)]
pub struct HistoryItem {
    moved: Move,
    started: Option<u64>,
}

impl HistoryItem {
    pub fn source(&self) -> &Path {
        &self.moved.source
    }

    pub fn destination(&self) -> &Path {
        &self.moved.destination
    }

    pub fn bytes(&self) -> Option<u64> {
        self.moved.bytes
    }
}

pub struct HistoryBatch {
    pub date: Option<String>,
    pub quarantine_reason: Option<String>,
    pub quarantine_session: Option<QuarantineSession>,
    pub items: Vec<HistoryItem>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct QuarantineSession {
    pub id: String,
    pub name: String,
}

impl QuarantineSession {
    pub(crate) fn unsaved(name: &str) -> Self {
        let date = Started::now().date;
        Self {
            id: format!("review-{:016x}", fastrand::u64(..)),
            name: format!("{name} · {date}"),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Quarantine {
    pub reason: String,
    pub session: Option<QuarantineSession>,
}

pub struct HistorySnapshot {
    pub batches: Vec<HistoryBatch>,
    pub pending: Option<(PathBuf, PathBuf)>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Started {
    id: u64,
    date: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quarantine_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quarantine_session: Option<QuarantineSession>,
}

impl Started {
    fn now() -> Self {
        let time = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let date = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
        );
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos() as u64);
        Self {
            id,
            date,
            quarantine_reason: None,
            quarantine_session: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Identity {
    volume: u64,
    file: [u8; 16],
    created: i64,
}

#[derive(Clone, Deserialize, Serialize)]
struct Move {
    source: PathBuf,
    destination: PathBuf,
    id: Identity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result_id: Option<Identity>,
    #[serde(default)]
    folder: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_before: Option<Registration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_after: Option<bool>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Registration {
    explicit: bool,
    included: bool,
}

struct CatalogTracking {
    before: std::sync::Arc<std::collections::BTreeSet<PathBuf>>,
    current: crate::settings::CatalogRegistry,
    quarantine: PathBuf,
}

impl CatalogTracking {
    fn new(root: &Path, current: crate::settings::CatalogRegistry) -> Self {
        let root = std::path::absolute(root).unwrap_or_else(|_| root.to_owned());
        Self {
            before: current.files.clone(),
            current,
            quarantine: quarantine_folder(&root),
        }
    }

    fn registration(&self, path: &Path) -> Registration {
        let available = self.current.has_sources()
            && !path.starts_with(&self.quarantine)
            && crate::catalog::supported(path);
        Registration {
            explicit: available && self.current.files.contains(path),
            included: available && self.current.includes(path),
        }
    }

    fn follow(&self, source: Registration, destination: &Path) -> bool {
        (source.explicit || source.included)
            && !destination.starts_with(&self.quarantine)
            && crate::catalog::supported(destination)
            && (source.explicit || source.included && !self.current.covered_by_folder(destination))
    }

    fn copied(&mut self, source: &Path, destination: &Path) {
        let registered = self.follow(self.registration(source), destination);
        self.current.set_registered_file(destination, registered);
    }

    fn moved(&mut self, operation: &Move) {
        if operation.folder {
            self.current
                .relocate_tree(&operation.source, &operation.destination);
        } else if let Some(registered) = operation.catalog_after {
            self.current
                .relocate_file(&operation.source, &operation.destination, registered);
        }
    }

    fn finish(mut self, report: &mut Report) {
        for path in &report.recycled {
            self.current.set_registered_file(path, false);
        }
        if std::sync::Arc::ptr_eq(&self.before, &self.current.files) {
            return;
        }
        report.catalog_files.extend(
            self.before
                .difference(&self.current.files)
                .cloned()
                .map(|path| (path, false)),
        );
        report.catalog_files.extend(
            self.current
                .files
                .difference(&self.before)
                .cloned()
                .map(|path| (path, true)),
        );
    }
}

impl Move {
    fn result_identity(&self) -> &Identity {
        self.result_id.as_ref().unwrap_or(&self.id)
    }

    fn change(&self) -> Change {
        Change {
            source: self.source.clone(),
            destination: self.destination.clone(),
            folder: self.folder,
        }
    }
}

impl Identity {
    fn same_file(&self, other: &Self) -> bool {
        self.volume == other.volume && self.file == other.file
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
enum Intent {
    New,
    Append,
    Undo,
    UndoItem(usize),
    UndoQuarantineItem(usize, usize),
}

impl Intent {
    fn is_undo(self) -> bool {
        matches!(
            self,
            Self::Undo | Self::UndoItem(_) | Self::UndoQuarantineItem(..)
        )
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Pending {
    moved: Move,
    intent: Intent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged: Option<StagedCopy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started: Option<Started>,
}

#[derive(Default, Deserialize, Serialize)]
struct History {
    batches: Vec<Vec<Move>>,
    pending: Option<Pending>,
    #[serde(default)]
    started: Vec<Option<Started>>,
    #[serde(skip)]
    tracking: Option<CatalogTracking>,
}

impl History {
    fn load(root: &Path) -> io::Result<Self> {
        match fs::read(root.join("file-history.json")) {
            Ok(bytes) => {
                let mut history: Self = serde_json::from_slice(&bytes)?;
                history.started.resize(history.batches.len(), None);
                Ok(history)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn save(&self, root: &Path) -> io::Result<()> {
        let mut staged = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(staged.as_file_mut(), self)?;
        staged.as_file().sync_all()?;
        staged
            .persist(root.join("file-history.json"))
            .map_err(|error| error.error)?;
        Ok(())
    }

    fn record(&mut self, pending: Pending) -> io::Result<()> {
        if let Some(tracking) = &mut self.tracking {
            tracking.moved(&pending.moved);
        }
        match pending.intent {
            Intent::New => {
                self.batches.push(vec![pending.moved]);
                self.started.push(pending.started);
            }
            Intent::Append => self
                .batches
                .last_mut()
                .ok_or_else(invalid_history)?
                .push(pending.moved),
            Intent::Undo | Intent::UndoItem(_) | Intent::UndoQuarantineItem(..) => {
                let (batch_index, index) = self
                    .undo_position(pending.intent)
                    .ok_or_else(invalid_history)?;
                let batch = &mut self.batches[batch_index];
                let original = batch.remove(index);
                if batch.is_empty() {
                    self.batches.remove(batch_index);
                    self.started.remove(batch_index);
                }
                let relocated = pending.moved.destination != original.source;
                if relocated || pending.moved.result_id.is_some() {
                    // An earlier operation must follow the restored path and file identity.
                    if let Some(previous) = self.batches[..batch_index]
                        .iter_mut()
                        .rev()
                        .flatten()
                        .find(|item| {
                            item.destination == original.source
                                && item.result_identity() == &original.id
                        })
                    {
                        previous.destination = pending.moved.destination;
                        if let Some(new_id) = pending.moved.result_id {
                            previous.result_id = Some(new_id);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn undo_position(&self, intent: Intent) -> Option<(usize, usize)> {
        let (batch, item) = match intent {
            Intent::Undo => {
                let batch = self.batches.len().checked_sub(1)?;
                (batch, self.batches[batch].len().checked_sub(1)?)
            }
            Intent::UndoItem(item) => (self.batches.len().checked_sub(1)?, item),
            Intent::UndoQuarantineItem(batch, item) => (batch, item),
            Intent::New | Intent::Append => return None,
        };
        self.batches.get(batch)?.get(item)?;
        Some((batch, item))
    }

    fn catalog_change(
        &self,
        intent: Intent,
        source: &Path,
        destination: &Path,
        copied_from: Option<&Path>,
    ) -> (Option<Registration>, Option<bool>) {
        let Some(tracking) = &self.tracking else {
            return (None, None);
        };
        let before = tracking.registration(source);
        let after = if let Some((batch, item)) = self.undo_position(intent) {
            let original = &self.batches[batch][item];
            let registration = original.catalog_before.unwrap_or(Registration {
                explicit: before.explicit,
                included: false,
            });
            if destination == original.source {
                registration.explicit
            } else {
                tracking.follow(registration, destination)
            }
        } else {
            let origin = copied_from.map_or(before, |path| tracking.registration(path));
            tracking.follow(origin, destination)
        };
        (Some(before), Some(after))
    }

    fn quarantine_batch(&self, requested: &HistoryItem) -> Option<usize> {
        let id = requested.started?;
        self.started.iter().position(|stamp| {
            stamp
                .as_ref()
                .is_some_and(|stamp| stamp.id == id && stamp.quarantine_reason.is_some())
        })
    }

    fn recover(&mut self, root: &Path, changed: &mut Vec<Change>) -> io::Result<()> {
        let Some(pending) = self.pending.as_ref() else {
            return Ok(());
        };
        let from = identity_at(&pending.moved.source, pending.moved.folder)?.as_ref()
            == Some(&pending.moved.id);
        let placed = identity_at(&pending.moved.destination, pending.moved.folder)?;
        let to = placed
            .as_ref()
            .is_some_and(|id| id.same_file(pending.moved.result_identity()));
        if from && to {
            if let Some(staged) = &pending.staged {
                staged.complete(&pending.moved)?;
            } else {
                return Err(unresolved(&pending.moved));
            }
        }
        match (from, to) {
            (true, false) => {
                if let Some(staged) = &pending.staged {
                    staged.clean(pending.moved.result_identity())?;
                }
                self.pending = None;
            }
            (_, true) => {
                if let Some(staged) = &pending.staged {
                    staged.clean(pending.moved.result_identity())?;
                }
                let mut pending = self.pending.take().expect("pending operation");
                if let Some(placed) = placed.filter(|id| id != &pending.moved.id) {
                    pending.moved.result_id = Some(placed);
                }
                changed.push(pending.moved.change());
                self.record(pending)?;
            }
            _ => {
                return Err(unresolved(&pending.moved));
            }
        }
        self.save(root)
    }

    fn change(
        &mut self,
        root: &Path,
        source: PathBuf,
        destination: PathBuf,
        intent: Intent,
        expected: Option<&Identity>,
        changed: &mut Vec<Change>,
        options: Options,
        folder: bool,
        quarantine: Option<&Quarantine>,
        copied_from: Option<&Path>,
    ) -> io::Result<()> {
        if source == destination {
            return Err(io::Error::other("移動元と移動先が同じです"));
        }
        let mut file = open_entry(&source, true, folder);
        if quarantine.is_some() {
            for delay in [40, 80, 160, 320, 640] {
                if !file
                    .as_ref()
                    .is_err_and(|error| matches!(error.raw_os_error(), Some(32 | 33)))
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(delay));
                file = open_entry(&source, true, folder);
            }
        }
        let file = file?;
        let id = identity(&file)?;
        if expected.is_some_and(|expected| expected != &id) {
            return Err(io::Error::other(
                "履歴のファイルと現在のファイルが一致しません",
            ));
        }
        let (catalog_before, catalog_after) = if folder {
            (None, None)
        } else {
            self.catalog_change(intent, &source, &destination, copied_from)
        };
        let mut pending = Pending {
            moved: Move {
                source,
                destination,
                id,
                result_id: None,
                folder,
                catalog_before,
                catalog_after,
                bytes: if quarantine.is_some() {
                    file.metadata().ok().map(|entry| entry.len())
                } else {
                    None
                },
            },
            intent,
            staged: None,
            started: matches!(intent, Intent::New).then(|| {
                let mut started = Started::now();
                if let Some(quarantine) = quarantine {
                    started.quarantine_reason = Some(quarantine.reason.clone());
                    started.quarantine_session = quarantine.session.clone();
                }
                started
            }),
        };
        self.pending = Some(pending.clone());
        if let Err(error) = self.save(root) {
            self.pending = None;
            return Err(error);
        }
        let result = rename(&file, &pending.moved.destination);
        if result.is_ok() {
            let placed = identity(&file)?;
            if placed != pending.moved.id {
                pending.moved.result_id = Some(placed);
            }
        }
        drop(file);
        if result.as_ref().is_err_and(|error| {
            requires_copy(
                error,
                &pending.moved.source,
                &pending.moved.destination,
                &pending.moved.id,
            )
        }) {
            if !folder && (options.cross_volume || quarantine.is_some() || intent.is_undo()) {
                return self.cross_volume(root, pending, changed);
            }
            self.pending = None;
            self.save(root)?;
            return Err(io::Error::other(
                "機能設定で「別ドライブ間の移動」がオフになっています",
            ));
        }
        self.pending = None;
        if let Err(error) = result {
            self.save(root)?;
            return Err(error);
        }
        self.commit(root, pending, changed)
    }

    fn cross_volume(
        &mut self,
        root: &Path,
        mut pending: Pending,
        changed: &mut Vec<Change>,
    ) -> io::Result<()> {
        let transfer = match Transfer::stage(&pending.moved) {
            Ok(transfer) => transfer,
            Err(error) => {
                self.pending = None;
                self.save(root)?;
                return Err(error);
            }
        };
        pending.moved.result_id = Some(identity(&transfer.destination)?);
        pending.staged = Some(transfer.record.clone());
        self.pending = Some(pending.clone());
        self.save(root)?;
        if let Err(error) = rename(&transfer.destination, &pending.moved.destination) {
            drop(transfer);
            self.pending = None;
            self.save(root)?;
            return Err(error);
        }
        let placed = identity(&transfer.destination)?;
        if pending.moved.result_identity() != &placed {
            pending.moved.result_id = Some(placed);
            self.pending = Some(pending.clone());
            self.save(root)?;
        }
        if let Err(error) = transfer::unlink(&transfer.source) {
            let rolled_back = transfer::unlink(&transfer.destination).is_ok();
            drop(transfer);
            if rolled_back {
                self.pending = None;
                self.save(root)?;
            }
            return Err(error);
        }
        drop(transfer);
        self.pending = None;
        self.commit(root, pending, changed)
    }

    fn commit(
        &mut self,
        root: &Path,
        pending: Pending,
        changed: &mut Vec<Change>,
    ) -> io::Result<()> {
        changed.push(pending.moved.change());
        self.record(pending)?;
        self.save(root)
    }
}

#[cfg(test)]
pub fn execute(root: &Path, request: Request, options: Options) -> Report {
    execute_with_catalog(root, request, options, None)
}

pub(crate) fn execute_with_catalog(
    root: &Path,
    request: Request,
    options: Options,
    registry: Option<crate::settings::CatalogRegistry>,
) -> Report {
    let mut report = Report::default();
    let mut tracking = registry.map(|registry| CatalogTracking::new(root, registry));
    let result = match request {
        request @ Request::Copy { .. } => {
            plan(request, None).and_then(|plan| execute_copy(plan, &mut report.copies))
        }
        request @ Request::Quarantine { .. } => plan(request, None).and_then(|plan| {
            run(
                root,
                Request::Apply(plan),
                &mut report,
                options,
                tracking.take(),
            )
        }),
        Request::Recycle(sources) => recycle::recycle(sources, &mut report),
        Request::Apply(plan) if plan.copy && plan.replacements.is_empty() => {
            execute_copy(plan, &mut report.copies)
        }
        Request::CreateFolder { parent, name } => {
            if valid_filename(&name) {
                let path = parent.join(name);
                fs::create_dir(&path).map(|()| report.created.push(path))
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Windowsで使用できるフォルダ名を入力してください",
                ))
            }
        }
        _ => run(root, request, &mut report, options, tracking.take()),
    };
    if let Some(mut tracking) = tracking {
        for (source, destination) in &report.copies {
            tracking.copied(source, destination);
        }
        tracking.finish(&mut report);
    }
    if let Err(error) = result {
        report.error = Some(error.to_string());
    }
    report
}

pub fn inspect_history(root: &Path) -> io::Result<HistorySnapshot> {
    let history = History::load(root)?;
    let batches = history
        .batches
        .into_iter()
        .zip(history.started)
        .rev()
        .map(|(batch, started)| {
            let id = started.as_ref().map(|stamp| stamp.id);
            let quarantine = started
                .as_ref()
                .is_some_and(|stamp| stamp.quarantine_reason.is_some());
            HistoryBatch {
                date: started.as_ref().map(|stamp| stamp.date.clone()),
                quarantine_session: started
                    .as_ref()
                    .and_then(|stamp| stamp.quarantine_session.clone()),
                quarantine_reason: started.and_then(|stamp| stamp.quarantine_reason),
                items: batch
                    .into_iter()
                    .map(|mut moved| {
                        moved.bytes = moved.bytes.or_else(|| {
                            quarantine
                                .then(|| {
                                    fs::metadata(&moved.destination)
                                        .ok()
                                        .map(|entry| entry.len())
                                })
                                .flatten()
                        });
                        HistoryItem { moved, started: id }
                    })
                    .collect(),
            }
        })
        .collect();
    let pending = history
        .pending
        .map(|pending| (pending.moved.source, pending.moved.destination));
    Ok(HistorySnapshot { batches, pending })
}

fn execute_copy(plan: Plan, changes: &mut Vec<(PathBuf, PathBuf)>) -> io::Result<()> {
    plan.validate()?;
    let mut imported = Vec::new();
    for item in plan.items.into_iter().filter(|item| item.included) {
        if let Some(output) = &plan.import {
            output.create_parent(&item.destination)?;
        }
        transfer::copy_verified(&item.source, &item.destination, &item.id)?;
        if plan.import.is_some() && !item.related {
            imported.push(item.destination.clone());
        }
        changes.push((item.source, item.destination));
    }
    if let Some(output) = &plan.import {
        output.apply_metadata(imported, changes)?;
    }
    Ok(())
}

fn run(
    root: &Path,
    request: Request,
    report: &mut Report,
    options: Options,
    tracking: Option<CatalogTracking>,
) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("file-history.lock"))?;
    lock.try_lock()
        .map_err(|_| io::Error::other("別のXYViewがファイル操作を実行中です"))?;
    let mut history = History::load(root)?;
    history.tracking = tracking;
    let result = run_request(root, request, report, options, &mut history);
    if let Some(tracking) = history.tracking.take() {
        tracking.finish(report);
    }
    result
}

fn run_request(
    root: &Path,
    request: Request,
    report: &mut Report,
    options: Options,
    history: &mut History,
) -> io::Result<()> {
    let changed = &mut report.changes;
    history.recover(root, changed)?;

    let folder = matches!(&request, Request::RenameFolder { .. });
    match request {
        Request::Rename { source, name } | Request::RenameFolder { source, name } => {
            if !valid_filename(&name) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Windowsで使用できるファイル名を入力してください",
                ));
            }
            let destination = source.with_file_name(&name);
            history.change(
                root,
                source,
                destination,
                Intent::New,
                None,
                changed,
                options,
                folder,
                None,
                None,
            )?;
        }
        Request::Move {
            sources,
            destination,
        } => {
            let destination = std::path::absolute(destination)?;
            let mut intent = Intent::New;
            for source in sources {
                let target = destination.join(
                    source
                        .file_name()
                        .ok_or_else(|| io::Error::other("ファイル名がありません"))?,
                );
                history.change(
                    root, source, target, intent, None, changed, options, false, None, None,
                )?;
                intent = Intent::Append;
            }
        }
        Request::Undo => {
            let batch = history
                .batches
                .last()
                .cloned()
                .ok_or_else(|| io::Error::other("取り消せるファイル操作がありません"))?;
            for moved in batch.into_iter().rev() {
                let id = moved.result_identity().clone();
                history.change(
                    root,
                    moved.destination,
                    moved.source,
                    Intent::Undo,
                    Some(&id),
                    changed,
                    options,
                    moved.folder,
                    None,
                    None,
                )?;
            }
        }
        Request::UndoItem {
            item: choice,
            alternate_folder,
        } => {
            let current = history
                .started
                .last()
                .and_then(Option::as_ref)
                .map(|time| time.id);
            let batch_index = history
                .quarantine_batch(&choice)
                .or_else(|| {
                    (current == choice.started)
                        .then(|| history.batches.len().checked_sub(1))
                        .flatten()
                })
                .ok_or_else(|| {
                    io::Error::other("操作履歴が更新されました。履歴を開き直してください")
                })?;
            let batch = &history.batches[batch_index];
            let wanted = &choice.moved;
            let (index, item) = batch
                .iter()
                .enumerate()
                .find(|(_, item)| {
                    item.source == wanted.source
                        && item.destination == wanted.destination
                        && item.result_identity() == wanted.result_identity()
                })
                .ok_or_else(|| io::Error::other("選択した履歴は既に処理されています"))?;
            let id = item.result_identity().clone();
            let destination = if let Some(folder) = alternate_folder {
                let name = item
                    .source
                    .file_name()
                    .ok_or_else(|| io::Error::other("元のファイル名がありません"))?;
                std::path::absolute(folder)?.join(name)
            } else {
                item.source.clone()
            };
            history.change(
                root,
                item.destination.clone(),
                destination,
                if batch_index + 1 == history.batches.len() {
                    Intent::UndoItem(index)
                } else {
                    Intent::UndoQuarantineItem(batch_index, index)
                },
                Some(&id),
                changed,
                options,
                item.folder,
                None,
                None,
            )?;
        }
        Request::RestoreQuarantineBatch(choice) => {
            let index = history
                .quarantine_batch(&choice)
                .ok_or_else(|| io::Error::other("この廃棄保管の履歴は既に処理されています"))?;
            for (item, moved) in history.batches[index].clone().into_iter().enumerate().rev() {
                let id = moved.result_identity().clone();
                history.change(
                    root,
                    moved.destination,
                    moved.source,
                    Intent::UndoQuarantineItem(index, item),
                    Some(&id),
                    changed,
                    options,
                    moved.folder,
                    None,
                    None,
                )?;
            }
        }
        Request::RestoreQuarantineSelection {
            items,
            alternate_folder,
        } => {
            let first = items
                .first()
                .ok_or_else(|| io::Error::other("復元するファイルを選んでください"))?;
            let batch_index = history
                .quarantine_batch(first)
                .ok_or_else(|| io::Error::other("この廃棄保管の履歴は既に処理されています"))?;
            let started = first.started;
            let alternate = alternate_folder.map(std::path::absolute).transpose()?;
            if alternate.as_ref().is_some_and(|folder| !folder.is_dir()) {
                return Err(io::Error::other("復元先のフォルダを開けません"));
            }
            let source_index: std::collections::HashMap<_, _> = history.batches[batch_index]
                .iter()
                .enumerate()
                .map(|(index, item)| (item.destination.as_path(), (index, item)))
                .collect();
            let mut indices = std::collections::BTreeSet::new();
            let mut destinations = std::collections::BTreeSet::new();
            let mut restores = Vec::with_capacity(items.len());
            for chosen in items {
                let (index, item) = source_index
                    .get(chosen.destination())
                    .copied()
                    .filter(|(_, item)| {
                        chosen.started == started
                            && item.source == chosen.moved.source
                            && item.result_identity() == chosen.moved.result_identity()
                    })
                    .ok_or_else(|| io::Error::other("選択した履歴は既に更新されています"))?;
                if !indices.insert(index) {
                    return Err(invalid_history());
                }
                let destination = if let Some(folder) = &alternate {
                    folder.join(item.source.file_name().ok_or_else(invalid_history)?)
                } else {
                    item.source.clone()
                };
                if !destinations.insert(destination.to_string_lossy().to_lowercase()) {
                    return Err(io::Error::other(format!(
                        "復元先の名前が重なっています。{}",
                        destination.display()
                    )));
                }
                match fs::symlink_metadata(&destination) {
                    Ok(_) => {
                        return Err(io::Error::other(format!(
                            "復元先に同名ファイルがあります。{}",
                            destination.display()
                        )));
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                restores.push((
                    index,
                    item.destination.clone(),
                    destination,
                    item.result_identity().clone(),
                    item.folder,
                ));
            }
            // Each restoration removes its row from the batch. Work backwards to keep other indices valid.
            restores.sort_unstable_by(|left, right| right.0.cmp(&left.0));
            for (index, source, destination, id, folder) in restores {
                history.change(
                    root,
                    source,
                    destination,
                    Intent::UndoQuarantineItem(batch_index, index),
                    Some(&id),
                    changed,
                    options,
                    folder,
                    None,
                    None,
                )?;
            }
        }
        Request::Recover => {}
        Request::Apply(plan) => {
            plan.validate()?;
            let mut intent = Intent::New;
            for item in plan.items.into_iter().filter(|item| item.included) {
                if let Some(replacement) = plan.replacements.get(&item.destination) {
                    let replacement_options = Options {
                        cross_volume: plan.copy || options.cross_volume,
                    };
                    let staged_copy = if plan.copy {
                        let directory = replacement
                            .backup
                            .parent()
                            .and_then(Path::parent)
                            .ok_or_else(invalid_history)?
                            .join("copied");
                        fs::create_dir_all(&directory)?;
                        let path = directory
                            .join(item.destination.file_name().ok_or_else(invalid_history)?);
                        transfer::copy_verified(&item.source, &path, &item.id)?;
                        Some(path)
                    } else {
                        if identity(&open_file(&item.source, false)?)? != item.id {
                            return Err(io::Error::other("コピー・移動元が確認後に変更されました"));
                        }
                        None
                    };
                    fs::create_dir_all(replacement.backup.parent().ok_or_else(invalid_history)?)?;
                    history.change(
                        root,
                        item.destination.clone(),
                        replacement.backup.clone(),
                        intent,
                        Some(&replacement.identity),
                        changed,
                        replacement_options,
                        false,
                        None,
                        None,
                    )?;
                    let before = changed.len();
                    let staged = staged_copy.as_deref();
                    let expected = if let Some(staged) = staged {
                        open_file(staged, false).and_then(|file| identity(&file))
                    } else {
                        Ok(item.id.clone())
                    };
                    let applied = expected.and_then(|expected| {
                        history.change(
                            root,
                            staged.unwrap_or(&item.source).to_path_buf(),
                            item.destination.clone(),
                            Intent::Append,
                            Some(&expected),
                            changed,
                            replacement_options,
                            false,
                            None,
                            staged.map(|_| item.source.as_path()),
                        )
                    });
                    if plan.copy && changed.len() > before {
                        changed.pop();
                        report.copies.push((item.source, item.destination));
                    } else if applied.is_err()
                        && changed.len() == before
                        && history.pending.is_none()
                        && let Some(saved) = history
                            .batches
                            .last()
                            .and_then(|batch| batch.last())
                            .filter(|saved| saved.destination == replacement.backup)
                    {
                        let expected = saved.result_identity().clone();
                        if history
                            .change(
                                root,
                                replacement.backup.clone(),
                                item.destination.clone(),
                                Intent::Undo,
                                Some(&expected),
                                changed,
                                replacement_options,
                                false,
                                None,
                                None,
                            )
                            .is_ok()
                        {
                            changed.truncate(before - 1);
                        }
                    }
                    applied?;
                    intent = Intent::Append;
                    continue;
                }
                if plan.copy {
                    transfer::copy_verified(&item.source, &item.destination, &item.id)?;
                    if let Some(tracking) = &mut history.tracking {
                        tracking.copied(&item.source, &item.destination);
                    }
                    report.copies.push((item.source, item.destination));
                    continue;
                }
                if plan.quarantine.is_some() {
                    fs::create_dir_all(item.destination.parent().ok_or_else(invalid_history)?)?;
                }
                history.change(
                    root,
                    item.source,
                    item.destination,
                    intent,
                    Some(&item.id),
                    changed,
                    options,
                    false,
                    plan.quarantine.as_ref(),
                    None,
                )?;
                intent = Intent::Append;
            }
        }
        Request::Copy { .. }
        | Request::CreateFolder { .. }
        | Request::Quarantine { .. }
        | Request::Recycle(_) => {
            unreachable!("dispatched before opening the move journal")
        }
    }
    Ok(())
}

pub fn valid_filename(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
    {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']) || matches!(n, "¹" | "²" | "³"))
}

fn invalid_history() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "ファイル操作の履歴を読み込めません",
    )
}

fn unresolved(moved: &Move) -> io::Error {
    io::Error::other(format!(
        "前回の操作を照合できません。{} と {} を確認してください",
        moved.source.display(),
        moved.destination.display()
    ))
}

fn open_file(path: &Path, mutate: bool) -> io::Result<File> {
    open_entry(path, mutate, false)
}

fn open_entry(path: &Path, mutate: bool, folder: bool) -> io::Result<File> {
    let access = FILE_READ_ATTRIBUTES
        | if mutate {
            DELETE
        } else {
            FILE_ACCESS_RIGHTS(0)
        };
    let sharing = if mutate {
        FILE_SHARE_READ
    } else {
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
    };
    let file = OpenOptions::new()
        .access_mode(access.0)
        .share_mode(sharing.0)
        .custom_flags(
            FILE_FLAG_OPEN_REPARSE_POINT.0
                | if folder {
                    FILE_FLAG_BACKUP_SEMANTICS.0
                } else {
                    0
                },
        )
        .open(path)?;
    check_entry(&file, folder)?;
    Ok(file)
}

fn check_regular(file: &File) -> io::Result<()> {
    check_entry(file, false)
}

fn check_entry(file: &File, folder: bool) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    let info = file.metadata()?;
    if (if folder {
        !info.is_dir()
    } else {
        !info.is_file()
    }) || info.file_type().is_symlink()
    {
        return Err(io::Error::other("選択した項目の種類が変わりました"));
    }
    if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::other(
            "この種類のリンクのファイル操作には対応していません",
        ));
    }
    Ok(())
}

fn identity(file: &File) -> io::Result<Identity> {
    let handle = HANDLE(file.as_raw_handle());
    let mut id = FILE_ID_INFO::default();
    let mut attributes = FILE_BASIC_INFO::default();
    let query = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    match query.map_err(win_error) {
        Ok(()) => {}
        Err(error) if matches!(error.raw_os_error(), Some(1 | 50 | 87 | 124)) => {
            let mut legacy = BY_HANDLE_FILE_INFORMATION::default();
            unsafe { GetFileInformationByHandle(handle, &mut legacy) }.map_err(win_error)?;
            let index = (u64::from(legacy.nFileIndexHigh) << 32) | u64::from(legacy.nFileIndexLow);
            if index == 0 {
                return Err(io::Error::other(
                    "ファイルを識別できないため、復元可能な状態で移動できません",
                ));
            }
            let created = (i64::from(legacy.ftCreationTime.dwHighDateTime) << 32)
                | i64::from(legacy.ftCreationTime.dwLowDateTime);
            let mut identifier = [0; 16];
            identifier[..8].copy_from_slice(&index.to_le_bytes());
            return Ok(Identity {
                volume: u64::from(legacy.dwVolumeSerialNumber),
                file: identifier,
                created,
            });
        }
        Err(error) => return Err(error),
    }
    unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&mut attributes as *mut FILE_BASIC_INFO).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
        .map_err(win_error)?;
    }
    Ok(Identity {
        volume: id.VolumeSerialNumber,
        file: id.FileId.Identifier,
        created: attributes.CreationTime,
    })
}

fn requires_copy(error: &io::Error, source: &Path, destination: &Path, id: &Identity) -> bool {
    match error.raw_os_error() {
        Some(17) => true,
        Some(87) => {
            let shares_differ = match (source.components().next(), destination.components().next())
            {
                (Some(Component::Prefix(from)), Some(Component::Prefix(to))) => {
                    let network =
                        |prefix| matches!(prefix, Prefix::UNC(..) | Prefix::VerbatimUNC(..));
                    (network(from.kind()) || network(to.kind())) && from != to
                }
                _ => false,
            };
            shares_differ
                || destination
                    .parent()
                    .and_then(|parent| {
                        open_entry(parent, false, true)
                            .and_then(|file| identity(&file))
                            .ok()
                    })
                    .is_some_and(|target| target.volume != id.volume)
        }
        _ => false,
    }
}

fn occupies(path: &Path, expected: &Identity) -> io::Result<bool> {
    Ok(identity_at(path, false)?.as_ref() == Some(expected))
}

fn identity_at(path: &Path, folder: bool) -> io::Result<Option<Identity>> {
    let file = match open_entry(path, false, folder) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    // Windows can open a case-insensitive alias. Compare the actual entry spelling for case-only renames.
    if path.canonicalize()?.file_name() == path.file_name() {
        identity(&file).map(Some)
    } else {
        Ok(None)
    }
}

fn rename(file: &File, destination: &Path) -> io::Result<()> {
    let wide: Vec<u16> = destination.as_os_str().encode_wide().collect();
    let start = offset_of!(FILE_RENAME_INFO, FileName);
    let length = wide.len() * size_of::<u16>();
    // FileNameLength excludes the terminator, but Win32 also reads FileName as a wide string.
    let buffer_len = (start + length + size_of::<u16>()).max(size_of::<FILE_RENAME_INFO>());
    let mut buffer = vec![0usize; buffer_len.div_ceil(size_of::<usize>())];
    let header = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // The zeroed header requests an atomic rename with ReplaceIfExists=false.
    let result = unsafe {
        (*header).FileNameLength = length as u32;
        std::ptr::copy_nonoverlapping(
            wide.as_ptr(),
            buffer.as_mut_ptr().cast::<u8>().add(start).cast(),
            wide.len(),
        );
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            header.cast(),
            buffer_len as u32,
        )
    };
    result.map_err(|error| {
        let code = error.code().0 as u32 & 0xffff;
        match code {
            80 | 183 => io::Error::new(io::ErrorKind::AlreadyExists, "移動先に同じ名前があります"),
            _ => win_error(error),
        }
    })
}

fn win_error(error: windows::core::Error) -> io::Error {
    let code = error.code().0 as u32;
    if code >> 16 == 0x8007 {
        io::Error::from_raw_os_error((code & 0xffff) as i32)
    } else {
        io::Error::other(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarantine_moves_from_an_smb_path_and_restores_to_the_share() {
        let Some(share) = std::env::var_os("XYVIEW_TEST_QUARANTINE_SHARE").map(PathBuf::from)
        else {
            return;
        };
        let source_root = tempfile::tempdir_in(share).unwrap();
        let root = tempfile::tempdir().unwrap();
        let source = source_root.path().join("確認用の写真.jpg");
        fs::write(&source, b"test photo").unwrap();
        let report = execute(
            root.path(),
            Request::Quarantine {
                sources: vec![source.clone()],
                root: root.path().to_path_buf(),
                reason: String::new(),
                session: None,
            },
        );
        assert!(report.error.is_none(), "{:?}", report.error);
        assert!(!source.exists());
        let saved = &report.changes[0].destination;
        assert_eq!(fs::read(saved).unwrap(), b"test photo");
        let restored = execute(root.path(), Request::Undo);
        assert!(restored.error.is_none(), "{:?}", restored.error);
        assert_eq!(fs::read(source).unwrap(), b"test photo");
        assert!(!saved.exists());
    }

    #[test]
    fn drag_conflicts_keep_both_skip_or_replace_and_recover_old_files() {
        for copy in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let incoming = tmp.path().join("入力");
            let target = tmp.path().join("出力");
            let state = tmp.path().join("状態");
            fs::create_dir(&incoming).unwrap();
            fs::create_dir(&target).unwrap();
            let name = "写真.jpg";
            let source = incoming.join(name);
            let overwritten = target.join(name);
            let request = || {
                if copy {
                    Request::Copy {
                        sources: vec![source.clone()],
                        destination: target.clone(),
                    }
                } else {
                    Request::Move {
                        sources: vec![source.clone()],
                        destination: target.clone(),
                    }
                }
            };
            fs::write(&source, b"incoming").unwrap();
            fs::write(&overwritten, b"existing").unwrap();
            assert!(plan_drop(request(), &state, CollisionPolicy::Skip).is_err());
            let kept = plan_drop(request(), &state, CollisionPolicy::KeepBoth).unwrap();
            assert_eq!(kept.items[0].destination, target.join("写真 (2).jpg"));
            let conflict = plan_drop(request(), &state, CollisionPolicy::Replace).unwrap();
            fs::rename(&overwritten, target.join("元の写真.jpg")).unwrap();
            fs::write(&overwritten, b"changed after review").unwrap();
            assert!(execute(&state, Request::Apply(conflict)).error.is_some());
            assert_eq!(fs::read(&overwritten).unwrap(), b"changed after review");
            let replace = plan_drop(request(), &state, CollisionPolicy::Replace).unwrap();
            let applied = execute(&state, Request::Apply(replace));
            assert!(applied.error.is_none(), "{:?}", applied.error);
            assert_eq!(fs::read(&overwritten).unwrap(), b"incoming");
            assert_eq!(source.exists(), copy);
            let restored = execute(&state, Request::Undo);
            assert!(restored.error.is_none(), "{:?}", restored.error);
            assert_eq!(fs::read(&source).unwrap(), b"incoming");
            assert_eq!(fs::read(&overwritten).unwrap(), b"changed after review");
            let preserved = execute(&state, Request::Apply(kept));
            assert!(preserved.error.is_none(), "{:?}", preserved.error);
            assert_eq!(fs::read(target.join("写真 (2).jpg")).unwrap(), b"incoming");
            assert_eq!(fs::read(&overwritten).unwrap(), b"changed after review");
        }
    }

    fn execute(root: &Path, request: Request) -> Report {
        super::execute(root, request, Options::default())
    }

    #[test]
    fn quarantine_keeps_same_names_apart_and_restores_related_files_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let first = dir.path().join("a");
        let second = dir.path().join("b");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        let left = first.join("鳥.ARW");
        let sidecar = first.join("鳥.ARW.xmp");
        let right = second.join("鳥.ARW");
        for (file, contents) in [(&left, "left"), (&sidecar, "xmp"), (&right, "right")] {
            fs::write(file, contents).unwrap();
        }
        let plan = plan(
            Request::Quarantine {
                sources: vec![left.clone(), right.clone()],
                root: state.clone(),
                reason: "選び直し".into(),
                session: None,
            },
            Some("xmp"),
        )
        .unwrap();
        assert!(
            !state.exists(),
            "The preview must leave the filesystem untouched"
        );
        assert_eq!(plan.items.len(), 3);
        let moved = execute(&state, Request::Apply(plan));
        assert!(moved.error.is_none(), "{:?}", moved.error);
        let history = inspect_history(&state).unwrap();
        let batch = &history.batches[0];
        assert_eq!(batch.quarantine_reason.as_deref(), Some("選び直し"));
        let destination_for = |source: &Path| {
            batch
                .items
                .iter()
                .find(|item| item.source() == source)
                .unwrap()
                .destination()
        };
        assert_eq!(
            destination_for(&left).parent(),
            destination_for(&sidecar).parent()
        );
        assert_ne!(
            destination_for(&left).parent(),
            destination_for(&right).parent()
        );
        assert!(!left.exists() && !right.exists() && !sidecar.exists());
        let unrelated = first.join("別の写真.jpg");
        fs::write(&unrelated, b"independent").unwrap();
        let renamed = execute(
            &state,
            Request::Rename {
                source: unrelated.clone(),
                name: "後の変更.jpg".into(),
            },
        );
        assert!(renamed.error.is_none(), "{:?}", renamed.error);
        let restored = execute(
            &state,
            Request::UndoItem {
                item: batch
                    .items
                    .iter()
                    .find(|item| item.source() == right)
                    .unwrap()
                    .clone(),
                alternate_folder: None,
            },
        );
        assert!(restored.error.is_none(), "{:?}", restored.error);
        assert_eq!(fs::read(&right).unwrap(), b"right");
        assert!(!left.exists());
        let restored = execute(
            &state,
            Request::RestoreQuarantineBatch(batch.items[0].clone()),
        );
        assert!(restored.error.is_none(), "{:?}", restored.error);
        assert_eq!(fs::read(left).unwrap(), b"left");
        assert_eq!(fs::read(sidecar).unwrap(), b"xmp");
        assert!(!unrelated.exists());
        assert_eq!(inspect_history(&state).unwrap().batches.len(), 1);
        assert!(execute(&state, Request::Undo).error.is_none());
        assert_eq!(fs::read(unrelated).unwrap(), b"independent");
    }

    #[test]
    fn dated_history_can_restore_one_member_of_the_latest_batch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("history");
        let destination = dir.path().join("selected");
        fs::create_dir(&destination).unwrap();
        let first = dir.path().join("a.jpg");
        let second = dir.path().join("b.jpg");
        fs::write(&first, b"a").unwrap();
        fs::write(&second, b"b").unwrap();
        let moved = execute(
            &root,
            Request::Move {
                sources: vec![first.clone(), second.clone()],
                destination: destination.clone(),
            },
        );
        assert!(moved.error.is_none(), "{:?}", moved.error);
        let history = inspect_history(&root).unwrap();
        let batch = &history.batches[0];
        assert!(batch.date.as_ref().is_some_and(|date| date.len() == 19));
        let choice = batch.items[0].clone();
        let restored = execute(
            &root,
            Request::UndoItem {
                item: choice.clone(),
                alternate_folder: None,
            },
        );
        assert!(restored.error.is_none(), "{:?}", restored.error);
        assert!(first.is_file() && !second.exists());
        assert_eq!(fs::read(destination.join("b.jpg")).unwrap(), b"b");
        assert!(
            execute(
                &root,
                Request::UndoItem {
                    item: choice,
                    alternate_folder: None
                }
            )
            .error
            .is_some()
        );
        assert!(execute(&root, Request::Undo).error.is_none());
        assert!(second.is_file());
    }

    #[test]
    fn restores_to_an_alternate_directory_and_updates_the_earlier_history() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("history");
        let destination = dir.path().join("selected");
        let alternate = dir.path().join("restored");
        fs::create_dir(&destination).unwrap();
        fs::create_dir(&alternate).unwrap();
        let initial = dir.path().join("a.jpg");
        let renamed = dir.path().join("b.jpg");
        fs::write(&initial, b"original").unwrap();
        assert!(
            execute(
                &root,
                Request::Rename {
                    source: initial.clone(),
                    name: "b.jpg".into()
                }
            )
            .error
            .is_none()
        );
        assert!(
            execute(
                &root,
                Request::Move {
                    sources: vec![renamed.clone()],
                    destination
                }
            )
            .error
            .is_none()
        );
        fs::write(&renamed, b"unrelated").unwrap();
        let history = inspect_history(&root).unwrap();
        let restored = execute(
            &root,
            Request::UndoItem {
                item: history.batches[0].items[0].clone(),
                alternate_folder: Some(alternate.clone()),
            },
        );
        assert!(restored.error.is_none(), "{:?}", restored.error);
        assert_eq!(fs::read(&renamed).unwrap(), b"unrelated");
        assert_eq!(fs::read(alternate.join("b.jpg")).unwrap(), b"original");
        assert!(execute(&root, Request::Undo).error.is_none());
        assert_eq!(fs::read(initial).unwrap(), b"original");
    }
    #[test]
    fn creates_a_folder_and_undoes_its_rename_with_contents_intact() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        let old = dir.path().join("仕分け");
        let new = dir.path().join("選定");
        let created = execute(
            &root,
            Request::CreateFolder {
                parent: dir.path().to_owned(),
                name: "仕分け".into(),
            },
        );
        assert!(created.error.is_none(), "{:?}", created.error);
        assert_eq!(created.created, [old.clone()]);
        fs::write(old.join("image.jpg"), b"original").unwrap();
        let renamed = execute(
            &root,
            Request::RenameFolder {
                source: old.clone(),
                name: "選定".into(),
            },
        );
        assert!(renamed.error.is_none(), "{:?}", renamed.error);
        assert_eq!(fs::read(new.join("image.jpg")).unwrap(), b"original");
        assert!(renamed.changes[0].folder);
        let undone = execute(&root, Request::Undo);
        assert!(undone.error.is_none(), "{:?}", undone.error);
        assert_eq!(fs::read(old.join("image.jpg")).unwrap(), b"original");
        assert!(!new.exists());
    }

    #[test]
    fn cross_volume_move_round_trips_named_streams_and_prior_rename_history() {
        let Some(other_volume) = std::env::var_os("XYVIEW_TEST_OTHER_VOLUME") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir_in(other_volume).unwrap();
        let root = dir.path().join("app");
        let source = dir.path().join("写真.jpg");
        let renamed = dir.path().join("確認済.jpg");
        let final_file = other.path().join("確認済.jpg");
        let other_probe = other.path().join("volume.txt");
        fs::write(&source, b"photo content").unwrap();
        fs::write(format!("{}:test", source.display()), b"extra stream").unwrap();
        fs::write(&other_probe, b"volume").unwrap();
        assert_ne!(
            identity(&open_file(&source, false).unwrap())
                .unwrap()
                .volume,
            identity(&open_file(&other_probe, false).unwrap())
                .unwrap()
                .volume
        );

        let result = execute(
            &root,
            Request::Rename {
                source: source.clone(),
                name: "確認済.jpg".to_owned(),
            },
        );
        assert!(result.error.is_none(), "{:?}", result.error);
        let result = execute(
            &root,
            Request::Move {
                sources: vec![renamed.clone()],
                destination: other.path().to_owned(),
            },
        );
        assert!(result.error.is_none(), "{:?}", result.error);
        assert!(!renamed.exists());
        assert_eq!(fs::read(&final_file).unwrap(), b"photo content");
        assert_eq!(
            fs::read(format!("{}:test", final_file.display())).unwrap(),
            b"extra stream"
        );

        for step in 0..2 {
            let result = execute(&root, Request::Undo);
            assert!(result.error.is_none(), "undo {step}: {:?}", result.error);
        }
        assert_eq!(fs::read(&source).unwrap(), b"photo content");
        assert_eq!(
            fs::read(format!("{}:test", source.display())).unwrap(),
            b"extra stream"
        );
        assert!(!final_file.exists());
        assert!(!renamed.exists());
    }

    #[test]
    fn moves_multiple_files_between_folders_and_reloads_a_single_undo() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        let destination = dir.path().join("移動先");
        fs::create_dir(&destination).unwrap();
        let first = dir.path().join("01.png");
        let second = dir.path().join("02.png");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        let report = execute(
            &root,
            Request::Move {
                sources: vec![first.clone(), second.clone()],
                destination: destination.clone(),
            },
        );
        assert!(report.error.is_none(), "{:?}", report.error);
        assert_eq!(report.changes.len(), 2);
        assert!(!first.exists() && !second.exists());
        let report = execute(&root, Request::Undo);
        assert!(report.error.is_none(), "{:?}", report.error);
        assert_eq!(report.changes.len(), 2);
        assert_eq!(fs::read(&first).unwrap(), b"first");
        assert_eq!(fs::read(&second).unwrap(), b"second");
        assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
    }

    #[test]
    fn undo_survives_reload_and_does_not_overwrite_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        let source = dir.path().join("元の名前.jpg");
        let destination = dir.path().join("変更後.jpg");
        fs::write(&source, b"photo").unwrap();
        let report = execute(
            &root,
            Request::Rename {
                source: source.clone(),
                name: "変更後.jpg".to_owned(),
            },
        );
        assert!(report.error.is_none(), "{:?}", report.error);
        assert_eq!(fs::read(&destination).unwrap(), b"photo");
        fs::write(&source, b"other file").unwrap();
        assert!(execute(&root, Request::Undo).error.is_some());
        assert_eq!(fs::read(&source).unwrap(), b"other file");
        assert_eq!(fs::read(&destination).unwrap(), b"photo");
        fs::remove_file(&source).unwrap();
        let report = execute(&root, Request::Undo);
        assert!(report.error.is_none(), "{:?}", report.error);
        assert_eq!(fs::read(&source).unwrap(), b"photo");
        assert!(!destination.exists());
    }

    #[test]
    fn recover_a_move_between_the_filesystem_change_and_the_journal_commit() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("before.png");
        let destination = dir.path().join("after.png");
        fs::write(&source, b"content").unwrap();
        let file = open_file(&source, true).unwrap();
        let pending = Pending {
            moved: Move {
                source: source.clone(),
                destination: destination.clone(),
                id: identity(&file).unwrap(),
                result_id: None,
                folder: false,
                bytes: None,
                catalog_before: None,
                catalog_after: None,
            },
            intent: Intent::New,
            staged: None,
            started: None,
        };
        History {
            batches: Vec::new(),
            pending: Some(pending),
            started: Vec::new(),
            tracking: None,
        }
        .save(dir.path())
        .unwrap();
        rename(&file, &destination).unwrap();
        drop(file);
        let report = execute(dir.path(), Request::Undo);
        assert!(report.error.is_none(), "{:?}", report.error);
        assert_eq!(fs::read(&source).unwrap(), b"content");
    }
}
