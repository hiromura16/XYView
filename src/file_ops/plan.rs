use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;

#[derive(Clone)]
pub struct PlannedFile {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub related: bool,
    pub included: bool,
    pub(super) id: Identity,
    owner: Option<usize>,
}

#[derive(Clone)]
pub struct Plan {
    pub items: Vec<PlannedFile>,
    pub copy: bool,
    pub quarantine: Option<Quarantine>,
    pub(crate) import: Option<crate::media_import::Output>,
    pub(super) replacements: BTreeMap<PathBuf, Replacement>,
}

impl Plan {
    pub(crate) fn requires_drop_preview(&self) -> bool {
        !self.replacements.is_empty()
            || self.items.iter().any(|item| {
                !item.included || item.source.file_name() != item.destination.file_name()
            })
    }
}

#[derive(Clone)]
pub(super) struct Replacement {
    pub backup: PathBuf,
    pub identity: Identity,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(crate) enum CollisionPolicy {
    #[default]
    KeepBoth,
    Replace,
    Skip,
}

impl CollisionPolicy {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::KeepBoth => "別名で両方残す",
            Self::Replace => "上書きする",
            Self::Skip => "同名ファイルをスキップ",
        }
    }
}

pub fn plan(request: Request, related_extensions: Option<&str>) -> io::Result<Plan> {
    let copy = matches!(request, Request::Copy { .. });
    let mut quarantine = None;
    let pairs = match request {
        Request::Quarantine {
            sources,
            root,
            reason,
            session,
        } => {
            quarantine = Some(Quarantine {
                reason: reason.trim().to_owned(),
                session,
            });
            let session = quarantine_folder(&std::path::absolute(root)?).join(format!(
                "{:016x}-{}",
                Started::now().id,
                std::process::id()
            ));
            let mut groups = BTreeMap::new();
            let mut pairs = Vec::with_capacity(sources.len());
            for source in sources {
                let parent = source
                    .parent()
                    .ok_or_else(|| io::Error::other("元のフォルダがありません"))?;
                let name = source
                    .file_name()
                    .ok_or_else(|| io::Error::other("元のファイル名がありません"))?;
                let next = groups.len() + 1;
                let group = groups.entry(parent.to_owned()).or_insert(next);
                let target = session.join(group.to_string()).join(name);
                pairs.push((source, target));
            }
            pairs
        }
        Request::Rename { source, name } => {
            if !valid_filename(&name) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Windowsで使用できるファイル名を入力してください",
                ));
            }
            let destination = source.with_file_name(name);
            vec![(source, destination)]
        }
        Request::Move {
            sources,
            destination,
        }
        | Request::Copy {
            sources,
            destination,
        } => {
            let destination = std::path::absolute(destination)?;
            sources
                .into_iter()
                .map(|source| {
                    let name = source
                        .file_name()
                        .ok_or_else(|| io::Error::other("ファイル名がありません"))?;
                    let target = destination.join(name);
                    Ok((source, target))
                })
                .collect::<io::Result<Vec<_>>>()?
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "確認できないファイル操作です",
            ));
        }
    };
    plan_pairs(pairs, copy, quarantine, related_extensions, false)
}

pub fn plan_renames(
    names: Vec<(PathBuf, String)>,
    related_extensions: Option<&str>,
) -> io::Result<Plan> {
    let mut pairs = Vec::with_capacity(names.len());
    for (source, name) in names {
        if !valid_filename(&name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Windowsで使えない名前です ({name})"),
            ));
        }
        let destination = source.with_file_name(name);
        pairs.push((source, destination));
    }
    let plan = plan_pairs(pairs, false, None, related_extensions, true)?;
    if plan.items.is_empty() {
        return Err(io::Error::other("名前が変わるファイルがありません"));
    }
    // Primary conflicts must be resolved before preview; related files remain individually selectable.
    plan.validate_items(plan.items.iter().filter(|item| !item.related))?;
    Ok(plan)
}

pub(crate) fn plan_import(
    pairs: Vec<(PathBuf, PathBuf)>,
    extensions: Option<&str>,
    output: crate::media_import::Output,
) -> io::Result<Plan> {
    let mut plan = plan_pairs(pairs, true, None, extensions, false)?;
    plan.validate_items(plan.items.iter().filter(|item| !item.related))?;
    plan.import = Some(output);
    Ok(plan)
}

pub(crate) fn plan_copy_with_suffix(
    request: Request,
    extensions: Option<&str>,
    suffix: &str,
) -> io::Result<Plan> {
    if !matches!(request, Request::Copy { .. }) {
        return Err(io::Error::other("コピー先の名前にだけ連番を指定できます"));
    }
    keep_both(plan(request, extensions)?, extensions, suffix)
}

pub(crate) fn plan_drop(
    request: Request,
    root: &Path,
    policy: CollisionPolicy,
) -> io::Result<Plan> {
    let mut plan = plan(request, None)?;
    if policy == CollisionPolicy::KeepBoth {
        return keep_both(plan, None, " ({n})");
    }
    let mut chosen = BTreeSet::new();
    let backup = quarantine_folder(&std::path::absolute(root)?).join(format!(
        "drop-{:016x}-{}",
        Started::now().id,
        std::process::id()
    ));
    for (index, item) in plan.items.iter_mut().enumerate() {
        let occupied = fs::symlink_metadata(&item.destination);
        let unique = chosen.insert(windows_key(&item.destination));
        if !unique || windows_key(&item.source) == windows_key(&item.destination) {
            if policy == CollisionPolicy::Skip {
                item.included = false;
                continue;
            }
            return Err(conflict(&item.destination));
        }
        match occupied {
            Ok(_) if policy == CollisionPolicy::Skip => item.included = false,
            Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                let filename = item
                    .destination
                    .file_name()
                    .ok_or_else(|| conflict(&item.destination))?;
                let identity = identity(&open_file(&item.destination, false)?)?;
                plan.replacements.insert(
                    item.destination.clone(),
                    Replacement {
                        backup: backup
                            .join(index.to_string())
                            .join("original")
                            .join(filename),
                        identity,
                    },
                );
            }
            Ok(_) => return Err(conflict(&item.destination)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    if !plan.items.iter().any(|item| item.included) {
        return Err(io::Error::other("コピー・移動するファイルがありません"));
    }
    plan.validate()?;
    Ok(plan)
}

fn keep_both(mut plan: Plan, extensions: Option<&str>, suffix: &str) -> io::Result<Plan> {
    let (prefix, tail) = suffix
        .split_once("{n}")
        .filter(|(prefix, tail)| !prefix.contains(['{', '}']) && !tail.contains(['{', '}']))
        .ok_or_else(|| io::Error::other("接尾辞に連番の {n} を1つ入れてください"))?;
    if !valid_filename(&format!("photo{prefix}2{tail}")) {
        return Err(io::Error::other("接尾辞を付けた名前がWindowsで使えません"));
    }
    let mut by_stem = BTreeMap::new();
    let mut members = Vec::<Vec<usize>>::new();
    let mut groups = Vec::with_capacity(plan.items.len());
    for (index, item) in plan.items.iter().enumerate() {
        let group = match item.owner {
            Some(owner) => groups[owner],
            None => {
                let key = if extensions.is_some() {
                    windows_key(&item.source.with_extension(""))
                } else {
                    windows_key(&item.source)
                };
                *by_stem.entry(key).or_insert_with(|| {
                    members.push(Vec::new());
                    members.len() - 1
                })
            }
        };
        groups.push(group);
        members[group].push(index);
    }
    let mut reserved = BTreeSet::new();
    let mut conflicts = Vec::new();
    for group in members {
        let original = group
            .iter()
            .map(|index| plan.items[*index].destination.clone());
        if !reserve_available(original, &mut reserved)? {
            conflicts.push(group);
        }
    }
    let mut last_used = BTreeMap::new();
    for group in conflicts {
        let first = &plan.items[group[0]].destination;
        let next = last_used
            .entry(windows_key(&first.with_extension("")))
            .or_insert(2u32);
        let revised = loop {
            let suffix = format!("{prefix}{next}{tail}");
            *next = next
                .checked_add(1)
                .ok_or_else(|| io::Error::other("連番の上限に達しました"))?;
            let names = group
                .iter()
                .map(|index| renamed_copy_target(&plan.items, *index, &suffix))
                .collect::<io::Result<Vec<_>>>()?;
            if reserve_available(names.iter().cloned(), &mut reserved)? {
                break names;
            }
        };
        for (index, path) in group.into_iter().zip(revised) {
            plan.items[index].destination = path;
        }
    }
    Ok(plan)
}

fn reserve_available(
    paths: impl IntoIterator<Item = PathBuf>,
    reserved: &mut BTreeSet<String>,
) -> io::Result<bool> {
    let mut group = BTreeSet::new();
    for path in paths {
        let key = windows_key(&path);
        if !group.insert(key.clone()) {
            return Err(conflict(&path));
        }
        if reserved.contains(&key) {
            return Ok(false);
        }
        match fs::symlink_metadata(&path) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    reserved.extend(group);
    Ok(true)
}

fn renamed_copy_target(items: &[PlannedFile], index: usize, suffix: &str) -> io::Result<PathBuf> {
    let item = &items[index];
    let primary = &items[item.owner.unwrap_or(index)];
    let mut filename = primary
        .destination
        .file_stem()
        .unwrap_or_default()
        .to_owned();
    filename.push(suffix);
    if let Some(extension) = primary.destination.extension() {
        filename.push(".");
        filename.push(extension);
    }
    if !filename.to_str().is_some_and(valid_filename) {
        return Err(io::Error::other("接尾辞を付けた名前がWindowsで使えません"));
    }
    let renamed = primary.destination.with_file_name(filename);
    let path = if item.related {
        related_name(&primary.source, &renamed, &item.source)?
    } else {
        renamed
    };
    let valid = path
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| valid_filename(name) && name.encode_utf16().count() <= 255);
    if !valid || path.parent() != item.destination.parent() {
        return Err(io::Error::other("接尾辞を付けた名前がWindowsで使えません"));
    }
    Ok(path)
}

fn plan_pairs(
    pairs: Vec<(PathBuf, PathBuf)>,
    copy: bool,
    quarantine: Option<Quarantine>,
    related_extensions: Option<&str>,
    skip_unchanged: bool,
) -> io::Result<Plan> {
    let mut items = Vec::new();
    let primary: BTreeSet<_> = pairs
        .iter()
        .map(|(source, _)| windows_key(source))
        .collect();
    let mut sources = BTreeMap::new();
    let mut related = RelatedFiles::new(related_extensions);
    for (source, destination) in &pairs {
        if skip_unchanged && source == destination {
            continue;
        }
        let owner = add(
            &mut items,
            &mut sources,
            source.clone(),
            destination.clone(),
            None,
        )?;
        for (path, target) in related.pairs(source, destination, &primary)? {
            add(&mut items, &mut sources, path, target, Some(owner))?;
        }
    }
    Ok(Plan {
        items,
        copy,
        quarantine,
        import: None,
        replacements: BTreeMap::new(),
    })
}

struct RelatedFiles {
    extensions: Option<BTreeSet<String>>,
    directories: BTreeMap<PathBuf, BTreeMap<String, Vec<PathBuf>>>,
}

impl RelatedFiles {
    fn new(extensions: Option<&str>) -> Self {
        let extensions = extensions.map(crate::catalog::related_extensions);
        Self {
            extensions,
            directories: BTreeMap::new(),
        }
    }

    fn pairs(
        &mut self,
        source: &Path,
        destination: &Path,
        primary: &BTreeSet<String>,
    ) -> io::Result<Vec<(PathBuf, PathBuf)>> {
        let Some(extensions) = &self.extensions else {
            return Ok(Vec::new());
        };
        let directory = source
            .parent()
            .ok_or_else(|| io::Error::other("元のフォルダがありません"))?;
        if !self.directories.contains_key(directory) {
            self.directories
                .insert(directory.to_owned(), index(directory, extensions)?);
        }
        [source.file_stem(), source.file_name()]
            .into_iter()
            .flatten()
            .filter_map(|key| {
                self.directories[directory].get(&key.to_string_lossy().to_lowercase())
            })
            .flatten()
            .filter(|path| {
                !primary.contains(&windows_key(path)) && related_to(source, path, extensions)
            })
            .map(|path| Ok((path.clone(), related_name(source, destination, path)?)))
            .collect()
    }
}

pub(crate) struct ReservedPreview {
    pub rows: Vec<ReservedRow>,
}

pub(crate) struct ReservedRow {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub bytes: u64,
    pub issue: Option<String>,
    pub overlap: bool,
    pub included: bool,
    pub parent: Option<usize>,
    identity: Option<Identity>,
}

impl ReservedPreview {
    pub fn includes(&self, row: &ReservedRow) -> bool {
        row.included
            && row.issue.is_none()
            && row.parent.is_none_or(|parent| {
                self.rows[parent].included && self.rows[parent].issue.is_none()
            })
    }

    pub fn plan(&self) -> io::Result<Plan> {
        let mut sources = BTreeSet::new();
        let mut targets = BTreeSet::new();
        let mut children = Vec::new();
        let mut primaries = Vec::new();
        for row in self.rows.iter().filter(|row| self.includes(row)) {
            let id = row
                .identity
                .as_ref()
                .ok_or_else(|| io::Error::other("元ファイルを確認できません"))?;
            if !sources.insert(windows_key(&row.source))
                || !targets.insert(windows_key(&row.destination))
            {
                return Err(io::Error::other(
                    "重複するファイルか移動先があります。該当する行のチェックを外してください",
                ));
            }
            let target = if row.parent.is_some() {
                &mut children
            } else {
                &mut primaries
            };
            target.push(PlannedFile {
                source: row.source.clone(),
                destination: row.destination.clone(),
                related: row.parent.is_some(),
                included: true,
                id: id.clone(),
                owner: None,
            });
        }
        if children.is_empty() && primaries.is_empty() {
            return Err(io::Error::other("移動するファイルを選んでください"));
        }
        // Apply sidecars first so an interrupted move can be retried through the primary reservation.
        children.extend(primaries);
        Ok(Plan {
            items: children,
            copy: false,
            quarantine: None,
            import: None,
            replacements: BTreeMap::new(),
        })
    }
}

fn reserved_row(source: PathBuf, destination: PathBuf, parent: Option<usize>) -> ReservedRow {
    let mut row = ReservedRow {
        source,
        destination,
        bytes: 0,
        issue: None,
        overlap: false,
        included: true,
        parent,
        identity: None,
    };
    match open_file(&row.source, false)
        .and_then(|file| Ok((identity(&file)?, file.metadata()?.len())))
    {
        Ok((id, bytes)) => {
            row.identity = Some(id);
            row.bytes = bytes;
        }
        Err(error) => row.issue = Some(format!("元ファイルを開けません ({error})")),
    }
    row
}

pub(crate) fn preview_reserved_moves(
    reservations: Vec<(PathBuf, PathBuf)>,
    extensions: Option<&str>,
) -> ReservedPreview {
    preview_reserved_moves_while(reservations, extensions, &|| true)
        .expect("an unconditional preview cannot be cancelled")
}

pub(crate) fn preview_reserved_moves_while(
    reservations: Vec<(PathBuf, PathBuf)>,
    extensions: Option<&str>,
    wanted: &dyn Fn() -> bool,
) -> Option<ReservedPreview> {
    let primary: BTreeSet<_> = reservations
        .iter()
        .map(|(source, _)| windows_key(source))
        .collect();
    let mut rows = Vec::new();
    let mut related = RelatedFiles::new(extensions);
    let mut folders = BTreeMap::new();
    for (source, folder) in reservations {
        if !wanted() {
            return None;
        }
        let destination = folder.join(source.file_name().unwrap_or_default());
        let owner = rows.len();
        rows.push(reserved_row(source.clone(), destination.clone(), None));
        let primary_row = &mut rows[owner];
        let available = *folders
            .entry(folder)
            .or_insert_with_key(|folder| folder.is_dir());
        if !available {
            primary_row.issue = Some("移動先を開けません。接続してから再確認してください".into());
        } else if primary_row.issue.is_none() {
            match related.pairs(&source, &destination, &primary) {
                Ok(pairs) => {
                    let mut seen = BTreeSet::new();
                    for (path, target) in pairs {
                        if seen.insert(windows_key(&path)) {
                            rows.push(reserved_row(path, target, Some(owner)));
                        }
                    }
                }
                Err(error) => {
                    rows[owner].issue = Some(format!("関連ファイルを確認できません ({error})"))
                }
            }
        }
    }
    let mut source_counts = BTreeMap::new();
    let mut target_counts = BTreeMap::new();
    for row in &rows {
        *source_counts
            .entry(windows_key(&row.source))
            .or_insert(0usize) += 1;
        *target_counts
            .entry(windows_key(&row.destination))
            .or_insert(0usize) += 1;
    }
    for row in &mut rows {
        if !wanted() {
            return None;
        }
        let source = windows_key(&row.source);
        let destination = windows_key(&row.destination);
        row.overlap = source_counts[&source] > 1 || target_counts[&destination] > 1;
        if row.issue.is_none() {
            row.issue = if source == destination {
                Some("元と移動先が同じです".into())
            } else {
                match fs::symlink_metadata(&row.destination) {
                    Ok(_) => Some("移動先に同名ファイルがあります".into()),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                    Err(error) => Some(format!("移動先を確認できません ({error})")),
                }
            };
        }
        row.included = row.issue.is_none() && !row.overlap;
    }
    Some(ReservedPreview { rows })
}

fn add(
    items: &mut Vec<PlannedFile>,
    sources: &mut BTreeMap<String, (String, usize)>,
    source: PathBuf,
    destination: PathBuf,
    owner: Option<usize>,
) -> io::Result<usize> {
    let target = windows_key(&destination);
    let from = windows_key(&source);
    if let Some((previous, index)) = sources.get(&from) {
        if previous == &target {
            return Ok(*index);
        }
        return Err(io::Error::other(format!(
            "関連ファイルに異なる移動先が指定されています。{}",
            source.display()
        )));
    }
    let id = identity(&open_file(&source, false)?)?;
    let index = items.len();
    sources.insert(from, (target, index));
    items.push(PlannedFile {
        source,
        destination,
        related: owner.is_some(),
        included: true,
        id,
        owner,
    });
    Ok(index)
}

impl Plan {
    pub(crate) fn replaces(&self, item: &PlannedFile) -> bool {
        self.replacements.contains_key(&item.destination)
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        self.validate_items(self.items.iter().filter(|item| item.included))
    }

    fn validate_items<'a>(&self, items: impl Iterator<Item = &'a PlannedFile>) -> io::Result<()> {
        let mut targets = BTreeSet::new();
        for item in items {
            let target = windows_key(&item.destination);
            if item.source == item.destination {
                return Err(io::Error::other(format!(
                    "元と移動先が同じです。{}",
                    item.source.display()
                )));
            }
            if !targets.insert(target.clone()) {
                return Err(io::Error::other(format!(
                    "複数のファイルの移動先が重なっています。{}",
                    item.destination.display()
                )));
            }
            match fs::symlink_metadata(&item.destination) {
                Ok(_) if target == windows_key(&item.source) => {
                    if item.source.canonicalize()? != item.destination.canonicalize()? {
                        return Err(conflict(&item.destination));
                    }
                }
                Ok(_)
                    if self
                        .replacements
                        .get(&item.destination)
                        .is_some_and(|saved| {
                            open_file(&item.destination, false)
                                .and_then(|handle| identity(&handle))
                                .is_ok_and(|id| id == saved.identity)
                        }) => {}
                Ok(_) => return Err(conflict(&item.destination)),
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        && self.replacements.contains_key(&item.destination) =>
                {
                    return Err(conflict(&item.destination));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

fn conflict(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("同名ファイルがあります。{}", path.display()),
    )
}

fn index(
    directory: &Path,
    extensions: &BTreeSet<String>,
) -> io::Result<BTreeMap<String, Vec<PathBuf>>> {
    let mut files: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if (extensions.contains(&extension(&path)) || camera_pair(&path))
            && entry.file_type()?.is_file()
        {
            let key = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            files.entry(key).or_default().push(path);
        }
    }
    for related in files.values_mut() {
        related.sort_unstable();
    }
    Ok(files)
}

fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn camera_pair(path: &Path) -> bool {
    crate::catalog::is_raw(path) || matches!(extension(path).as_str(), "jpg" | "jpeg" | "jfif")
}

pub(crate) fn photo_set_key(path: &Path) -> Option<String> {
    camera_pair(path).then(|| windows_key(&path.with_extension("")))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PhotoSetKind {
    Raw,
    Jpeg,
    Xmp,
}

impl PhotoSetKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Raw => "RAW",
            Self::Jpeg => "JPEG",
            Self::Xmp => "XMP",
        }
    }
}

#[derive(Clone)]
pub(crate) struct PhotoSetFile {
    pub path: PathBuf,
    pub kind: PhotoSetKind,
    pub bytes: u64,
    pub attachment: Option<PathBuf>,
}

pub(crate) fn photo_set_files(seed: &Path) -> io::Result<Vec<PhotoSetFile>> {
    let parent = seed
        .parent()
        .ok_or_else(|| io::Error::other("元のフォルダがありません"))?;
    let key =
        photo_set_key(seed).ok_or_else(|| io::Error::other("RAWまたはJPEGを選んでください"))?;
    let mut photos = Vec::new();
    let mut sidecars = Vec::new();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let path = entry.path();
        if photo_set_key(&path).as_ref() == Some(&key) && entry.file_type()?.is_file() {
            let kind = if crate::catalog::is_raw(&path) {
                PhotoSetKind::Raw
            } else {
                PhotoSetKind::Jpeg
            };
            photos.push(PhotoSetFile {
                path,
                kind,
                bytes: entry.metadata()?.len(),
                attachment: None,
            });
        } else if extension(&path) == "xmp" {
            let basename = path.with_extension("");
            if (windows_key(&basename) == key || photo_set_key(&basename).as_ref() == Some(&key))
                && entry.file_type()?.is_file()
            {
                sidecars.push(entry);
            }
        }
    }
    if !photos
        .iter()
        .any(|file| windows_key(&file.path) == windows_key(seed))
    {
        return Err(io::Error::other("選んだ写真をフォルダから読み込めません"));
    }
    photos.sort_by(|left, right| left.path.cmp(&right.path));
    let members: BTreeMap<_, _> = photos
        .iter()
        .map(|file| (windows_key(&file.path), file.path.clone()))
        .collect();
    let mut companions = Vec::new();
    for entry in sidecars {
        let path = entry.path();
        let stem = windows_key(&path.with_extension(""));
        if stem == key || members.contains_key(&stem) {
            companions.push(PhotoSetFile {
                path,
                kind: PhotoSetKind::Xmp,
                bytes: entry.metadata()?.len(),
                attachment: members.get(&stem).cloned(),
            });
        }
    }
    companions.sort_by(|left, right| left.path.cmp(&right.path));
    photos.extend(companions);
    Ok(photos)
}

pub(crate) enum PhotoSetAction {
    Rename(String),
    Move(PathBuf),
}

pub(crate) fn plan_photo_set(members: &[PhotoSetFile], action: PhotoSetAction) -> io::Result<Plan> {
    let folder = match &action {
        PhotoSetAction::Move(folder) if folder.is_dir() => Some(std::path::absolute(folder)?),
        PhotoSetAction::Move(_) => return Err(io::Error::other("移動先のフォルダを開けません")),
        PhotoSetAction::Rename(name) if valid_filename(name) => None,
        PhotoSetAction::Rename(_) => {
            return Err(io::Error::other(
                "Windowsで使える新しい名前を入力してください",
            ));
        }
    };
    let mut pairs = Vec::with_capacity(members.len());
    for member in members {
        let path = &member.path;
        let destination = if let Some(folder) = &folder {
            folder.join(path.file_name().ok_or_else(invalid_history)?)
        } else if let PhotoSetAction::Rename(name) = &action {
            let mut filename = std::ffi::OsString::from(name);
            for suffix in member
                .attachment
                .as_deref()
                .and_then(Path::extension)
                .into_iter()
                .chain(path.extension())
            {
                filename.push(".");
                filename.push(suffix);
            }
            let valid = filename
                .to_str()
                .is_some_and(|name| valid_filename(name) && name.encode_utf16().count() <= 255);
            if !valid {
                return Err(io::Error::other(
                    "拡張子を含むファイル名がWindowsで使えません",
                ));
            }
            path.with_file_name(filename)
        } else {
            unreachable!("photo set rename or move")
        };
        pairs.push((path.clone(), destination));
    }
    let plan = plan_pairs(pairs, false, None, None, true)?;
    if plan.items.is_empty() {
        return Err(io::Error::other("変更するファイルがありません"));
    }
    plan.validate()?;
    Ok(plan)
}

fn related_to(source: &Path, candidate: &Path, extensions: &BTreeSet<String>) -> bool {
    extensions.contains(&extension(candidate))
        || camera_pair(source)
            && camera_pair(candidate)
            && crate::catalog::is_raw(source) != crate::catalog::is_raw(candidate)
}

fn windows_key(path: &Path) -> String {
    path.as_os_str().to_string_lossy().to_lowercase()
}

fn related_name(source: &Path, destination: &Path, related: &Path) -> io::Result<PathBuf> {
    if source.file_name() == destination.file_name() {
        return Ok(destination.with_file_name(
            related
                .file_name()
                .ok_or_else(|| io::Error::other("関連ファイルの名前がありません"))?,
        ));
    }
    let own_name = |part: Option<&OsStr>| part.unwrap_or_default().to_owned();
    let related_stem = own_name(related.file_stem());
    let source_name = own_name(source.file_name());
    let mut name = if related_stem.to_string_lossy().to_lowercase()
        == source_name.to_string_lossy().to_lowercase()
    {
        own_name(destination.file_name())
    } else {
        own_name(destination.file_stem())
    };
    if let Some(extension) = related.extension() {
        name.push(".");
        name.push(extension);
    }
    Ok(destination.with_file_name(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_copy_names_keep_related_files_together_and_preserve_free_names() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("撮影A");
        let b = temp.path().join("撮影B");
        let destination = temp.path().join("保存");
        for folder in [&a, &b, &destination] {
            fs::create_dir(folder).unwrap();
        }
        let raw = a.join("桜.ARW");
        let jpeg = a.join("桜.JPG");
        let sidecar = a.join("桜.JPG.xmp");
        let plain = b.join("桜 (2).JPG");
        for source in [&raw, &jpeg, &sidecar, &plain] {
            fs::write(
                source,
                source.file_name().unwrap().to_string_lossy().as_bytes(),
            )
            .unwrap();
        }
        fs::write(destination.join("桜.JPG"), b"existing").unwrap();
        let request = Request::Copy {
            sources: vec![raw, jpeg, plain],
            destination: destination.clone(),
        };
        assert!(plan_copy_with_suffix(request.clone(), Some("xmp"), "/{n}").is_err());
        let checked = plan_copy_with_suffix(request, Some("xmp"), " ({n})").unwrap();
        assert_eq!(
            checked
                .items
                .iter()
                .map(|item| item.destination.file_name().unwrap())
                .collect::<Vec<_>>(),
            ["桜 (3).ARW", "桜 (3).JPG", "桜 (3).JPG.xmp", "桜 (2).JPG"]
        );
        let report = execute(temp.path(), Request::Apply(checked), Options::default());
        assert!(report.error.is_none(), "{:?}", report.error);
        assert_eq!(report.copies.len(), 4);
        assert_eq!(fs::read(destination.join("桜.JPG")).unwrap(), b"existing");
        assert_eq!(
            fs::read(destination.join("桜 (3).JPG.xmp")).unwrap(),
            "桜.JPG.xmp".as_bytes()
        );
    }

    #[test]
    fn related_rename_keeps_file_suffixes_and_respects_preview_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("journal");
        for filename in [
            "photo.ARW",
            "photo.jpg",
            "photo.xmp",
            "photo.ARW.xmp",
            "photo.txt",
        ] {
            fs::write(dir.path().join(filename), filename).unwrap();
        }
        let source = dir.path().join("photo.ARW");
        let mut checked = plan(
            Request::Rename {
                source: source.clone(),
                name: "選定.ARW".into(),
            },
            Some("xmp"),
        )
        .unwrap();
        assert_eq!(checked.items.len(), 4);
        checked
            .items
            .iter_mut()
            .find(|item| item.source.ends_with("photo.jpg"))
            .unwrap()
            .included = false;
        let result = execute(&root, Request::Apply(checked), Options::default());
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(result.changes.len(), 3);
        assert!(dir.path().join("選定.ARW.xmp").is_file());
        assert!(dir.path().join("選定.xmp").is_file());
        assert!(dir.path().join("photo.jpg").is_file());
        assert!(dir.path().join("photo.txt").is_file());
        let result = execute(&root, Request::Undo, Options::default());
        assert!(
            result.error.is_none(),
            "{:?} {:?}",
            result.error,
            result.changes
        );
        assert_eq!(result.changes.len(), 3, "{:?}", result.changes);
        assert!(source.is_file());
        assert!(
            dir.path().join("photo.ARW.xmp").is_file(),
            "{:?} {:?}",
            result.changes,
            fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .map(|item| item.file_name())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn copies_a_read_only_source_without_replacing_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("dest");
        fs::create_dir(&destination).unwrap();
        let source = dir.path().join("test.jpg");
        let target = destination.join("test.jpg");
        fs::write(&source, b"image").unwrap();
        let mut permissions = fs::metadata(&source).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&source, permissions.clone()).unwrap();
        let copy = || {
            execute(
                dir.path(),
                Request::Copy {
                    sources: vec![source.clone()],
                    destination: destination.clone(),
                },
                Options::default(),
            )
        };
        let output = copy();
        assert!(output.error.is_none(), "{:?}", output.error);
        assert_eq!(output.copies.len(), 1);
        assert_eq!(fs::read(&target).unwrap(), b"image");
        assert!(fs::metadata(&target).unwrap().permissions().readonly());
        assert!(copy().error.is_some());
        assert_eq!(fs::read(&source).unwrap(), b"image");
        permissions.set_readonly(false);
        fs::set_permissions(&source, permissions.clone()).unwrap();
        fs::set_permissions(&target, permissions).unwrap();
    }
}
