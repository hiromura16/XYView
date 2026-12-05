use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use eframe::egui::Context;

pub struct Photo {
    pub name: String,
    pub search_name: String,
    pub path: Arc<Path>,
    pub video: bool,
    pub raw: bool,
    pub pdf: bool,
    pub hdr: Option<crate::hdr::Format>,
    pub extra: Option<ExtraFile>,
}

impl Photo {
    pub fn is_visual(&self) -> bool {
        self.extra.is_none()
    }

    pub fn is_still(&self) -> bool {
        self.is_visual() && !self.video
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExtraFile {
    Sidecar,
    Audio,
}

impl ExtraFile {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sidecar => "関連ファイル",
            Self::Audio => "音声ファイル",
        }
    }
}

#[derive(Clone, Default)]
pub struct ExtraFiles {
    sidecars: Option<BTreeSet<String>>,
    audio: bool,
}

impl ExtraFiles {
    pub fn new(sidecars: Option<&str>, audio: bool) -> Self {
        Self {
            sidecars: sidecars.map(related_extensions),
            audio,
        }
    }

    fn classify(&self, extension: &str) -> Option<ExtraFile> {
        if audio_extension(extension) {
            return self.audio.then_some(ExtraFile::Audio);
        }
        self.sidecars
            .as_ref()
            .filter(|extensions| extensions.contains(extension))
            .map(|_| ExtraFile::Sidecar)
    }
}

pub(crate) fn related_extensions(list: &str) -> BTreeSet<String> {
    list.split([',', '、', ';'])
        .map(|part| part.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()))
        .collect()
}

pub enum Change {
    Batch(Vec<Photo>),
    Subfolders(Vec<Subfolder>),
    Sorted(Orders),
    Skipped(usize),
    Failed(std::io::Error),
}

pub struct Subfolder {
    pub name: String,
    pub path: PathBuf,
}

pub struct Orders {
    pub names: Vec<usize>,
    #[cfg(feature = "qa")]
    pub elapsed: Duration,
}

pub struct Scanner {
    active: Arc<AtomicU64>,
}

impl Scanner {
    pub fn new() -> Self {
        Self {
            active: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn open(
        &self,
        folder: PathBuf,
        recursive: bool,
        hidden: bool,
        preferred: Option<PathBuf>,
        extras: ExtraFiles,
        repaint: Context,
    ) -> Receiver<Change> {
        let ticket = self.active.fetch_add(1, Ordering::Relaxed) + 1;
        let active = Arc::clone(&self.active);
        let (sender, receiver) = mpsc::sync_channel(8);
        std::thread::spawn(move || {
            if let Err(error) = scan(
                &folder,
                recursive,
                hidden,
                preferred.as_deref(),
                &extras,
                &sender,
                &repaint,
                &active,
                ticket,
            ) {
                let _ = sender.send(Change::Failed(error));
                repaint.request_repaint();
            }
        });
        receiver
    }

    pub fn open_list(
        &self,
        path: PathBuf,
        hidden: bool,
        extras: ExtraFiles,
        repaint: Context,
    ) -> Receiver<Change> {
        self.open_paths(hidden, false, extras, repaint, move |_, _| {
            Ok(
                crate::file_list::Playlist::open(&path)?
                    .map(|entry| entry.map(ScanPath::unchecked)),
            )
        })
    }

    pub fn open_album(
        &self,
        paths: Vec<PathBuf>,
        hidden: bool,
        extras: ExtraFiles,
        repaint: Context,
    ) -> Receiver<Change> {
        self.open_paths(hidden, false, extras, repaint, move |_, _| {
            Ok(paths.into_iter().map(|path| Ok(ScanPath::unchecked(path))))
        })
    }

    pub fn open_catalog(
        &self,
        registry: crate::settings::CatalogRegistry,
        hidden: bool,
        extras: ExtraFiles,
        repaint: Context,
    ) -> Receiver<Change> {
        let discovered = extras.clone();
        self.open_paths(hidden, true, extras, repaint, move |active, ticket| {
            Ok(CatalogPaths::new(
                registry, hidden, discovered, active, ticket,
            ))
        })
    }

    fn open_paths<I: IntoIterator<Item = std::io::Result<ScanPath>>>(
        &self,
        hidden: bool,
        skip_errors: bool,
        extras: ExtraFiles,
        repaint: Context,
        open: impl FnOnce(Arc<AtomicU64>, u64) -> std::io::Result<I> + Send + 'static,
    ) -> Receiver<Change> {
        let ticket = self.active.fetch_add(1, Ordering::Relaxed) + 1;
        let active = Arc::clone(&self.active);
        let (sender, receiver) = mpsc::sync_channel(8);
        std::thread::spawn(move || {
            if let Err(error) = open(Arc::clone(&active), ticket).and_then(|paths| {
                scan_paths(
                    paths,
                    hidden,
                    skip_errors,
                    &extras,
                    &sender,
                    &repaint,
                    &active,
                    ticket,
                )
            }) {
                let _ = sender.send(Change::Failed(error));
                repaint.request_repaint();
            }
        });
        receiver
    }
}

struct ScanPath {
    path: PathBuf,
    directory_entry: Option<fs::DirEntry>,
}

impl ScanPath {
    fn unchecked(path: PathBuf) -> Self {
        Self {
            path,
            directory_entry: None,
        }
    }

    fn visible(&self, hidden: bool, reuse_directory_entry: bool) -> bool {
        if reuse_directory_entry && let Some(entry) = &self.directory_entry {
            hidden || !entry_is_hidden(entry)
        } else {
            self.path
                .metadata()
                .is_ok_and(|meta| meta.is_file() && (hidden || !metadata_hidden(&self.path, &meta)))
        }
    }
}

fn scan_paths(
    paths: impl IntoIterator<Item = std::io::Result<ScanPath>>,
    hidden: bool,
    skip_errors: bool,
    extras: &ExtraFiles,
    sender: &SyncSender<Change>,
    repaint: &Context,
    active: &AtomicU64,
    ticket: u64,
) -> std::io::Result<()> {
    let mut keys = Vec::new();
    let mut batch = Vec::new();
    let mut seen = HashSet::new();
    let mut skipped = 0usize;
    let mut last_batch = Instant::now();
    #[cfg(feature = "qa")]
    let reuse_directory_entry = !crate::qa::repeated_catalog_metadata();
    #[cfg(not(feature = "qa"))]
    let reuse_directory_entry = true;
    for entry in paths {
        if active.load(Ordering::Relaxed) != ticket {
            return Ok(());
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) if skip_errors => {
                skipped += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        let extension = extension(&entry.path);
        let video = video_extension(&extension);
        let raw = raw_extension(&extension);
        let pdf = pdf_extension(&extension);
        let extra = if video || raw || pdf || image_extension(&extension) {
            None
        } else if let Some(extra) = extras.classify(&extension) {
            Some(extra)
        } else {
            skipped += 1;
            continue;
        };
        if !entry.visible(hidden, reuse_directory_entry) {
            skipped += 1;
            continue;
        }
        let entry: Arc<Path> = Arc::from(entry.path);
        if !seen.insert(Arc::clone(&entry)) {
            continue;
        }
        let name = entry
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let search_name = name.to_lowercase();
        keys.push(search_name.clone());
        batch.push(Photo {
            name,
            search_name,
            path: entry,
            video,
            raw,
            pdf,
            hdr: crate::hdr::Format::from_lowercase(&extension),
            extra,
        });
        let limit = if keys.len() <= 64 { 16 } else { 192 };
        if batch.len() >= limit || last_batch.elapsed() >= Duration::from_millis(12) {
            if sender
                .send(Change::Batch(std::mem::take(&mut batch)))
                .is_err()
            {
                return Ok(());
            }
            repaint.request_repaint();
            last_batch = Instant::now();
        }
    }
    if !batch.is_empty() && sender.send(Change::Batch(batch)).is_err() {
        return Ok(());
    }
    if skipped != 0 {
        let _ = sender.send(Change::Skipped(skipped));
    }
    notify_sorted(keys, sender, repaint, active, ticket);
    Ok(())
}

struct CatalogPaths {
    roots: std::collections::btree_map::IntoIter<PathBuf, bool>,
    additional: std::vec::IntoIter<PathBuf>,
    excluded: std::collections::BTreeSet<PathBuf>,
    pending: Vec<(fs::ReadDir, bool)>,
    visited: HashMap<PathBuf, bool>,
    hidden: bool,
    active: Arc<AtomicU64>,
    ticket: u64,
    extras: ExtraFiles,
}

impl CatalogPaths {
    fn new(
        registry: crate::settings::CatalogRegistry,
        hidden: bool,
        extras: ExtraFiles,
        active: Arc<AtomicU64>,
        ticket: u64,
    ) -> Self {
        let additional = registry
            .files
            .iter()
            .filter(|path| !registry.excluded(path) && !registry.covered_by_folder(path))
            .cloned()
            .collect::<Vec<_>>()
            .into_iter();
        Self {
            roots: registry.roots.into_iter(),
            additional,
            excluded: registry.excluded,
            pending: Vec::new(),
            visited: HashMap::new(),
            hidden,
            active,
            ticket,
            extras,
        }
    }

    fn excluded(&self, path: &Path) -> bool {
        self.excluded.iter().any(|folder| path.starts_with(folder))
    }

    fn enter(&mut self, path: PathBuf, recursive: bool) -> std::io::Result<()> {
        if self.excluded(&path)
            || self
                .visited
                .get(&path)
                .is_some_and(|scanned| *scanned || !recursive)
        {
            return Ok(());
        }
        let entries = fs::read_dir(&path)?;
        self.visited.insert(path, recursive);
        self.pending.push((entries, recursive));
        Ok(())
    }
}

pub(crate) fn catalog_paths(
    registry: crate::settings::CatalogRegistry,
    hidden: bool,
) -> impl Iterator<Item = std::io::Result<PathBuf>> {
    CatalogPaths::new(
        registry,
        hidden,
        ExtraFiles::default(),
        Arc::new(AtomicU64::new(0)),
        0,
    )
    .map(|entry| entry.map(|entry| entry.path))
}
impl Iterator for CatalogPaths {
    type Item = std::io::Result<ScanPath>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.active.load(Ordering::Relaxed) == self.ticket {
            if let Some(path) = self.additional.next() {
                if supported(&path) || self.extras.classify(&extension(&path)).is_some() {
                    return Some(Ok(ScanPath::unchecked(path)));
                }
                continue;
            }
            let Some((entries, recursive)) = self.pending.last_mut() else {
                let (root, recursive) = self.roots.next()?;
                if let Err(error) = self.enter(root, recursive) {
                    return Some(Err(error));
                }
                continue;
            };
            let recursive = *recursive;
            let Some(entry) = entries.next() else {
                self.pending.pop();
                continue;
            };
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => return Some(Err(error)),
            };
            let path = entry.path();
            if self.excluded(&path) {
                continue;
            }
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) => return Some(Err(error)),
            };
            if recursive
                && kind.is_dir()
                && (self.hidden || !entry_is_hidden(&entry))
                && can_walk(&entry, kind)
            {
                if let Err(error) = self.enter(path, true) {
                    return Some(Err(error));
                }
            } else if kind.is_file()
                && (supported(&path) || self.extras.classify(&extension(&path)).is_some())
            {
                return Some(Ok(ScanPath {
                    path,
                    directory_entry: Some(entry),
                }));
            }
        }
        None
    }
}

fn scan(
    folder: &Path,
    recursive: bool,
    hidden: bool,
    preferred: Option<&Path>,
    extras: &ExtraFiles,
    sender: &SyncSender<Change>,
    repaint: &Context,
    active: &AtomicU64,
    ticket: u64,
) -> std::io::Result<()> {
    let mut keys = Vec::new();
    let mut batch = Vec::with_capacity(32);
    let mut last_batch = Instant::now();
    let mut root = Some(fs::read_dir(folder)?);
    let mut folders: Vec<PathBuf> = Vec::new();
    if let Some(path) = preferred {
        let extension = extension(path);
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let search_name = name.to_lowercase();
        keys.push(search_name.clone());
        if sender
            .send(Change::Batch(vec![Photo {
                name,
                search_name,
                path: Arc::from(path),
                video: video_extension(&extension),
                raw: raw_extension(&extension),
                pdf: pdf_extension(&extension),
                hdr: crate::hdr::Format::from_lowercase(&extension),
                extra: None,
            }]))
            .is_err()
        {
            return Ok(());
        }
        repaint.request_repaint();
    }
    loop {
        let at_root = root.is_some();
        let Some(entries) = root.take().or_else(|| {
            std::iter::from_fn(|| folders.pop()).find_map(|folder| fs::read_dir(folder).ok())
        }) else {
            break;
        };
        let mut subfolders = Vec::new();
        for item in entries {
            if active.load(Ordering::Relaxed) != ticket {
                return Ok(());
            }
            let Ok(item) = item else { continue };
            if !hidden && entry_is_hidden(&item) {
                continue;
            }
            let path = item.path();
            let Ok(kind) = item.file_type() else { continue };
            if directory_entry(&item, kind) {
                if recursive && can_walk(&item, kind) {
                    folders.push(path.clone());
                }
                if at_root {
                    let name = item.file_name().to_string_lossy().into_owned();
                    subfolders.push((name.to_lowercase(), Subfolder { name, path }));
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            if at_root && preferred.is_some_and(|first| same_entry(first, &path)) {
                continue;
            }
            let extension = extension(&path);
            let video = video_extension(&extension);
            let raw = raw_extension(&extension);
            let pdf = pdf_extension(&extension);
            let extra = if video || raw || pdf || image_extension(&extension) {
                None
            } else if let Some(extra) = extras.classify(&extension) {
                Some(extra)
            } else {
                continue;
            };
            let name = item.file_name().to_string_lossy().into_owned();
            let search_name = name.to_lowercase();
            keys.push(search_name.clone());
            batch.push(Photo {
                name,
                search_name,
                path: Arc::from(path),
                video,
                raw,
                pdf,
                hdr: crate::hdr::Format::from_lowercase(&extension),
                extra,
            });
            let batch_size = if keys.len() <= 64 { 16 } else { 192 };
            if batch.len() >= batch_size || last_batch.elapsed() >= Duration::from_millis(12) {
                if sender
                    .send(Change::Batch(std::mem::take(&mut batch)))
                    .is_err()
                {
                    return Ok(());
                }
                repaint.request_repaint();
                last_batch = Instant::now();
            }
        }
        if at_root && !subfolders.is_empty() {
            subfolders.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.name.cmp(&b.1.name)));
            if sender
                .send(Change::Subfolders(
                    subfolders.into_iter().map(|(_, item)| item).collect(),
                ))
                .is_err()
            {
                return Ok(());
            }
            repaint.request_repaint();
        }
    }
    if !batch.is_empty() {
        if sender.send(Change::Batch(batch)).is_err() {
            return Ok(());
        }
        repaint.request_repaint();
    }
    notify_sorted(keys, sender, repaint, active, ticket);
    Ok(())
}

fn notify_sorted(
    keys: Vec<String>,
    sender: &SyncSender<Change>,
    repaint: &Context,
    active: &AtomicU64,
    ticket: u64,
) {
    if active.load(Ordering::Relaxed) == ticket {
        #[cfg(feature = "qa")]
        let started = Instant::now();
        let mut names: Vec<_> = (0..keys.len()).collect();
        names.sort_unstable_by(|a, b| keys[*a].cmp(&keys[*b]).then(a.cmp(b)));
        let _ = sender.send(Change::Sorted(Orders {
            names,
            #[cfg(feature = "qa")]
            elapsed: started.elapsed(),
        }));
        repaint.request_repaint();
    }
}

pub(crate) fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn same_entry(first: &Path, other: &Path) -> bool {
    if first == other {
        return true;
    }
    #[cfg(windows)]
    if first
        .as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&other.as_os_str().to_string_lossy())
    {
        use std::os::windows::fs::MetadataExt;
        return first
            .metadata()
            .ok()
            .zip(other.metadata().ok())
            .is_some_and(|(a, b)| {
                a.creation_time() == b.creation_time()
                    && a.last_write_time() == b.last_write_time()
                    && a.file_size() == b.file_size()
            });
    }
    false
}

pub fn entry_is_hidden(entry: &fs::DirEntry) -> bool {
    #[cfg(windows)]
    {
        entry.metadata().is_ok_and(|info| windows_hidden(&info))
    }
    #[cfg(not(windows))]
    {
        entry.file_name().as_encoded_bytes().starts_with(b".")
    }
}

fn metadata_hidden(_path: &Path, _metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        windows_hidden(_metadata)
    }
    #[cfg(not(windows))]
    {
        _path
            .file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
    }
}

#[cfg(windows)]
fn windows_hidden(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
    metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0
}

pub fn directory_entry(entry: &fs::DirEntry, kind: fs::FileType) -> bool {
    kind.is_dir()
        || kind.is_symlink() && fs::metadata(entry.path()).is_ok_and(|target| target.is_dir())
}

pub(crate) fn can_walk(entry: &fs::DirEntry, kind: fs::FileType) -> bool {
    if !kind.is_dir() || kind.is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        entry
            .metadata()
            .is_ok_and(|data| data.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        true
    }
}

pub fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            let extension = extension.to_ascii_lowercase();
            video_extension(&extension)
                || raw_extension(&extension)
                || image_extension(&extension)
                || pdf_extension(&extension)
        })
}

pub fn is_raw(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|ext| raw_extension(&ext.to_ascii_lowercase()))
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| video_extension(&ext.to_ascii_lowercase()))
}

pub fn is_pdf(path: &Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .and_then(|part| part.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn pdf_extension(extension: &str) -> bool {
    cfg!(windows) && extension == "pdf"
}

fn audio_extension(ext: &str) -> bool {
    matches!(
        ext,
        "aac"
            | "aif"
            | "aiff"
            | "alac"
            | "flac"
            | "m4a"
            | "mp3"
            | "ogg"
            | "oga"
            | "opus"
            | "wav"
            | "wma"
    )
}

fn raw_extension(extension: &str) -> bool {
    matches!(
        extension,
        "dng"
            | "cr2"
            | "cr3"
            | "crw"
            | "nef"
            | "nrw"
            | "arw"
            | "srf"
            | "sr2"
            | "raf"
            | "orf"
            | "rw2"
            | "rwl"
            | "pef"
            | "srw"
            | "x3f"
            | "erf"
            | "3fr"
            | "fff"
            | "iiq"
            | "mos"
            | "mrw"
            | "kdc"
            | "dcr"
            | "r3d"
    )
}

fn image_extension(extension: &str) -> bool {
    matches!(
        extension,
        "jpg"
            | "jpeg"
            | "jfif"
            | "png"
            | "apng"
            | "webp"
            | "gif"
            | "bmp"
            | "tif"
            | "tiff"
            | "ico"
            | "heic"
            | "heif"
            | "avif"
            | "exr"
            | "hdr"
            | "rgbe"
            | "pic"
    )
}

fn video_extension(extension: &str) -> bool {
    matches!(
        extension,
        "mp4"
            | "m4v"
            | "mov"
            | "mkv"
            | "webm"
            | "avi"
            | "wmv"
            | "mpg"
            | "mpeg"
            | "mts"
            | "m2ts"
            | "flv"
            | "3gp"
            | "ogv"
    )
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn registered_folders_skip_exclusions_and_collect_overlaps_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("写真");
        let other = dir.path().join("別の登録");
        let child = root.join("子");
        let omitted = child.join("除外");
        for folder in [&omitted, &other] {
            fs::create_dir_all(folder).unwrap();
        }
        for path in [
            root.join("a.jpg"),
            other.join("b.png"),
            child.join("c.mp4"),
            omitted.join("outside.jpg"),
        ] {
            fs::write(path, b"test image").unwrap();
        }
        let mut registry = crate::settings::CatalogRegistry::default();
        registry.roots.extend([
            (root, true),
            (child, false),
            (other, false),
            (dir.path().join("未接続"), true),
        ]);
        registry.excluded.insert(omitted);
        let scanner = Scanner::new();
        let stream =
            scanner.open_catalog(registry, true, ExtraFiles::default(), Context::default());
        let mut photos = Vec::new();
        let mut skipped = 0;
        loop {
            match stream.recv_timeout(Duration::from_secs(5)).unwrap() {
                Change::Batch(batch) => photos.extend(batch.into_iter().map(|photo| photo.name)),
                Change::Skipped(count) => skipped = count,
                Change::Sorted(_) => break,
                Change::Failed(error) => panic!("{error}"),
                Change::Subfolders(_) => unreachable!(),
            }
        }
        photos.sort();
        assert_eq!(photos, ["a.jpg", "b.png", "c.mp4"]);
        assert_eq!(skipped, 1);
    }
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};
    use windows::core::PCWSTR;

    #[test]
    fn hidden_files_and_subfolders_follow_the_scan_setting() {
        let dir = tempfile::tempdir().unwrap();
        let visible = dir.path().join("visible.jpg");
        let concealed = dir.path().join("concealed.jpg");
        let subfolder = dir.path().join("concealed-folder");
        fs::write(&visible, b"visible").unwrap();
        fs::write(&concealed, b"concealed").unwrap();
        fs::create_dir(&subfolder).unwrap();
        fs::write(subfolder.join("child.jpg"), b"concealed child").unwrap();
        for path in [&concealed, &subfolder] {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_ATTRIBUTE_HIDDEN) }.unwrap();
        }
        let scanner = Scanner::new();
        let ctx = Context::default();
        let count = |records: Receiver<Change>| {
            let mut photos = 0;
            let mut folders = 0;
            loop {
                match records.recv_timeout(Duration::from_secs(5)).unwrap() {
                    Change::Batch(items) => photos += items.len(),
                    Change::Subfolders(items) => folders += items.len(),
                    Change::Sorted(_) => return (photos, folders),
                    Change::Skipped(_) => {}
                    Change::Failed(error) => panic!("{error}"),
                }
            }
        };
        let open_folder = |hidden| {
            scanner.open(
                dir.path().to_owned(),
                true,
                hidden,
                None,
                ExtraFiles::default(),
                ctx.clone(),
            )
        };
        assert_eq!(count(open_folder(true)), (3, 1));
        assert_eq!(count(open_folder(false)), (1, 0));

        let mut catalog = crate::settings::CatalogRegistry::default();
        catalog.roots.insert(dir.path().to_owned(), true);
        catalog.set_registered_file(&dir.path().with_extension("jpg"), true);
        let open_catalog = |hidden| {
            scanner.open_catalog(catalog.clone(), hidden, ExtraFiles::default(), ctx.clone())
        };
        assert_eq!(count(open_catalog(true)), (3, 0));
        assert_eq!(count(open_catalog(false)), (1, 0));
    }
}
