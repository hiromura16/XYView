use super::*;
use crate::photos::{Decoder, SourceFields};
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::collections::HashSet;

pub(crate) struct Entry {
    pub index: usize,
    pub path: PathBuf,
}

pub(crate) struct Facts {
    pub entry: Entry,
    pub bytes: Option<u64>,
    pub dimensions: Option<(u32, u32)>,
    pub metadata: Vec<(String, String)>,
    allocation: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Relation {
    Keeper,
    Bytes,
    Pixels,
    Similar(u32),
    Unconfirmed,
}

pub(crate) struct Row {
    pub facts: Facts,
    pub relation: Relation,
}

pub(crate) struct Details {
    pub rows: Vec<Row>,
    pub keeper: usize,
    pub reclaimable: u64,
    pub reclaimable_count: usize,
}

pub(crate) struct Job {
    results: Receiver<Details>,
    cancelled: Arc<AtomicBool>,
}

impl Job {
    pub(crate) fn start(
        entries: Vec<Entry>,
        keeper: Option<usize>,
        limit: u32,
        ctx: &Context,
    ) -> Self {
        let (send, results) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Some(details) = inspect(entries, keeper, limit, &stop) {
                let _ = send.send(details);
            }
            ctx.request_repaint();
        });
        Self { results, cancelled }
    }

    pub(crate) fn result(&self) -> Result<Details, TryRecvError> {
        self.results.try_recv()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

const LABEL_TAGS: &[&str] = &[
    "DateTimeOriginal",
    "Model",
    "LensModel",
    "Title",
    "Copyright",
];
const COMMAND_TAGS: &[&str] = &[
    "-DateTimeOriginal",
    "-Model",
    "-LensModel",
    "-Title",
    "-Copyright",
];

fn read_facts(entry: Entry, decoder: &Decoder, wanted: &(dyn Fn() -> bool + Sync)) -> Facts {
    let bytes = std::fs::metadata(&entry.path)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len());
    let dimensions = if bytes.is_some() && crate::catalog::supported(&entry.path) {
        decoder
            .source_properties(
                &entry.path,
                SourceFields {
                    dimensions: true,
                    depth: false,
                },
                wanted,
            )
            .0
    } else {
        None
    };
    let metadata = if bytes.is_some() && crate::catalog::supported(&entry.path) && wanted() {
        crate::metadata::read_selected_tags(&entry.path, COMMAND_TAGS, wanted)
            .ok()
            .map(|metadata| {
                LABEL_TAGS
                    .iter()
                    .filter_map(|name| {
                        let tag = metadata
                            .tags
                            .iter()
                            .find(|tag| tag.name == *name && !tag.value.trim().is_empty())?;
                        Some((tag.label().to_owned(), tag.value.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let allocation = bytes.and_then(|_| single_link_allocation(&entry.path));
    Facts {
        entry,
        bytes,
        dimensions,
        metadata,
        allocation,
    }
}

fn priority(facts: &Facts) -> (u64, usize, bool) {
    let area = facts
        .dimensions
        .map_or(0, |(width, height)| u64::from(width) * u64::from(height));
    let lossless = crate::catalog::is_raw(&facts.entry.path)
        || facts
            .entry
            .path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ["png", "bmp", "tif", "tiff"]
                    .iter()
                    .any(|supported| ext.eq_ignore_ascii_case(supported))
            });
    (area, facts.metadata.len(), lossless)
}

fn inspect(
    entries: Vec<Entry>,
    keeper: Option<usize>,
    limit: u32,
    stop: &AtomicBool,
) -> Option<Details> {
    let decoder = Decoder::new();
    let wanted = || !stop.load(Ordering::Relaxed);
    let mut candidates = Vec::with_capacity(entries.len());
    for entry in entries {
        if !wanted() {
            return None;
        }
        candidates.push(read_facts(entry, &decoder, &wanted));
    }
    let keeper = keeper
        .and_then(|index| {
            candidates
                .iter()
                .position(|row| row.entry.index == index && row.bytes.is_some())
        })
        .or_else(|| {
            candidates
                .iter()
                .enumerate()
                .filter(|(_, row)| row.bytes.is_some())
                .max_by(|a, b| {
                    priority(a.1)
                        .cmp(&priority(b.1))
                        .then_with(|| b.1.entry.path.cmp(&a.1.entry.path))
                })
                .map(|(i, _)| i)
        })?;
    let reference = &candidates[keeper];
    let reference_path = std::fs::canonicalize(&reference.entry.path).ok();
    let mut original_pixels = None;
    let mut original_fingerprint = None;
    let mut left = vec![0; BLOCK];
    let mut right = vec![0; BLOCK];
    let mut count = 0;
    let mut reclaimable = 0u64;
    let mut counted = HashSet::new();
    let classify = |facts: &Facts,
                    original_pixels: &mut Option<Option<DynamicImage>>,
                    original_fingerprint: &mut Option<Option<u64>>,
                    left: &mut [u8],
                    right: &mut [u8]| {
        let Some(bytes) = facts.bytes else {
            return Relation::Unconfirmed;
        };
        if Some(bytes) == reference.bytes
            && equal(
                &reference.entry.path,
                &facts.entry.path,
                bytes,
                left,
                right,
                stop,
            )
            .unwrap_or(false)
        {
            return Relation::Bytes;
        }
        let comparable = match (reference.dimensions, facts.dimensions) {
            (Some((rw, rh)), Some((w, h))) => (rw, rh) == (w, h) || (rw, rh) == (h, w),
            _ => false,
        };
        if comparable
            && let Some(original) = original_pixels
                .get_or_insert_with(|| source_pixels(&reference.entry.path))
                .as_ref()
            && let Some(image) = source_pixels(&facts.entry.path)
            && same_pixels(original, &image)
        {
            return Relation::Pixels;
        }
        let fingerprint = original_fingerprint.get_or_insert_with(|| {
            crate::similarity::file_fingerprint(&decoder, &reference.entry.path, &wanted)
        });
        if let Some(fingerprint) = fingerprint
            && let Some(candidate) =
                crate::similarity::file_fingerprint(&decoder, &facts.entry.path, &wanted)
        {
            let distance = (*fingerprint ^ candidate).count_ones();
            if distance <= limit {
                return Relation::Similar(distance);
            }
        }
        Relation::Unconfirmed
    };
    let mut relations = Vec::with_capacity(candidates.len());
    for (index, facts) in candidates.iter().enumerate() {
        if !wanted() {
            return None;
        }
        let relation = if index == keeper {
            Relation::Keeper
        } else {
            classify(
                facts,
                &mut original_pixels,
                &mut original_fingerprint,
                &mut left,
                &mut right,
            )
        };
        if relation == Relation::Bytes
            && let (Some(bytes), Some(reference_path), Ok(path)) = (
                facts.allocation,
                reference_path.as_ref(),
                std::fs::canonicalize(&facts.entry.path),
            )
            && path != *reference_path
            && counted.insert(path)
        {
            reclaimable = reclaimable.saturating_add(bytes);
            count += 1;
        }
        relations.push(relation);
    }
    let rows = candidates
        .into_iter()
        .zip(relations)
        .map(|(facts, relation)| Row { facts, relation })
        .collect();
    Some(Details {
        rows,
        keeper,
        reclaimable,
        reclaimable_count: count,
    })
}

fn source_pixels(path: &Path) -> Option<DynamicImage> {
    if !crate::similarity::reference_candidate(path) || crate::catalog::is_raw(path) {
        return None;
    }
    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    if decoder.total_bytes() > 64 * 1024 * 1024 {
        return None;
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    Some(image)
}

fn same_pixels(left: &DynamicImage, right: &DynamicImage) -> bool {
    (left.width(), left.height(), left.color()) == (right.width(), right.height(), right.color())
        && left.as_bytes() == right.as_bytes()
}

fn single_link_allocation(path: &Path) -> Option<u64> {
    if !std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            FILE_STANDARD_INFO, FileStandardInfo, GetFileInformationByHandleEx,
        };
        let file = File::open(path).ok()?;
        let mut info = FILE_STANDARD_INFO::default();
        unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                FileStandardInfo,
                (&mut info as *mut FILE_STANDARD_INFO).cast(),
                std::mem::size_of::<FILE_STANDARD_INFO>() as u32,
            )
        }
        .ok()?;
        (info.NumberOfLinks == 1)
            .then(|| u64::try_from(info.AllocationSize).ok())
            .flatten()
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = path.metadata().ok()?;
        (meta.nlink() == 1).then(|| meta.blocks().saturating_mul(512))
    }
    #[cfg(not(any(windows, unix)))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_verified_bytes_pixels_and_similar_images_and_excludes_hard_links() {
        let sandbox = tempfile::tempdir().unwrap();
        let names = [
            "00-残す.png",
            "01-コピー.png",
            "02-リンク.png",
            "03-別形式.bmp",
            "04-明るさを調整.png",
        ];
        let paths = names.map(|name| sandbox.path().join(name));
        let base = image::RgbImage::from_fn(126, 114, |x, y| {
            let shade = if y > x * x % 114 { 70 } else { 150 };
            let shade = shade + ((x / 13 + y / 11) % 3) as u8 * 7;
            image::Rgb([shade, shade, shade])
        });
        base.save(&paths[0]).unwrap();
        std::fs::copy(&paths[0], &paths[1]).unwrap();
        std::fs::hard_link(&paths[0], &paths[2]).unwrap();
        base.save(&paths[3]).unwrap();
        image::imageops::brighten(&base, 8).save(&paths[4]).unwrap();
        let list = |paths: &[PathBuf]| {
            paths
                .iter()
                .cloned()
                .enumerate()
                .map(|(index, path)| Entry { index, path })
                .collect()
        };
        let details = inspect(list(&paths), Some(0), 12, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            details
                .rows
                .iter()
                .map(|row| row.relation)
                .collect::<Vec<_>>()[..4],
            [
                Relation::Keeper,
                Relation::Bytes,
                Relation::Bytes,
                Relation::Pixels
            ]
        );
        assert!(
            matches!(details.rows[4].relation, Relation::Similar(_)),
            "{:?}",
            details.rows[4].relation
        );
        assert_eq!(details.reclaimable_count, 1);
        assert_eq!(
            details.reclaimable,
            single_link_allocation(&paths[1]).unwrap()
        );
    }
}
