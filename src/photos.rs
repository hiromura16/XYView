use std::collections::{HashSet, VecDeque};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};

use crate::thumbnail_cache::{Cache, Id as CacheId, Media as CacheMedia};
use eframe::egui::Context;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};

const GRID_EDGE: u32 = 192;
const VIEW_EDGE: u32 = 2560;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Key {
    pub folder: u64,
    pub index: usize,
}

#[derive(Clone)]
pub struct Job {
    pub key: Key,
    pub path: Arc<Path>,
    pub info_only: bool,
    pub bypass_cache: bool,
    pub use_embedded: bool,
}

pub struct Rendered {
    pub key: Key,
    pub pixels: Option<Arc<RgbaImage>>,
    pub file_bytes: Option<u64>,
    pub info_only: bool,
    pub properties: Option<Properties>,
    #[cfg(feature = "qa")]
    pub decode_times: (std::time::Instant, std::time::Instant),
}

pub struct Properties {
    pub bytes: u64,
    pub modified: Option<String>,
    pub created: Option<String>,
    pub dimensions: Option<(u32, u32)>,
    pub depth: Option<PixelDepth>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PixelDepth {
    Pixel(u16),
    RawSample(u16),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SourceFields {
    pub dimensions: bool,
    pub depth: bool,
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<(u64, Job)>,
    active: HashSet<(u64, Key)>,
    wanted: HashSet<Key>,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    revision: AtomicU64,
}

pub struct Pool {
    shared: Arc<Shared>,
    receiver: Receiver<(u64, Rendered)>,
    cancel_active: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct FolderSources {
    pub hidden: bool,
    pub raw: bool,
    pub video: bool,
    pub pdf: bool,
    pub exr: bool,
    pub radiance: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum PoolKind {
    Photos,
    VideoThumbnails,
    RawThumbnails,
    FolderThumbnails(FolderSources),
    LargeThumbnails,
    Viewer,
    RawViewer,
    OriginalPixels(u32),
    Properties,
    SelectedProperties(SourceFields),
}

impl PoolKind {
    fn cache_media(self) -> Option<CacheMedia> {
        match self {
            Self::Photos => Some(CacheMedia::Photo),
            Self::RawThumbnails => Some(CacheMedia::Raw),
            Self::VideoThumbnails => Some(CacheMedia::Video),
            _ => None,
        }
    }
}

impl Pool {
    pub fn new(count: usize, kind: PoolKind, cache: Option<Arc<Cache>>, ctx: &Context) -> Self {
        let media = kind.cache_media();
        let grid = media.is_some()
            || matches!(
                kind,
                PoolKind::FolderThumbnails(_) | PoolKind::LargeThumbnails
            );
        let cancel_active = grid
            || matches!(
                kind,
                PoolKind::Properties
                    | PoolKind::SelectedProperties(_)
                    | PoolKind::OriginalPixels(_)
            );
        let (sender, receiver) = mpsc::sync_channel(count * 3);
        let shared = Arc::new(Shared::default());
        for _ in 0..count {
            let shared = Arc::clone(&shared);
            let sender = sender.clone();
            let ctx = ctx.clone();
            let cache = cache.clone();
            std::thread::spawn(move || {
                let decoder = Decoder::new();
                while let Some((revision, job)) = take_job(&shared) {
                    #[cfg(feature = "qa")]
                    let decode_start = std::time::Instant::now();
                    let canceled = AtomicBool::new(false);
                    let wanted = || {
                        if !cancel_active {
                            return true;
                        }
                        if canceled.load(Ordering::Relaxed) {
                            return false;
                        }
                        let needed = job_wanted(&shared, revision, job.key);
                        if !needed {
                            canceled.store(true, Ordering::Relaxed);
                        }
                        needed
                    };
                    let retire = || {
                        shared
                            .queue
                            .lock()
                            .unwrap()
                            .active
                            .remove(&(revision, job.key));
                        ctx.request_repaint();
                    };
                    if !wanted() {
                        retire();
                        continue;
                    }
                    let use_embedded = job.use_embedded || kind == PoolKind::VideoThumbnails;
                    let access = cache.as_ref().zip(media).and_then(|(cache, media)| {
                        let access = cache.access();
                        if !access.enabled() {
                            return None;
                        }
                        let stamp = cache_key(&job.path, use_embedded)?;
                        Some((cache, access, CacheId { media, stamp }))
                    });
                    let memory_hit = access
                        .as_ref()
                        .filter(|(_, access, _)| access.memory && !job.bypass_cache)
                        .and_then(|(cache, _, id)| cache.memory_hit(*id));
                    let from_memory = memory_hit.is_some();
                    let mut from_disk = false;
                    let hit = memory_hit.or_else(|| {
                        let (_, access, id) = access.as_ref().filter(|_| !job.bypass_cache)?;
                        let (pixels, current_store) = access.read(*id)?;
                        from_disk = current_store;
                        Some(pixels)
                    });
                    let from_cache = hit.is_some();
                    if !wanted() {
                        retire();
                        continue;
                    }
                    #[cfg(feature = "qa")]
                    if let Some(cache) = cache.as_ref().filter(|_| media.is_some()) {
                        cache.observe(from_memory, from_cache);
                    }
                    let pixels = if job.info_only {
                        None
                    } else {
                        hit.or_else(|| {
                            (match kind {
                                PoolKind::VideoThumbnails => {
                                    decoder.video_thumbnail(&job.path, GRID_EDGE, &wanted)
                                }
                                PoolKind::RawThumbnails => decoder.raw_thumbnail(
                                    &job.path,
                                    GRID_EDGE,
                                    use_embedded,
                                    &wanted,
                                ),
                                PoolKind::FolderThumbnails(sources) => {
                                    decoder.folder_thumbnail(&job, sources, &wanted)
                                }
                                PoolKind::LargeThumbnails => {
                                    const EDGE: u32 = 704;
                                    if crate::catalog::is_video(&job.path) {
                                        decoder.video_thumbnail(&job.path, EDGE, &wanted)
                                    } else if crate::catalog::is_raw(&job.path) {
                                        decoder.raw_thumbnail(
                                            &job.path,
                                            EDGE,
                                            use_embedded,
                                            &wanted,
                                        )
                                    } else {
                                        decoder.read_when_wanted(&job.path, EDGE, false, &wanted)
                                    }
                                }
                                PoolKind::Photos => decoder.read_when_wanted(
                                    &job.path,
                                    GRID_EDGE,
                                    use_embedded,
                                    &wanted,
                                ),
                                PoolKind::Viewer => decoder.read(&job.path, VIEW_EDGE),
                                PoolKind::RawViewer => decoder.raw(&job.path, VIEW_EDGE, false),
                                PoolKind::OriginalPixels(limit) => {
                                    decoder.original_when_wanted(&job.path, limit, &wanted)
                                }
                                PoolKind::Properties | PoolKind::SelectedProperties(_) => None,
                            })
                            .map(Arc::new)
                        })
                    };
                    if !wanted() {
                        retire();
                        continue;
                    }
                    let meta = (!grid).then(|| job.path.metadata().ok()).flatten();
                    let file_bytes = meta.as_ref().map(fs::Metadata::len);
                    let properties =
                        if matches!(kind, PoolKind::Properties | PoolKind::SelectedProperties(_)) {
                            meta.as_ref().map(|meta| {
                                let (dimensions, depth) = if !wanted() {
                                    (None, None)
                                } else if let PoolKind::SelectedProperties(fields) = kind {
                                    decoder.source_properties(&job.path, fields, &wanted)
                                } else {
                                    (decoder.dimensions(&job.path), None)
                                };
                                Properties {
                                    bytes: meta.len(),
                                    modified: modified_label(meta),
                                    created: created_label(meta),
                                    dimensions,
                                    depth,
                                }
                            })
                        } else {
                            None
                        };
                    if !wanted() {
                        retire();
                        continue;
                    }
                    if let (Some((cache, access, id)), Some(image)) = (&access, &pixels)
                        && access.memory
                        && !from_memory
                    {
                        cache.remember(*id, Arc::clone(&job.path), Arc::clone(image), || {
                            shared.revision.load(Ordering::Acquire) == revision
                        });
                    }
                    if sender
                        .send((
                            revision,
                            Rendered {
                                key: job.key,
                                pixels: pixels.clone(),
                                file_bytes,
                                info_only: job.info_only,
                                properties,
                                #[cfg(feature = "qa")]
                                decode_times: (decode_start, std::time::Instant::now()),
                            },
                        ))
                        .is_err()
                    {
                        break;
                    }
                    ctx.request_repaint();
                    if let (Some((cache, access, id)), Some(pixels)) = (access, pixels)
                        && access.has_disk()
                    {
                        if from_disk {
                            access.touch(id);
                        } else {
                            let shared = Arc::downgrade(&shared);
                            let cache = Arc::downgrade(cache);
                            let disk = access.disk_guard();
                            let path = job.path;
                            access.store(id, pixels, !from_cache, move || {
                                shared.upgrade().is_some_and(|shared| {
                                    shared.revision.load(Ordering::Acquire) == revision
                                }) && cache
                                    .upgrade()
                                    .is_some_and(|cache| cache.matches_disk(&disk))
                                    && cache_key(&path, use_embedded) == Some(id.stamp)
                            });
                        }
                    }
                }
            });
        }
        Self {
            shared,
            receiver,
            cancel_active,
        }
    }

    pub fn prioritize(&self, jobs: impl IntoIterator<Item = Job>) {
        let mut queue = self.shared.queue.lock().unwrap();
        let revision = self.shared.revision.load(Ordering::Relaxed);
        let Queue {
            pending,
            wanted,
            active,
            ..
        } = &mut *queue;
        pending.clear();
        wanted.clear();
        pending.extend(
            jobs.into_iter()
                .filter(|job| wanted.insert(job.key) && !active.contains(&(revision, job.key)))
                .map(|job| (revision, job)),
        );
        if !pending.is_empty() {
            self.shared.ready.notify_all();
        }
    }

    pub fn next(&self) -> Option<Rendered> {
        while let Ok((revision, result)) = self.receiver.try_recv() {
            let mut queue = self.shared.queue.lock().unwrap();
            queue.active.remove(&(revision, result.key));
            if self.shared.revision.load(Ordering::Acquire) == revision
                && (!self.cancel_active || queue.wanted.contains(&result.key))
            {
                return Some(result);
            }
        }
        None
    }

    pub fn discard_thumbnail_jobs(&self) {
        let mut queue = self.shared.queue.lock().unwrap();
        self.shared.revision.fetch_add(1, Ordering::Release);
        queue.pending.clear();
        queue.wanted.clear();
    }
}

fn job_wanted(shared: &Shared, revision: u64, key: Key) -> bool {
    shared.queue.lock().is_ok_and(|queue| {
        !queue.closed
            && shared.revision.load(Ordering::Relaxed) == revision
            && queue.wanted.contains(&key)
    })
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.queue.lock().unwrap().closed = true;
        self.shared.ready.notify_all();
    }
}

fn take_job(shared: &Shared) -> Option<(u64, Job)> {
    let mut queue = shared.queue.lock().unwrap();
    loop {
        if queue.closed {
            return None;
        }
        if let Some((revision, job)) = queue.pending.pop_front() {
            queue.active.insert((revision, job.key));
            return Some((revision, job));
        }
        queue = shared.ready.wait(queue).unwrap();
    }
}

fn cache_key(path: &Path, use_embedded: bool) -> Option<u64> {
    let hash = cache_hasher(path)?;
    Some(finish_cache_key(hash, use_embedded))
}

fn cache_hasher(path: &Path) -> Option<DefaultHasher> {
    let attributes = path.metadata().ok()?;
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    attributes.len().hash(&mut hash);
    attributes.modified().ok()?.hash(&mut hash);
    Some(hash)
}

fn finish_cache_key(mut hash: DefaultHasher, use_embedded: bool) -> u64 {
    if !use_embedded {
        // Preserve keys written by earlier builds when embedded previews are enabled.
        false.hash(&mut hash);
    }
    hash.finish()
}

pub(crate) fn thumbnail_ids(path: &Path) -> Option<[CacheId; 2]> {
    let media = if crate::catalog::is_video(path) {
        CacheMedia::Video
    } else if crate::catalog::is_raw(path) {
        CacheMedia::Raw
    } else {
        CacheMedia::Photo
    };
    let hash = cache_hasher(path)?;
    Some([
        CacheId {
            media,
            stamp: hash.finish(),
        },
        CacheId {
            media,
            stamp: finish_cache_key(hash, false),
        },
    ])
}

pub(crate) struct Decoder {
    #[cfg(windows)]
    wic: Option<native::Wic>,
}

#[cfg(windows)]
pub(crate) use native::TiffFrames;

impl Decoder {
    #[cfg(test)]
    fn original(&self, path: &Path, texture_limit: u32) -> Option<RgbaImage> {
        self.original_when_wanted(path, texture_limit, &|| true)
    }

    fn original_when_wanted(
        &self,
        path: &Path,
        texture_limit: u32,
        wanted: &(dyn Fn() -> bool + Sync),
    ) -> Option<RgbaImage> {
        if !wanted() {
            return None;
        }
        let is_raw = crate::catalog::is_raw(path);
        let (width, height) = if is_raw {
            crate::raw::dimensions(path)?
        } else {
            self.dimensions(path)?
        };
        let edge = width.max(height);
        if edge > texture_limit || u64::from(width) * u64::from(height) > 64_000_000 {
            return None;
        }
        if is_raw {
            crate::raw::develop_original_when_wanted(path, edge, wanted)
        } else {
            self.read_when_wanted(path, edge.saturating_add(1), false, wanted)
        }
    }

    pub(crate) fn dimensions(&self, path: &Path) -> Option<(u32, u32)> {
        if let Some(format) = crate::hdr::Format::for_path(path) {
            return format.properties(path, &|| true).map(|(extent, _)| extent);
        }
        #[cfg(windows)]
        if let Some(size) = self.wic.as_ref().and_then(|wic| wic.dimensions(path)) {
            return Some(size);
        }
        if crate::catalog::is_raw(path) {
            return crate::raw::dimensions(path);
        }
        ImageReader::open(path)
            .ok()?
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()
    }

    pub(crate) fn source_properties(
        &self,
        path: &Path,
        fields: SourceFields,
        wanted: &dyn Fn() -> bool,
    ) -> (Option<(u32, u32)>, Option<PixelDepth>) {
        if fields == SourceFields::default() || crate::catalog::is_pdf(path) {
            return (None, None);
        }
        if let Some(format) = crate::hdr::Format::for_path(path) {
            return format
                .properties(path, wanted)
                .map_or((None, None), |(extent, bits)| {
                    (
                        fields.dimensions.then_some(extent),
                        fields.depth.then_some(PixelDepth::Pixel(bits)),
                    )
                });
        }
        if crate::catalog::is_raw(path) {
            let dimensions = fields
                .dimensions
                .then(|| crate::raw::dimensions(path).or_else(|| self.dimensions(path)))
                .flatten();
            let tags = [
                "-BitsPerSample",
                "-CFARepeatPatternDim",
                "-ImageWidth",
                "-ImageHeight",
            ];
            let metadata = (fields.depth && wanted())
                .then(|| crate::metadata::read_selected_tags(path, &tags, wanted).ok())
                .flatten();
            let depth = metadata
                .as_ref()
                .and_then(|metadata| raw_sample_depth(&metadata.tags));
            return (dimensions, depth);
        }
        if crate::catalog::is_video(path) {
            let dimensions = fields
                .dimensions
                .then(|| {
                    crate::metadata::read_selected_tags(
                        path,
                        &["-ImageWidth", "-ImageHeight"],
                        wanted,
                    )
                    .ok()
                    .and_then(|metadata| tagged_dimensions(&metadata.tags))
                })
                .flatten();
            return (dimensions, None);
        }
        if !fields.depth {
            return (self.dimensions(path), None);
        }
        #[cfg(windows)]
        if let Some((dimensions, Some(depth))) = self
            .wic
            .as_ref()
            .and_then(|wic| wic.source_properties(path))
        {
            return (
                fields.dimensions.then_some(dimensions),
                Some(PixelDepth::Pixel(depth)),
            );
        }
        let header = || {
            let decoder = ImageReader::open(path)
                .ok()?
                .with_guessed_format()
                .ok()?
                .into_decoder()
                .ok()?;
            Some((
                decoder.dimensions(),
                PixelDepth::Pixel(decoder.original_color_type().bits_per_pixel()),
            ))
        };
        if let Some((dimensions, depth)) = header() {
            return (fields.dimensions.then_some(dimensions), Some(depth));
        }
        (
            fields.dimensions.then(|| self.dimensions(path)).flatten(),
            None,
        )
    }

    pub(crate) fn new() -> Self {
        Self {
            #[cfg(windows)]
            wic: native::Wic::new(),
        }
    }

    pub(crate) fn read(&self, path: &Path, edge: u32) -> Option<RgbaImage> {
        self.read_thumbnail(path, edge, edge == GRID_EDGE)
    }

    fn read_thumbnail(&self, path: &Path, edge: u32, _use_embedded: bool) -> Option<RgbaImage> {
        self.read_when_wanted(path, edge, _use_embedded, &|| true)
    }

    pub(crate) fn read_when_wanted(
        &self,
        path: &Path,
        edge: u32,
        _use_embedded: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Option<RgbaImage> {
        if !wanted() {
            return None;
        }
        if let Some(format) = crate::hdr::Format::for_path(path) {
            return format.read(path, edge, wanted);
        }
        #[cfg(windows)]
        if crate::catalog::is_pdf(path) {
            let document = crate::documents::Pages::open(path).ok()?;
            return wanted().then(|| document.read(0, edge)).flatten();
        }
        #[cfg(windows)]
        if let Some(pixels) = self
            .wic
            .as_ref()
            .and_then(|wic| wic.read_when_wanted(path, edge, _use_embedded, wanted))
        {
            return Some(pixels);
        }
        if !wanted() {
            return None;
        }
        let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(32_768);
        limits.max_image_height = Some(32_768);
        limits.max_alloc = Some(160 * 1024 * 1024);
        reader.limits(limits);
        let mut decoder = reader.into_decoder().ok()?;
        let orientation = decoder.orientation().ok();
        if !wanted() {
            return None;
        }
        let mut picture = DynamicImage::from_decoder(decoder).ok()?;
        if !wanted() {
            return None;
        }
        if picture.width().max(picture.height()) > edge {
            picture = picture.thumbnail(edge, edge);
        }
        if let Some(orientation) = orientation {
            picture.apply_orientation(orientation);
        }
        Some(picture.into_rgba8())
    }

    pub(crate) fn video_thumbnail(
        &self,
        path: &Path,
        edge: u32,
        wanted: &dyn Fn() -> bool,
    ) -> Option<RgbaImage> {
        if !wanted() {
            return None;
        }
        #[cfg(windows)]
        if let Some(bitmap) = self
            .wic
            .as_ref()
            .and_then(|wic| wic.video_thumbnail(path, edge))
        {
            return Some(bitmap);
        }
        crate::video::thumbnail(path, edge as usize, wanted)
    }

    pub(crate) fn raw(&self, path: &Path, edge: u32, thumbnail: bool) -> Option<RgbaImage> {
        crate::raw::read(path, edge, thumbnail).or_else(|| {
            #[cfg(windows)]
            if let Some(wic) = &self.wic {
                return wic.read(path, edge, thumbnail && edge == GRID_EDGE);
            }
            None
        })
    }

    fn raw_thumbnail(
        &self,
        path: &Path,
        edge: u32,
        use_embedded: bool,
        wanted: &(dyn Fn() -> bool + Sync),
    ) -> Option<RgbaImage> {
        crate::raw::thumbnail(path, edge, use_embedded, wanted).or_else(|| {
            self.read_when_wanted(path, edge, use_embedded && edge == GRID_EDGE, wanted)
        })
    }

    fn folder_thumbnail(
        &self,
        job: &Job,
        sources: FolderSources,
        wanted: &(dyn Fn() -> bool + Sync),
    ) -> Option<RgbaImage> {
        // Read only direct file entries without walking into nested folders.
        for (index, entry) in fs::read_dir(&job.path).ok()?.enumerate() {
            if index % 16 == 0 && !wanted() {
                return None;
            }
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            let path = entry.path();
            if !crate::catalog::supported(&path)
                || (!sources.hidden && crate::catalog::entry_is_hidden(&entry))
            {
                continue;
            }
            if !(sources.exr && sources.radiance)
                && match crate::hdr::Format::for_path(&path) {
                    Some(crate::hdr::Format::OpenExr) => !sources.exr,
                    Some(crate::hdr::Format::Radiance) => !sources.radiance,
                    None => false,
                }
            {
                continue;
            }
            let pixels = if crate::catalog::is_raw(&path) {
                sources
                    .raw
                    .then(|| self.raw_thumbnail(&path, GRID_EDGE, job.use_embedded, wanted))
                    .flatten()
            } else if crate::catalog::is_video(&path) {
                sources
                    .video
                    .then(|| self.video_thumbnail(&path, GRID_EDGE, wanted))
                    .flatten()
            } else if crate::catalog::is_pdf(&path) && !sources.pdf {
                None
            } else {
                self.read_when_wanted(&path, GRID_EDGE, job.use_embedded, wanted)
            };
            if pixels.is_some() {
                return pixels;
            }
        }
        None
    }
}

fn tagged_dimensions(tags: &[crate::metadata::Tag]) -> Option<(u32, u32)> {
    tags.iter()
        .filter(|tag| tag.name == "ImageWidth")
        .filter_map(|width| camera_tag_size(tags, width.key.rsplit_once(':')?.0))
        .max_by_key(|&(width, height)| u64::from(width) * u64::from(height))
}

fn camera_tag_size(tags: &[crate::metadata::Tag], group: &str) -> Option<(u32, u32)> {
    let value = |name| {
        let raw = tags.iter().find(|tag| {
            tag.name == name
                && tag
                    .key
                    .rsplit_once(':')
                    .is_some_and(|(key, _)| key == group)
        })?;
        raw.value.parse::<u32>().ok().filter(|&value| value != 0)
    };
    Some((value("ImageWidth")?, value("ImageHeight")?))
}

fn raw_sample_depth(tags: &[crate::metadata::Tag]) -> Option<PixelDepth> {
    tags.iter()
        .filter(|tag| tag.name == "CFARepeatPatternDim")
        .filter_map(|pattern| {
            let group = pattern.key.rsplit_once(':')?.0;
            let (width, height) = camera_tag_size(tags, group)?;
            let depth = tags
                .iter()
                .find(|tag| {
                    tag.name == "BitsPerSample"
                        && tag
                            .key
                            .rsplit_once(':')
                            .is_some_and(|(key, _)| key == group)
                })?
                .value
                .parse::<u16>()
                .ok()
                .filter(|depth| (1..=32).contains(depth))?;
            Some((
                u64::from(width) * u64::from(height),
                PixelDepth::RawSample(depth),
            ))
        })
        .max_by_key(|&(area, _)| area)
        .map(|(_, depth)| depth)
}

#[cfg(windows)]
mod native {
    use super::{DynamicImage, Path, RgbaImage};
    use image::metadata::Orientation;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null;
    use windows::Win32::Foundation::{GENERIC_READ, SIZE};
    use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP, HPALETTE};
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::StructuredStorage::{
        PROPVARIANT, PropVariantClear, PropVariantToUInt32,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IBindCtx,
    };
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
    };
    use windows::core::{Interface, PCWSTR, w};

    struct Apartment;

    struct ShellBitmap(HBITMAP);

    impl Drop for ShellBitmap {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteObject(self.0.into());
            }
        }
    }

    impl Drop for Apartment {
        fn drop(&mut self) {
            // The guard stays on the worker thread that initialized COM.
            unsafe { CoUninitialize() };
        }
    }

    pub struct Wic {
        factory: IWICImagingFactory,
        _apartment: Apartment,
    }

    impl Wic {
        pub fn new() -> Option<Self> {
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
                let apartment = Apartment;
                let factory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
                Some(Self {
                    factory,
                    _apartment: apartment,
                })
            }
        }

        fn source(&self, path: &Path) -> Option<IWICBitmapDecoder> {
            let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            unsafe {
                self.factory
                    .CreateDecoderFromFilename(
                        PCWSTR(name.as_ptr()),
                        None,
                        GENERIC_READ,
                        WICDecodeMetadataCacheOnDemand,
                    )
                    .ok()
            }
        }

        pub fn dimensions(&self, path: &Path) -> Option<(u32, u32)> {
            let frame = unsafe { self.source(path)?.GetFrame(0) }.ok()?;
            let source: IWICBitmapSource = frame.cast().ok()?;
            dimensions(&source)
        }

        pub fn source_properties(&self, path: &Path) -> Option<((u32, u32), Option<u16>)> {
            let frame = unsafe { self.source(path)?.GetFrame(0) }.ok()?;
            let source: IWICBitmapSource = frame.cast().ok()?;
            let size = dimensions(&source)?;
            let depth = || unsafe {
                let format = source.GetPixelFormat().ok()?;
                let info: IWICPixelFormatInfo = self
                    .factory
                    .CreateComponentInfo(&format)
                    .ok()?
                    .cast()
                    .ok()?;
                u16::try_from(info.GetBitsPerPixel().ok()?)
                    .ok()
                    .filter(|&bits| bits != 0)
            };
            Some((size, depth()))
        }

        pub fn read(&self, path: &Path, edge: u32, use_embedded: bool) -> Option<RgbaImage> {
            self.read_when_wanted(path, edge, use_embedded, &|| true)
        }

        pub fn read_when_wanted(
            &self,
            path: &Path,
            edge: u32,
            use_embedded: bool,
            wanted: &dyn Fn() -> bool,
        ) -> Option<RgbaImage> {
            // WIC owns the COM objects; CopyPixels is given a buffer sized to the scaled image.
            unsafe {
                let decoder = self.source(path)?;
                if !wanted() {
                    return None;
                }
                let frame = decoder.GetFrame(0).ok()?;
                let orientation = orientation(&frame);
                let mut source: IWICBitmapSource = frame.cast().ok()?;
                let original = dimensions(&source)?;
                if use_embedded {
                    if let Ok(embedded) = frame.GetThumbnail().or_else(|_| decoder.GetThumbnail()) {
                        if dimensions(&embedded).is_some_and(|(w, h)| {
                            w.max(h) >= edge * 3 / 4 && (w >= h) == (original.0 >= original.1)
                        }) {
                            source = embedded;
                        }
                    }
                }
                wanted()
                    .then(|| self.render(source, orientation, edge))
                    .flatten()
            }
        }

        fn render(
            &self,
            mut source: IWICBitmapSource,
            orientation: Orientation,
            edge: u32,
        ) -> Option<RgbaImage> {
            unsafe {
                let (width, height) = dimensions(&source)?;
                let largest = width.max(height);
                let (width, height) = if largest > edge {
                    let scale = edge as f64 / largest as f64;
                    let width = (width as f64 * scale).round().max(1.0) as u32;
                    let height = (height as f64 * scale).round().max(1.0) as u32;
                    let scaler = self.factory.CreateBitmapScaler().ok()?;
                    scaler
                        .Initialize(&source, width, height, WICBitmapInterpolationModeFant)
                        .ok()?;
                    source = scaler.cast().ok()?;
                    (width, height)
                } else {
                    (width, height)
                };
                let converter = self.factory.CreateFormatConverter().ok()?;
                converter
                    .Initialize(
                        &source,
                        &GUID_WICPixelFormat32bppRGBA,
                        WICBitmapDitherTypeNone,
                        None::<&IWICPalette>,
                        0.0,
                        WICBitmapPaletteTypeCustom,
                    )
                    .ok()?;
                let bytes = width.checked_mul(height)?.checked_mul(4)?;
                if bytes > 256_000_000 {
                    return None;
                }
                let mut bytes = vec![0; bytes as usize];
                converter.CopyPixels(null(), width * 4, &mut bytes).ok()?;
                let mut pixels =
                    DynamicImage::ImageRgba8(RgbaImage::from_raw(width, height, bytes)?);
                pixels.apply_orientation(orientation);
                Some(pixels.into_rgba8())
            }
        }

        pub fn video_thumbnail(&self, path: &Path, edge: u32) -> Option<RgbaImage> {
            let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            // Shell owns the extraction and gives us an HBITMAP that we release after copying.
            unsafe {
                let item: IShellItemImageFactory =
                    SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None::<&IBindCtx>).ok()?;
                let bitmap = ShellBitmap(
                    item.GetImage(
                        SIZE {
                            cx: edge as i32,
                            cy: edge as i32,
                        },
                        SIIGBF_THUMBNAILONLY,
                    )
                    .ok()?,
                );
                let source = self
                    .factory
                    .CreateBitmapFromHBITMAP(bitmap.0, HPALETTE::default(), WICBitmapIgnoreAlpha)
                    .ok()?;
                let source: IWICBitmapSource = source.cast().ok()?;
                let (width, height) = dimensions(&source)?;
                if width.max(height) > edge {
                    return None;
                }
                let converter = self.factory.CreateFormatConverter().ok()?;
                converter
                    .Initialize(
                        &source,
                        &GUID_WICPixelFormat32bppRGBA,
                        WICBitmapDitherTypeNone,
                        None::<&IWICPalette>,
                        0.0,
                        WICBitmapPaletteTypeCustom,
                    )
                    .ok()?;
                let mut bytes = vec![0; (width * height * 4) as usize];
                converter.CopyPixels(null(), width * 4, &mut bytes).ok()?;
                RgbaImage::from_raw(width, height, bytes)
            }
        }
    }

    pub(crate) struct TiffFrames {
        decoder: IWICBitmapDecoder,
        wic: Wic,
    }

    impl TiffFrames {
        pub(crate) fn open(path: &Path) -> Option<Self> {
            let wic = Wic::new()?;
            let decoder = wic.source(path)?;
            Some(Self { decoder, wic })
        }

        pub(crate) fn count(&self) -> Option<u32> {
            unsafe { self.decoder.GetFrameCount() }.ok()
        }

        pub(crate) fn read(&self, index: u32, edge: u32) -> Option<RgbaImage> {
            let frame = unsafe { self.decoder.GetFrame(index) }.ok()?;
            let source = frame.cast().ok()?;
            self.wic.render(source, orientation(&frame), edge)
        }

        pub(crate) fn original(&self, index: u32, limit: u32) -> Option<RgbaImage> {
            let frame = unsafe { self.decoder.GetFrame(index) }.ok()?;
            let source = frame.cast().ok()?;
            let (width, height) = dimensions(&source)?;
            let edge = width.max(height);
            if edge > limit || u64::from(width) * u64::from(height) > 64_000_000 {
                return None;
            }
            self.wic.render(source, orientation(&frame), edge)
        }
    }

    fn dimensions(source: &IWICBitmapSource) -> Option<(u32, u32)> {
        let (mut width, mut height) = (0, 0);
        unsafe { source.GetSize(&mut width, &mut height) }.ok()?;
        (width > 0 && height > 0).then_some((width, height))
    }

    fn orientation(frame: &IWICBitmapFrameDecode) -> Orientation {
        unsafe {
            let Ok(reader) = frame.GetMetadataQueryReader() else {
                return Orientation::NoTransforms;
            };
            for key in [w!("/app1/ifd/{ushort=274}"), w!("/ifd/{ushort=274}")] {
                let mut value = PROPVARIANT::default();
                let found = reader.GetMetadataByName(key, &mut value).is_ok();
                let tag = if found {
                    PropVariantToUInt32(&value).ok()
                } else {
                    None
                };
                let _ = PropVariantClear(&mut value);
                if let Some(tag) = tag
                    .and_then(|tag| u8::try_from(tag).ok())
                    .and_then(Orientation::from_exif)
                {
                    return tag;
                }
            }
        }
        Orientation::NoTransforms
    }
}

#[cfg(windows)]
pub(crate) fn modified_label(meta: &fs::Metadata) -> Option<String> {
    use std::os::windows::fs::MetadataExt;
    windows_time_label(meta.last_write_time())
}

#[cfg(windows)]
fn created_label(meta: &fs::Metadata) -> Option<String> {
    use std::os::windows::fs::MetadataExt;
    windows_time_label(meta.creation_time())
}

#[cfg(windows)]
fn windows_time_label(ticks: u64) -> Option<String> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    use windows::Win32::System::Time::FileTimeToSystemTime;
    if ticks == 0 {
        return None;
    }
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME::default();
    let mut date = SYSTEMTIME::default();
    unsafe {
        FileTimeToLocalFileTime(&file, &mut local).ok()?;
        FileTimeToSystemTime(&local, &mut date).ok()?;
    }
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        date.wYear, date.wMonth, date.wDay, date.wHour, date.wMinute
    ))
}

#[cfg(not(windows))]
pub(crate) fn modified_label(_meta: &fs::Metadata) -> Option<String> {
    None
}

#[cfg(not(windows))]
fn created_label(_meta: &fs::Metadata) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_file_properties_read_original_dimensions_and_color_depth() {
        let dir = tempfile::tempdir().unwrap();
        let decoder = Decoder::new();
        let fields = SourceFields {
            dimensions: true,
            depth: true,
        };
        let jpeg = dir.path().join("写真.jpg");
        image::RgbImage::from_pixel(450, 330, image::Rgb([9, 30, 50]))
            .save(&jpeg)
            .unwrap();
        assert_eq!(
            decoder.source_properties(&jpeg, fields, &|| true),
            (Some((450, 330)), Some(PixelDepth::Pixel(24))),
        );
        let png = dir.path().join("16ビット.png");
        let pixels = image::ImageBuffer::from_pixel(128, 96, image::Luma([32_768u16]));
        DynamicImage::ImageLuma16(pixels).save(&png).unwrap();
        assert_eq!(
            decoder.source_properties(&png, fields, &|| true),
            (Some((128, 96)), Some(PixelDepth::Pixel(16))),
        );
        assert_eq!(
            decoder.source_properties(&png, SourceFields::default(), &|| true),
            (None, None),
        );
    }

    #[test]
    fn raw_color_depth_comes_from_the_largest_sensor_image() {
        let mut tags = Vec::new();
        for (group, fields) in [
            (
                "IFD0",
                [
                    ("ImageWidth", "160"),
                    ("ImageHeight", "120"),
                    ("BitsPerSample", "8"),
                ],
            ),
            (
                "SubIFD1",
                [
                    ("ImageWidth", "1520"),
                    ("ImageHeight", "1010"),
                    ("BitsPerSample", "12"),
                ],
            ),
            (
                "SubIFD2",
                [
                    ("ImageWidth", "6048"),
                    ("ImageHeight", "4024"),
                    ("BitsPerSample", "14"),
                ],
            ),
        ] {
            for (name, value) in fields {
                tags.push(crate::metadata::Tag {
                    key: format!("EXIF:{group}:{name}"),
                    name: name.into(),
                    family: "EXIF".into(),
                    value: value.into(),
                    source: None,
                });
            }
        }
        assert_eq!(raw_sample_depth(&tags), None);
        for group in ["SubIFD1", "SubIFD2"] {
            tags.push(crate::metadata::Tag {
                key: format!("EXIF:{group}:CFARepeatPatternDim"),
                name: "CFARepeatPatternDim".into(),
                family: "EXIF".into(),
                value: "2 2".into(),
                source: None,
            });
        }
        assert_eq!(raw_sample_depth(&tags), Some(PixelDepth::RawSample(14)));
    }
    use crate::thumbnail_cache::Options;

    #[test]
    fn recent_thumbnails_survive_location_changes_and_check_file_updates() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("フォルダ移動.png");
        let ctx = Context::default();
        let cache = Arc::new(Cache::new(
            Options {
                memory_bytes: 1024 * 1024,
                disk_base: None,
                disk_enabled: false,
                disk_bytes: 0,
                legacy_base: None,
            },
            &ctx,
        ));
        let pool = Pool::new(1, PoolKind::Photos, Some(Arc::clone(&cache)), &ctx);
        RgbaImage::from_pixel(42, 24, image::Rgba([24, 52, 165, 255]))
            .save(&path)
            .unwrap();
        let mut job = Job {
            key: Key {
                folder: 1,
                index: 4,
            },
            path: Arc::from(path.clone()),
            info_only: false,
            bypass_cache: false,
            use_embedded: true,
        };
        pool.prioritize([job.clone()]);
        let first = next_thumbnail(&pool).pixels.unwrap();
        pool.prioritize([]);
        job.key = Key {
            folder: 5,
            index: 1,
        };
        pool.prioritize([job.clone()]);
        let reused = next_thumbnail(&pool).pixels.unwrap();
        assert!(Arc::ptr_eq(&first, &reused));
        RgbaImage::from_pixel(123, 41, image::Rgba([208, 32, 58, 255]))
            .save(&path)
            .unwrap();
        pool.prioritize([job.clone()]);
        let changed = next_thumbnail(&pool).pixels.unwrap();
        assert_eq!(changed.dimensions(), (123, 41));
        assert!(!Arc::ptr_eq(&reused, &changed));
        cache.forget(&[Arc::clone(&job.path)].into());
        pool.prioritize([job]);
        assert!(!Arc::ptr_eq(
            &changed,
            &next_thumbnail(&pool).pixels.unwrap()
        ));
    }

    #[test]
    fn completed_offscreen_thumbnails_do_not_reach_the_renderer_after_reprioritizing() {
        let folder = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cache = Arc::new(Cache::new(
            Options {
                memory_bytes: 1024 * 1024,
                disk_base: None,
                disk_enabled: false,
                disk_bytes: 0,
                legacy_base: None,
            },
            &ctx,
        ));
        let pool = Pool::new(1, PoolKind::Photos, Some(Arc::clone(&cache)), &ctx);
        let job = |index| {
            let path = folder.path().join(format!("写真-{index}.png"));
            RgbaImage::new(12, 8).save(&path).unwrap();
            Job {
                key: Key { folder: 1, index },
                path: Arc::from(path),
                info_only: false,
                bypass_cache: false,
                use_embedded: true,
            }
        };
        let earlier = job(3);
        let visible = job(103);
        let id = thumbnail_ids(&earlier.path).unwrap()[0];
        pool.prioritize([earlier]);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while cache.memory_hit(id).is_none() {
            assert!(std::time::Instant::now() < end);
            std::thread::yield_now();
        }
        pool.prioritize([visible.clone()]);
        let result = next_thumbnail(&pool);
        assert_eq!(result.key, visible.key);
        assert!(result.pixels.is_some());
        assert!(pool.next().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_photo_thumbnails_can_use_or_skip_the_embedded_jpeg() {
        let Some(exiftool) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("original.jpg");
        let preview = temp.path().join("embedded.jpg");
        image::RgbImage::from_pixel(640, 480, image::Rgb([220, 20, 25]))
            .save(&source)
            .unwrap();
        image::RgbImage::from_pixel(192, 144, image::Rgb([12, 38, 222]))
            .save(&preview)
            .unwrap();
        let output = std::process::Command::new(exiftool)
            .arg("-overwrite_original")
            .arg(format!("-ThumbnailImage<={}", preview.display()))
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let decoder = Decoder::new();
        let embedded = decoder.read_thumbnail(&source, GRID_EDGE, true).unwrap();
        let original = decoder.read_thumbnail(&source, GRID_EDGE, false).unwrap();
        assert!(embedded.get_pixel(0, 0)[2] > 200);
        assert!(original.get_pixel(0, 0)[0] > 200);
    }

    fn next_thumbnail(pool: &Pool) -> Rendered {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(result) = pool.next() {
                return result;
            }
            assert!(
                std::time::Instant::now() < until,
                "thumbnail worker did not respond"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn rebuilding_a_thumbnail_discards_stale_results_and_keeps_other_cached_paths() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cache = Arc::new(Cache::new(
            Options {
                memory_bytes: 0,
                disk_base: Some(temp.path().to_owned()),
                disk_enabled: true,
                disk_bytes: 1024 * 1024,
                legacy_base: Some(temp.path().to_owned()),
            },
            &ctx,
        ));
        let pool = Pool::new(1, PoolKind::Photos, Some(Arc::clone(&cache)), &ctx);
        let dir = temp.path().join("thumb-v1");
        fs::create_dir(&dir).unwrap();
        let source = temp.path().join("再生成.png");
        let original = image::Rgba([18, 77, 221, 255]);
        let outdated = image::Rgba([223, 33, 70, 255]);
        RgbaImage::from_pixel(8, 8, original).save(&source).unwrap();
        let key = cache_key(&source, true).unwrap();
        let (neighbor, neighbor_key) = (0..16)
            .find_map(|number| {
                let path = temp.path().join(format!("保持する{number}.png"));
                RgbaImage::from_pixel(8, 8, original).save(&path).unwrap();
                let neighbor_key = cache_key(&path, true).unwrap();
                (neighbor_key % 2048 != key % 2048).then_some((path, neighbor_key))
            })
            .unwrap();
        for stamp in [key, neighbor_key] {
            let mut bytes = stamp.to_le_bytes().to_vec();
            bytes.extend_from_slice(&[8, 0, 8, 0]);
            bytes.extend(RgbaImage::from_pixel(8, 8, outdated).into_raw());
            fs::write(dir.join(format!("{:04x}.rgba", stamp % 2048)), bytes).unwrap();
        }
        let job = Job {
            key: Key {
                index: 0,
                folder: 1,
            },
            path: Arc::from(source.clone()),
            info_only: false,
            bypass_cache: false,
            use_embedded: true,
        };
        pool.prioritize([job.clone()]);
        assert_eq!(
            *next_thumbnail(&pool).pixels.unwrap().get_pixel(0, 0),
            outdated
        );
        pool.prioritize([Job {
            use_embedded: false,
            ..job.clone()
        }]);
        assert_eq!(
            *next_thumbnail(&pool).pixels.unwrap().get_pixel(0, 0),
            original
        );
        pool.prioritize([job.clone()]);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !pool
            .shared
            .queue
            .lock()
            .unwrap()
            .active
            .contains(&(0, job.key))
        {
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        pool.discard_thumbnail_jobs();
        let refreshed =
            cache.invalidate(Arc::new([Arc::clone(&job.path)].into()), thumbnail_ids, ctx);
        assert!(
            refreshed
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .is_empty()
        );
        let access = cache.access();
        for id in thumbnail_ids(&source).unwrap() {
            assert!(access.read(id).is_none());
        }
        pool.prioritize([Job {
            bypass_cache: true,
            ..job
        }]);
        assert_eq!(
            *next_thumbnail(&pool).pixels.unwrap().get_pixel(0, 0),
            original
        );
        assert!(neighbor.exists());
        assert_eq!(
            *access
                .read(CacheId {
                    media: CacheMedia::Photo,
                    stamp: neighbor_key
                })
                .unwrap()
                .0
                .get_pixel(0, 0),
            outdated
        );
        assert_eq!(
            *image::open(source).unwrap().to_rgba8().get_pixel(0, 0),
            original
        );
    }

    #[test]
    fn original_pixels_uses_native_dimensions_and_respects_hardware_texture_size() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("原寸.png");
        RgbaImage::new(3000, 32).save(&path).unwrap();
        let decoder = Decoder::new();
        assert_eq!(
            decoder.original(&path, 8192).unwrap().dimensions(),
            (3000, 32)
        );
        assert_eq!(decoder.read(&path, VIEW_EDGE).unwrap().width(), VIEW_EDGE);
        assert!(decoder.original(&path, 2048).is_none());
    }
}
