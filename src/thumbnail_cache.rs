use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, SystemTime};

use eframe::egui::Context;
use image::RgbaImage;

const DIRECTORY: &str = "XYView-ThumbnailCache-v2";
const MAGIC: &[u8; 8] = b"XYVTHMB2";
const HEADER_SIZE: u64 = 12;
const MAX_EDGE: u32 = 192;
const TOUCH_INTERVAL: Duration = Duration::from_secs(300);
const WRITE_QUEUE: usize = 128;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum Media {
    Photo,
    Raw,
    Video,
}

impl Media {
    const fn id(self) -> char {
        match self {
            Self::Photo => 'p',
            Self::Raw => 'r',
            Self::Video => 'v',
        }
    }

    fn legacy_directory(self) -> &'static str {
        match self {
            Self::Photo => "thumb-v1",
            Self::Raw => "raw-thumbs-v1",
            Self::Video => "video-thumbs-v1",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct Id {
    pub media: Media,
    pub stamp: u64,
}

impl Id {
    fn shard(self) -> String {
        format!("{:02x}", self.stamp >> 56)
    }

    fn path(self, root: &Path) -> PathBuf {
        root.join(self.shard())
            .join(format!("{}-{:016x}.rgba", self.media.id(), self.stamp))
    }

    fn from_name(name: &str) -> Option<Self> {
        let (prefix, stamp) = name.strip_suffix(".rgba")?.split_once('-')?;
        let media = match prefix {
            "p" => Media::Photo,
            "r" => Media::Raw,
            "v" => Media::Video,
            _ => return None,
        };
        if stamp.len() != 16
            || !stamp
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return None;
        }
        Some(Self {
            media,
            stamp: u64::from_str_radix(stamp, 16).ok()?,
        })
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Options {
    pub memory_bytes: usize,
    pub disk_base: Option<PathBuf>,
    pub disk_enabled: bool,
    pub disk_bytes: u64,
    pub legacy_base: Option<PathBuf>,
}

impl Options {
    pub(crate) fn from_settings(
        settings: &crate::settings::Settings,
        state: Option<&Path>,
    ) -> Self {
        use crate::settings::Feature;
        Self {
            memory_bytes: if settings.enabled(Feature::RecentThumbnailCache) {
                settings.thumbnail_memory_mib as usize * 1024 * 1024
            } else {
                0
            },
            disk_base: crate::launch::resolve_location(
                settings.thumbnail_disk_location.as_deref(),
                state,
            ),
            disk_enabled: settings.enabled(Feature::DiskCache),
            disk_bytes: u64::from(settings.thumbnail_disk_gib) * 1024 * 1024 * 1024,
            legacy_base: state.map(Path::to_owned),
        }
    }
}

struct MemoryEntry {
    path: Arc<Path>,
    pixels: Arc<RgbaImage>,
    order: u64,
}

#[derive(Default)]
struct Memory {
    entries: HashMap<Id, MemoryEntry>,
    order: BTreeMap<u64, Id>,
    next: u64,
    bytes: usize,
    limit: usize,
}

impl Memory {
    fn get(&mut self, id: Id) -> Option<Arc<RgbaImage>> {
        let entry = self.entries.get_mut(&id)?;
        self.order.remove(&entry.order);
        self.next += 1;
        entry.order = self.next;
        self.order.insert(entry.order, id);
        Some(Arc::clone(&entry.pixels))
    }

    fn insert(&mut self, id: Id, path: Arc<Path>, pixels: Arc<RgbaImage>) {
        let bytes = pixels.as_raw().len();
        if self.limit < bytes {
            return;
        }
        self.remove(id);
        self.trim(self.limit - bytes);
        self.next += 1;
        self.order.insert(self.next, id);
        self.entries.insert(
            id,
            MemoryEntry {
                path,
                pixels,
                order: self.next,
            },
        );
        self.bytes += bytes;
    }

    fn trim(&mut self, limit: usize) {
        while self.bytes > limit {
            let Some((_, &id)) = self.order.first_key_value() else {
                break;
            };
            self.remove(id);
        }
    }

    fn remove(&mut self, id: Id) {
        if let Some(entry) = self.entries.remove(&id) {
            self.bytes -= entry.pixels.as_raw().len();
            self.order.remove(&entry.order);
        }
    }
}

pub(crate) struct Cache {
    active: RwLock<Active>,
    memory: Mutex<Memory>,
    #[cfg(feature = "qa")]
    counters: Counters,
}

#[cfg(feature = "qa")]
#[derive(Default)]
struct Counters {
    memory: AtomicU64,
    disk: AtomicU64,
    decoded: AtomicU64,
}

#[cfg(feature = "qa")]
#[derive(Clone, Copy, Default)]
pub(crate) struct Metrics {
    pub memory: u64,
    pub disk: u64,
    pub decoded: u64,
}

struct Active {
    options: Options,
    disk: Option<Arc<Disk>>,
}

#[derive(Clone)]
pub(crate) struct Access {
    pub memory: bool,
    disk: Option<Arc<Disk>>,
}

pub(crate) struct DiskGuard(Option<Weak<Disk>>);

impl Access {
    pub(crate) fn enabled(&self) -> bool {
        self.memory || self.disk.is_some()
    }

    pub(crate) fn has_disk(&self) -> bool {
        self.disk.is_some()
    }

    pub(crate) fn read(&self, id: Id) -> Option<(Arc<RgbaImage>, bool)> {
        let disk = self.disk.as_ref()?;
        if let Some(root) = disk.root.get()
            && let Some(pixels) = read_pixels(&id.path(root), id.stamp)
        {
            return Some((Arc::new(pixels), true));
        }
        let legacy = disk.legacy.as_ref()?;
        read_pixels(&legacy_path(legacy, id), id.stamp).map(|pixels| (Arc::new(pixels), false))
    }

    pub(crate) fn touch(&self, id: Id) {
        if let Some(disk) = &self.disk {
            let _ = disk.work.try_send(Work::Touch(id));
        }
    }

    pub(crate) fn disk_guard(&self) -> DiskGuard {
        DiskGuard(self.disk.as_ref().map(Arc::downgrade))
    }

    pub(crate) fn store(
        &self,
        id: Id,
        pixels: Arc<RgbaImage>,
        replace: bool,
        fresh: impl Fn() -> bool + Send + 'static,
    ) {
        if let Some(disk) = &self.disk {
            let _ = disk.work.try_send(Work::Put {
                id,
                pixels,
                replace,
                fresh: Box::new(fresh),
            });
        }
    }
}

impl Cache {
    pub(crate) fn new(options: Options, ctx: &Context) -> Self {
        let disk = opening_disk(&options, ctx);
        let memory = Memory {
            limit: options.memory_bytes,
            ..Memory::default()
        };
        Self {
            active: RwLock::new(Active { options, disk }),
            memory: Mutex::new(memory),
            #[cfg(feature = "qa")]
            counters: Counters::default(),
        }
    }

    pub(crate) fn configure(&self, options: Options, ctx: &Context) {
        let mut active = self.active.write().unwrap();
        if active.options == options {
            return;
        }
        if active.options.disk_base != options.disk_base
            || active.options.legacy_base != options.legacy_base
        {
            active.disk = opening_disk(&options, ctx);
        } else if let Some(disk) = &active.disk {
            disk.limit.store(options.disk_bytes, Ordering::Relaxed);
            if options.disk_enabled
                && (!active.options.disk_enabled || active.options.disk_bytes != options.disk_bytes)
            {
                let _ = disk.work.try_send(Work::Wake);
            }
        }
        let mut memory = self.memory.lock().unwrap();
        memory.limit = options.memory_bytes;
        memory.trim(options.memory_bytes);
        active.options = options;
    }

    pub(crate) fn access(&self) -> Access {
        let active = self.active.read().unwrap();
        Access {
            memory: active.options.memory_bytes != 0,
            disk: active.disk.clone().filter(|_| active.options.disk_enabled),
        }
    }

    pub(crate) fn matches_disk(&self, guard: &DiskGuard) -> bool {
        let active = self.active.read().unwrap();
        active.options.disk_enabled
            && active
                .disk
                .as_ref()
                .zip(guard.0.as_ref())
                .is_some_and(|(a, b)| std::ptr::eq(Arc::as_ptr(a), b.as_ptr()))
    }

    pub(crate) fn memory_hit(&self, id: Id) -> Option<Arc<RgbaImage>> {
        self.memory.lock().unwrap().get(id)
    }

    pub(crate) fn remember(
        &self,
        id: Id,
        path: Arc<Path>,
        pixels: Arc<RgbaImage>,
        valid: impl FnOnce() -> bool,
    ) {
        let mut memory = self.memory.lock().unwrap();
        if valid() {
            memory.insert(id, path, pixels);
        }
    }

    pub(crate) fn forget(&self, paths: &HashSet<Arc<Path>>) {
        let mut memory = self.memory.lock().unwrap();
        let ids: Vec<_> = memory
            .entries
            .iter()
            .filter_map(|(&id, entry)| paths.contains(&entry.path).then_some(id))
            .collect();
        for id in ids {
            memory.remove(id);
        }
    }

    pub(crate) fn disk_problem(&self) -> Option<String> {
        let active = self.active.read().unwrap();
        active
            .disk
            .as_ref()
            .and_then(|disk| disk.problem.lock().unwrap().clone())
    }

    #[cfg(feature = "qa")]
    pub(crate) fn observe(&self, memory: bool, cached: bool) {
        let counter = if memory {
            &self.counters.memory
        } else if cached {
            &self.counters.disk
        } else {
            &self.counters.decoded
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "qa")]
    pub(crate) fn metrics(&self) -> Metrics {
        Metrics {
            memory: self.counters.memory.load(Ordering::Relaxed),
            disk: self.counters.disk.load(Ordering::Relaxed),
            decoded: self.counters.decoded.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn invalidate(
        &self,
        paths: Arc<HashSet<Arc<Path>>>,
        keys: fn(&Path) -> Option<[Id; 2]>,
        ctx: Context,
    ) -> Receiver<HashSet<Arc<Path>>> {
        let active = self.active.read().unwrap();
        let disk = active.disk.clone();
        let legacy = active.options.legacy_base.clone();
        let (send, receive) = mpsc::sync_channel(1);
        let mutation = Invalidation {
            paths,
            keys,
            legacy,
            send,
            ctx,
        };
        if let Some(disk) = disk {
            if let Err(error) = disk.invalidate.send(mutation) {
                std::thread::spawn(move || error.0.run(None));
            } else {
                let _ = disk.work.try_send(Work::Wake);
            }
        } else {
            std::thread::spawn(move || mutation.run(None));
        }
        receive
    }
}

fn opening_disk(options: &Options, ctx: &Context) -> Option<Arc<Disk>> {
    let base = options.disk_base.as_deref()?;
    let legacy = options.legacy_base.clone().filter(|origin| origin == base);
    Some(Arc::new(Disk::open(
        base,
        legacy,
        options.disk_bytes,
        options.disk_enabled,
        ctx,
    )))
}

pub(crate) fn directory(base: &Path) -> PathBuf {
    base.join(DIRECTORY)
}

fn read_pixels(path: &Path, stamp: u64) -> Option<RgbaImage> {
    let mut reader = File::open(path).ok()?;
    let mut header = [0; HEADER_SIZE as usize];
    reader.read_exact(&mut header).ok()?;
    if header[..8] != stamp.to_le_bytes() {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([header[8], header[9]]));
    let height = u32::from(u16::from_le_bytes([header[10], header[11]]));
    if width == 0 || height == 0 || width > MAX_EDGE || height > MAX_EDGE {
        return None;
    }
    let mut pixels = vec![0; (width * height * 4) as usize];
    reader.read_exact(&mut pixels).ok()?;
    RgbaImage::from_raw(width, height, pixels)
}

fn legacy_path(base: &Path, id: Id) -> PathBuf {
    base.join(id.media.legacy_directory())
        .join(format!("{:04x}.rgba", id.stamp % 2048))
}

fn remove_if_matching(path: &Path, stamp: u64) -> io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if let Err(error) = ensure_directory(parent) {
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(error)
        };
    }
    if !regular_file(path)? {
        return Ok(());
    }
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut header = [0; 8];
    if file.read_exact(&mut header).is_ok() && header == stamp.to_le_bytes() {
        drop(file);
        remove_file(path)?;
    }
    Ok(())
}

struct Invalidation {
    paths: Arc<HashSet<Arc<Path>>>,
    keys: fn(&Path) -> Option<[Id; 2]>,
    legacy: Option<PathBuf>,
    send: SyncSender<HashSet<Arc<Path>>>,
    ctx: Context,
}

impl Invalidation {
    fn run(self, mut owned: Option<(&Path, &mut Index)>) {
        let mut failed = HashSet::new();
        let legacy = self.legacy.filter(|base| {
            [Media::Photo, Media::Raw, Media::Video]
                .iter()
                .any(|media| base.join(media.legacy_directory()).is_dir())
        });
        if legacy.is_some()
            || owned
                .as_ref()
                .is_some_and(|(_, index)| !index.entries.is_empty())
        {
            for path in self.paths.iter() {
                let Some(keys) = (self.keys)(path) else {
                    continue;
                };
                for id in keys {
                    let current = if let Some((root, index)) = &mut owned {
                        index.remove_entry(root, id)
                    } else {
                        Ok(())
                    };
                    let legacy = legacy.as_ref().map_or(Ok(()), |base| {
                        remove_if_matching(&legacy_path(base, id), id.stamp)
                    });
                    if current.is_err() || legacy.is_err() {
                        failed.insert(Arc::clone(path));
                    }
                }
            }
        }
        let _ = self.send.send(failed);
        self.ctx.request_repaint();
    }
}

struct Disk {
    root: Arc<OnceLock<PathBuf>>,
    legacy: Option<PathBuf>,
    limit: Arc<AtomicU64>,
    problem: Arc<Mutex<Option<String>>>,
    work: SyncSender<Work>,
    invalidate: Sender<Invalidation>,
}

enum Work {
    Put {
        id: Id,
        pixels: Arc<RgbaImage>,
        replace: bool,
        fresh: Box<dyn Fn() -> bool + Send>,
    },
    Touch(Id),
    Open,
    Wake,
}

impl Disk {
    fn open(
        base: &Path,
        legacy: Option<PathBuf>,
        limit: u64,
        enabled: bool,
        ctx: &Context,
    ) -> Self {
        let root = Arc::new(OnceLock::new());
        let limit = Arc::new(AtomicU64::new(limit));
        let problem = Arc::new(Mutex::new(None));
        let (work, actions) = mpsc::sync_channel(WRITE_QUEUE);
        let (invalidate, invalidations) = mpsc::channel();
        let worker = Worker {
            base: base.to_owned(),
            root: Arc::clone(&root),
            limit: Arc::clone(&limit),
            problem: Arc::clone(&problem),
            ctx: ctx.clone(),
        };
        std::thread::spawn(move || worker.run(actions, invalidations));
        if enabled {
            let _ = work.try_send(Work::Open);
        }
        Self {
            root,
            legacy,
            limit,
            problem,
            work,
            invalidate,
        }
    }
}

struct Worker {
    base: PathBuf,
    root: Arc<OnceLock<PathBuf>>,
    limit: Arc<AtomicU64>,
    problem: Arc<Mutex<Option<String>>>,
    ctx: Context,
}

impl Worker {
    fn run(self, actions: Receiver<Work>, invalidations: Receiver<Invalidation>) {
        let mut storage = None;
        while let Ok(first) = actions.recv() {
            let mut changes: Vec<_> = invalidations.try_iter().collect();
            let batch: Vec<_> = std::iter::once(first)
                .chain(actions.try_iter().take(31))
                .collect();
            let result = (|| -> io::Result<()> {
                if storage.is_none() {
                    storage = Some(Storage::open(&self.base)?);
                }
                let storage = storage.as_mut().unwrap();
                let mut lock = storage.open_lock()?;
                lock.lock()?;
                let (generation, previous_limit) = storage.header(&mut lock, &self.root)?;
                let limit = self.limit.load(Ordering::Relaxed);
                let needs_index = !changes.is_empty()
                    || previous_limit > limit
                    || batch
                        .iter()
                        .any(|work| matches!(work, Work::Put { .. } | Work::Wake));
                if !needs_index {
                    let mut generation_written = false;
                    for action in batch {
                        if let Work::Touch(id) = action
                            && let Some(now) = touch_due(&storage.root, id)
                        {
                            if !generation_written {
                                storage.publish(&mut lock, generation, previous_limit)?;
                                storage.generation = None;
                                generation_written = true;
                            }
                            touch_file(&storage.root, id, now);
                        }
                    }
                    return Ok(());
                }
                storage.prepare_index(generation)?;
                storage.publish(&mut lock, generation, previous_limit)?;
                for mutation in changes.drain(..) {
                    mutation.run(Some((&storage.root, &mut storage.index)));
                }
                storage.index.trim(&storage.root, limit)?;
                for action in batch {
                    match action {
                        Work::Open | Work::Wake => {}
                        Work::Touch(id) => storage.index.touch(&storage.root, id),
                        Work::Put {
                            id,
                            pixels,
                            replace,
                            fresh,
                        } => {
                            if !replace && storage.index.entries.contains_key(&id) {
                                storage.index.touch(&storage.root, id);
                            } else if fresh() {
                                storage.index.write(&storage.root, id, &pixels, limit)?;
                            }
                        }
                    }
                }
                storage.save_limit(&mut lock, limit)?;
                Ok(())
            })();
            for mutation in changes {
                // A failed disk must not block requests to regenerate files from their originals.
                let _ = mutation.send.send((*mutation.paths).clone());
                mutation.ctx.request_repaint();
            }
            let mut problem = self.problem.lock().unwrap();
            let next = result
                .err()
                .map(|error| format!("ディスクキャッシュを使えません ({error})"));
            if *problem != next {
                *problem = next;
                self.ctx.request_repaint();
            }
        }
    }
}

struct Storage {
    root: PathBuf,
    generation: Option<u64>,
    index: Index,
}

impl Storage {
    fn open(base: &Path) -> io::Result<Self> {
        let root = directory(base);
        fs::create_dir_all(&root)?;
        ensure_directory(&root)?;
        let root = fs::canonicalize(&root)?;
        let marker = root.join("cache.lock");
        if !marker.exists() {
            if fs::read_dir(&root)?.next().is_some() && !marker.exists() {
                return Err(io::Error::other("選択した場所に同名のフォルダがあります"));
            }
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&marker)
            {
                Ok(mut file) => {
                    file.lock()?;
                    file.write_all(MAGIC)?;
                    file.write_all(&0_u64.to_le_bytes())?;
                    file.write_all(&0_u64.to_le_bytes())?;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Self {
            root,
            generation: None,
            index: Index::default(),
        })
    }

    fn open_lock(&self) -> io::Result<File> {
        let path = self.root.join("cache.lock");
        if !regular_file(&path)? {
            return Err(io::Error::other("キャッシュの管理ファイルを開けません"));
        }
        OpenOptions::new().read(true).write(true).open(path)
    }

    fn header(
        &self,
        lock: &mut File,
        published_root: &OnceLock<PathBuf>,
    ) -> io::Result<(u64, u64)> {
        let mut header = [0; 24];
        lock.read_exact(&mut header)?;
        if &header[..8] != MAGIC {
            return Err(io::Error::other(
                "XYViewのキャッシュフォルダとして確認できません",
            ));
        }
        let _ = published_root.set(self.root.clone());
        Ok((
            u64::from_le_bytes(header[8..16].try_into().unwrap()),
            u64::from_le_bytes(header[16..].try_into().unwrap()),
        ))
    }

    fn prepare_index(&mut self, generation: u64) -> io::Result<()> {
        if self.generation != Some(generation) {
            self.index = Index::load(&self.root)?;
        }
        Ok(())
    }

    fn publish(&mut self, lock: &mut File, old: u64, limit: u64) -> io::Result<()> {
        // Publish before changing files so a writer that follows an interrupted write rescans.
        let next = old.wrapping_add(1);
        lock.seek(SeekFrom::Start(8))?;
        lock.write_all(&next.to_le_bytes())?;
        lock.write_all(&limit.to_le_bytes())?;
        self.generation = Some(next);
        Ok(())
    }

    fn save_limit(&self, lock: &mut File, limit: u64) -> io::Result<()> {
        lock.seek(SeekFrom::Start(16))?;
        lock.write_all(&limit.to_le_bytes())
    }
}

#[derive(Default)]
struct Index {
    entries: HashMap<Id, (u64, SystemTime)>,
    age: BTreeMap<(SystemTime, Id), ()>,
    bytes: u64,
}

impl Index {
    fn load(root: &Path) -> io::Result<Self> {
        let mut index = Self::default();
        for shard in fs::read_dir(root)?.flatten() {
            let name = shard.file_name();
            let Some(name) = name.to_str() else { continue };
            let Ok(shard_id) = u8::from_str_radix(name, 16) else {
                continue;
            };
            if name.len() != 2 || ensure_directory(&shard.path()).is_err() {
                continue;
            }
            for file in fs::read_dir(shard.path())?.flatten() {
                let name = file.file_name();
                let Some(name) = name.to_str() else { continue };
                if !file.file_type()?.is_file() {
                    continue;
                }
                if name.starts_with(".xyview-thumbnail-") && name.ends_with(".tmp") {
                    remove_file(&file.path())?;
                    continue;
                }
                let Some(id) =
                    Id::from_name(name).filter(|id| id.stamp >> 56 == u64::from(shard_id))
                else {
                    continue;
                };
                let data = file.metadata()?;
                index.add(
                    id,
                    data.len(),
                    data.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                );
            }
        }
        Ok(index)
    }

    fn add(&mut self, id: Id, bytes: u64, age: SystemTime) {
        self.forget(id);
        self.entries.insert(id, (bytes, age));
        self.age.insert((age, id), ());
        self.bytes += bytes;
    }

    fn forget(&mut self, id: Id) {
        if let Some((bytes, age)) = self.entries.remove(&id) {
            self.age.remove(&(age, id));
            self.bytes -= bytes;
        }
    }

    fn remove_entry(&mut self, root: &Path, id: Id) -> io::Result<()> {
        if self.entries.contains_key(&id) {
            let path = id.path(root);
            let shard = path.parent().unwrap();
            match ensure_directory(shard) {
                Ok(()) => remove_file(&path)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            self.forget(id);
        }
        Ok(())
    }

    fn trim(&mut self, root: &Path, limit: u64) -> io::Result<()> {
        while self.bytes > limit {
            let (&(_, id), _) = self.age.first_key_value().expect("bytes are indexed");
            self.remove_entry(root, id)?;
        }
        Ok(())
    }

    fn touch(&mut self, root: &Path, id: Id) {
        let Some(&(bytes, age)) = self.entries.get(&id) else {
            return;
        };
        let now = SystemTime::now();
        if now.duration_since(age).unwrap_or_default() >= TOUCH_INTERVAL {
            if touch_file(root, id, now) {
                self.add(id, bytes, now);
            }
        }
    }

    fn write(&mut self, root: &Path, id: Id, pixels: &RgbaImage, limit: u64) -> io::Result<()> {
        let bytes = HEADER_SIZE + pixels.as_raw().len() as u64;
        if bytes > limit {
            return Ok(());
        }
        self.trim(root, limit - bytes)?;
        let dest = id.path(root);
        let shard = dest.parent().unwrap();
        fs::create_dir_all(shard)?;
        ensure_directory(shard)?;
        let mut temp = tempfile::Builder::new()
            .prefix(".xyview-thumbnail-")
            .suffix(".tmp")
            .tempfile_in(shard)?;
        let mut header = [0; HEADER_SIZE as usize];
        header[..8].copy_from_slice(&id.stamp.to_le_bytes());
        header[8..10].copy_from_slice(&(pixels.width() as u16).to_le_bytes());
        header[10..].copy_from_slice(&(pixels.height() as u16).to_le_bytes());
        temp.write_all(&header)?;
        temp.write_all(pixels.as_raw())?;
        temp.persist(dest)?;
        self.add(id, bytes, SystemTime::now());
        Ok(())
    }
}

fn touch_due(root: &Path, id: Id) -> Option<SystemTime> {
    let path = id.path(root);
    let data = fs::symlink_metadata(path).ok()?;
    let now = SystemTime::now();
    let old = data.modified().ok()?;
    (data.file_type().is_file() && now.duration_since(old).unwrap_or_default() >= TOUCH_INTERVAL)
        .then_some(now)
}

fn touch_file(root: &Path, id: Id, now: SystemTime) -> bool {
    let path = id.path(root);
    ensure_directory(path.parent().unwrap())
        .and_then(|()| {
            if regular_file(&path)? {
                Ok(())
            } else {
                Err(io::Error::other("キャッシュ項目を開けません"))
            }
        })
        .and_then(|()| OpenOptions::new().write(true).open(path))
        .and_then(|file| file.set_times(FileTimes::new().set_modified(now)))
        .is_ok()
}

fn regular_file(path: &Path) -> io::Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Ok(false);
        }
    }
    Ok(metadata.file_type().is_file())
}

fn ensure_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("キャッシュ内の再解析ポイントは使えません"));
        }
    }
    if metadata.file_type().is_dir() {
        Ok(())
    } else {
        Err(io::Error::other("キャッシュ先がフォルダではありません"))
    }
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Arc<RgbaImage> {
        Arc::new(RgbaImage::from_pixel(
            16,
            16,
            image::Rgba([60, 121, 182, 255]),
        ))
    }

    fn until(mut ready: impl FnMut() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(6);
        while !ready() {
            assert!(
                std::time::Instant::now() < end,
                "cache operation did not complete"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn options(base: &Path) -> Options {
        Options {
            memory_bytes: 0,
            disk_base: Some(base.to_owned()),
            disk_enabled: true,
            disk_bytes: 1024 * 1024,
            legacy_base: None,
        }
    }

    #[test]
    fn disk_reuses_full_keys_across_restarts_and_honors_live_location_and_quota_changes() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("第一保存先");
        let second = root.path().join("別の保存先");
        let ctx = Context::default();
        let mut prefs = options(&first);
        let file_a = Id {
            media: Media::Photo,
            stamp: 13,
        };
        let file_b = Id {
            media: Media::Raw,
            stamp: 13 + 2048,
        };
        let file_c = Id {
            media: Media::Video,
            stamp: 13 + 4096,
        };
        let pixels = sample();
        {
            let cache = Cache::new(prefs.clone(), &ctx);
            let access = cache.access();
            access.store(file_a, Arc::clone(&pixels), false, || true);
            until(|| access.read(file_a).is_some());
            access.store(file_b, Arc::clone(&pixels), false, || true);
            until(|| access.read(file_b).is_some());
        }
        let cache = Cache::new(prefs.clone(), &ctx);
        let disk = cache.access();
        until(|| disk.read(file_a).is_some());
        assert_eq!(disk.read(file_b).unwrap().0.as_ref(), pixels.as_ref());
        assert!(file_a.path(&directory(&first)).is_file());
        assert!(file_b.path(&directory(&first)).is_file());

        prefs.disk_bytes = HEADER_SIZE + pixels.as_raw().len() as u64;
        cache.configure(prefs.clone(), &ctx);
        until(|| disk.read(file_a).is_none());
        assert!(disk.read(file_b).is_some());
        disk.store(file_c, Arc::clone(&pixels), false, || true);
        until(|| disk.read(file_c).is_some());
        assert!(disk.read(file_b).is_none());

        prefs.disk_base = Some(second.clone());
        cache.configure(prefs.clone(), &ctx);
        let active = cache.access();
        active.store(file_c, Arc::clone(&pixels), false, || true);
        until(|| active.read(file_c).is_some());
        assert!(file_c.path(&directory(&first)).is_file());
        assert!(file_c.path(&directory(&second)).is_file());
        prefs.disk_enabled = false;
        cache.configure(prefs, &ctx);
        assert!(cache.access().read(file_c).is_none());
    }

    #[test]
    fn shrinking_memory_evicts_least_recently_used_pixels() {
        let ctx = Context::default();
        let pixels = sample();
        let cost = pixels.as_raw().len();
        let mut prefs = Options {
            memory_bytes: cost * 2,
            disk_base: None,
            disk_enabled: false,
            disk_bytes: 0,
            legacy_base: None,
        };
        let cache = Cache::new(prefs.clone(), &ctx);
        let first = Id {
            media: Media::Photo,
            stamp: 11,
        };
        let second = Id {
            media: Media::Video,
            stamp: 12,
        };
        for id in [first, second] {
            cache.remember(
                id,
                Arc::from(Path::new("source.png")),
                Arc::clone(&pixels),
                || true,
            );
        }
        assert!(cache.memory_hit(first).is_some());
        prefs.memory_bytes = cost;
        cache.configure(prefs.clone(), &ctx);
        assert!(cache.memory_hit(first).is_some());
        assert!(cache.memory_hit(second).is_none());
        prefs.memory_bytes = 0;
        cache.configure(prefs, &ctx);
        assert!(cache.memory_hit(first).is_none());
    }

    #[test]
    fn does_not_adopt_existing_unrelated_folders() {
        let target = tempfile::tempdir().unwrap();
        let unmanaged = directory(target.path());
        fs::create_dir(&unmanaged).unwrap();
        let keep = unmanaged.join("保存データ.txt");
        fs::write(&keep, b"unrelated user file").unwrap();
        let cache = Cache::new(options(target.path()), &Context::default());
        until(|| cache.disk_problem().is_some());
        assert!(keep.exists());
        assert!(!unmanaged.join("cache.lock").exists());
    }
}
