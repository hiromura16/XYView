use crate::photos::Decoder;
use eframe::egui::Context;
use image::RgbaImage;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

pub struct Search {
    cancel: Arc<AtomicBool>,
    pub events: Receiver<Update>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub enum Update {
    Progress {
        checked: usize,
        total: usize,
    },
    Finished {
        groups: Vec<Vec<usize>>,
        unread: usize,
    },
    ReferenceFinished {
        hits: Vec<ReferenceHit>,
        checked: usize,
        unread: usize,
    },
    Failed(String),
}

pub struct ReferenceHit {
    pub path: Arc<Path>,
    pub distance: u32,
    tone_distance: u32,
}

pub enum ReferenceSource {
    File(PathBuf),
    #[cfg(windows)]
    Clipboard,
}

pub enum ReferenceScope {
    List(Vec<Arc<Path>>),
    Catalog(crate::settings::CatalogRegistry, bool),
}

pub fn start_reference(
    source: ReferenceSource,
    scope: ReferenceScope,
    threshold: u32,
    center_crops: bool,
    ctx: &Context,
) -> Search {
    let (send, events) = mpsc::sync_channel(4);
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let wanted = || !stop.load(Ordering::Relaxed);
        let decoder = Decoder::new();
        let pixels = match source {
            ReferenceSource::File(path) => reference_image(&decoder, &path, &wanted)
                .ok_or_else(|| "基準画像を読み込めませんでした".to_owned()),
            #[cfg(windows)]
            ReferenceSource::Clipboard => crate::image_clipboard::receive().map(|image| {
                image::DynamicImage::ImageRgba8(image)
                    .thumbnail(512, 512)
                    .into_rgba8()
            }),
        };
        let pixels = match pixels {
            Ok(pixels) => pixels,
            Err(error) => {
                let _ = send.send(Update::Failed(error));
                ctx.request_repaint();
                return;
            }
        };
        let finder = Fingerprint::new();
        let reference = reference_hashes(&finder, &pixels, center_crops);
        drop(pixels);
        let (files, total): (Box<dyn Iterator<Item = std::io::Result<Arc<Path>>>>, usize) =
            match scope {
                ReferenceScope::List(paths) => {
                    let total = paths.len();
                    (Box::new(paths.into_iter().map(Ok)), total)
                }
                ReferenceScope::Catalog(registry, hidden) => (
                    Box::new(
                        crate::catalog::catalog_paths(registry, hidden)
                            .map(|path| path.map(Arc::from)),
                    ),
                    0,
                ),
            };
        let mut unread = 0;
        let mut checked = 0;
        let mut last = Instant::now();
        let mut hits = Vec::new();
        for path in files {
            if !wanted() {
                return;
            }
            let path = match path {
                Ok(path) if reference_candidate(&path) => path,
                Ok(_) => continue,
                Err(_) => {
                    unread += 1;
                    continue;
                }
            };
            checked += 1;
            if let Some(image) = reference_image(&decoder, &path, &wanted) {
                let appearance = Appearance::new(&finder, &image);
                if let Some((distance, tone_distance)) = reference
                    .iter()
                    .map(|candidate| candidate.distance(appearance))
                    .min()
                    && distance <= threshold
                {
                    hits.push(ReferenceHit {
                        path,
                        distance,
                        tone_distance,
                    });
                }
            } else {
                unread += 1;
            }
            if last.elapsed() >= Duration::from_millis(85) {
                if send.send(Update::Progress { checked, total }).is_err() {
                    return;
                }
                ctx.request_repaint();
                last = Instant::now();
            }
        }
        hits.sort_unstable_by(|a, b| {
            (a.distance, a.tone_distance)
                .cmp(&(b.distance, b.tone_distance))
                .then(a.path.cmp(&b.path))
        });
        let _ = send.send(Update::ReferenceFinished {
            hits,
            checked,
            unread,
        });
        ctx.request_repaint();
    });
    Search { cancel, events }
}

pub fn reference_candidate(path: &Path) -> bool {
    crate::catalog::supported(path)
        && !crate::catalog::is_video(path)
        && !crate::catalog::is_pdf(path)
}

fn reference_image(
    decoder: &Decoder,
    path: &Path,
    wanted: &(dyn Fn() -> bool + Sync),
) -> Option<RgbaImage> {
    if !reference_candidate(path) {
        return None;
    }
    if crate::catalog::is_raw(path) {
        crate::raw::thumbnail(path, 192, true, wanted)
    } else {
        decoder.read_when_wanted(path, 192, false, wanted)
    }
}

pub(crate) fn file_fingerprint(
    decoder: &Decoder,
    path: &Path,
    wanted: &(dyn Fn() -> bool + Sync),
) -> Option<u64> {
    reference_image(decoder, path, wanted).map(|image| Fingerprint::new().hash(&image))
}

#[derive(Clone, Copy)]
struct Appearance {
    hash: u64,
    color: [u32; 3],
}

impl Appearance {
    fn new(finder: &Fingerprint, image: &RgbaImage) -> Self {
        let mut color = [0u32; 3];
        for y in 0..8 {
            for x in 0..8 {
                let sample = image.get_pixel(
                    (2 * x + 1) * image.width() / 16,
                    (2 * y + 1) * image.height() / 16,
                );
                let [red, green, blue, alpha] = sample.0.map(u32::from);
                for (total, channel) in color.iter_mut().zip([red, green, blue]) {
                    *total += (channel * alpha + 255 * (255 - alpha)) / 255;
                }
            }
        }
        Self {
            hash: finder.hash(image),
            color,
        }
    }

    fn distance(self, other: Self) -> (u32, u32) {
        let tone = self
            .color
            .into_iter()
            .zip(other.color)
            .map(|(a, b)| a.abs_diff(b))
            .sum();
        ((self.hash ^ other.hash).count_ones(), tone)
    }
}

fn reference_hashes(finder: &Fingerprint, pixels: &RgbaImage, crops: bool) -> Vec<Appearance> {
    let mut hashes = vec![Appearance::new(finder, pixels)];
    if crops {
        for percent in [5, 12] {
            let (width, height) = pixels.dimensions();
            let (left, top) = (width * percent / 100, height * percent / 100);
            let cropped =
                image::imageops::crop_imm(pixels, left, top, width - left * 2, height - top * 2)
                    .to_image();
            hashes.push(Appearance::new(finder, &cropped));
        }
    }
    hashes
}
pub fn start(files: Vec<(usize, Arc<Path>)>, threshold: u32, ctx: &Context) -> Search {
    let (send, events) = mpsc::sync_channel(4);
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let decoder = Decoder::new();
        let algorithm = Fingerprint::new();
        let total = files.len();
        let mut unread = 0;
        let mut images = Vec::new();
        let mut tree = Tree::default();
        let mut groups = Components::new(total);
        let mut last = Instant::now();
        for (position, (index, path)) in files.into_iter().enumerate() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let pixels = if crate::catalog::is_raw(&path) {
                decoder.raw(&path, 128, true)
            } else {
                decoder.read(&path, 128)
            };
            if let Some(pixels) = pixels {
                let hash = algorithm.hash(&pixels);
                let image = images.len();
                images.push(index);
                let exact = tree.visit(hash, threshold, |other| groups.unite(image, other));
                if !exact {
                    tree.insert(hash, image);
                }
            } else {
                unread += 1;
            }
            if last.elapsed() >= Duration::from_millis(85) {
                if send
                    .send(Update::Progress {
                        checked: position + 1,
                        total,
                    })
                    .is_err()
                {
                    return;
                }
                ctx.request_repaint();
                last = Instant::now();
            }
        }
        let groups = groups.finish(images);
        let _ = send.send(Update::Finished { groups, unread });
        ctx.request_repaint();
    });
    Search { cancel, events }
}

const SIZE: usize = 16;
const LOW: usize = 8;

struct Fingerprint {
    basis: [[f32; SIZE]; LOW],
}

impl Fingerprint {
    fn new() -> Self {
        let basis = std::array::from_fn(|frequency| {
            std::array::from_fn(|point| {
                (std::f32::consts::PI * frequency as f32 * (point as f32 + 0.5) / SIZE as f32).cos()
            })
        });
        Self { basis }
    }

    fn hash(&self, pixels: &RgbaImage) -> u64 {
        let small = image::imageops::resize(
            pixels,
            SIZE as u32,
            SIZE as u32,
            image::imageops::FilterType::Triangle,
        );
        let mut rows = [[0.0_f32; LOW]; SIZE];
        for (y, row) in rows.iter_mut().enumerate() {
            for x in 0..SIZE {
                let [r, g, b, a] = small.get_pixel(x as u32, y as u32).0.map(f32::from);
                let luma = 255.0 - (255.0 - (0.299 * r + 0.587 * g + 0.114 * b)) * (a / 255.0);
                for (f, coefficient) in row.iter_mut().enumerate() {
                    *coefficient += luma * self.basis[f][x];
                }
            }
        }
        let coefficients: [i32; LOW * LOW - 1] = std::array::from_fn(|index| {
            let frequency = index + 1;
            rows.iter()
                .enumerate()
                .map(|(y, row)| row[frequency % LOW] * self.basis[frequency / LOW][y])
                .sum::<f32>()
                .round() as i32
        });
        let mut sorted = coefficients;
        let (_, median, _) = sorted.select_nth_unstable(coefficients.len() / 2);
        coefficients
            .iter()
            .enumerate()
            .fold(0, |hash, (bit, value)| {
                hash | (u64::from(*value > *median) << bit)
            })
    }
}

#[derive(Default)]
struct Tree {
    nodes: Vec<Node>,
}

struct Node {
    hash: u64,
    index: usize,
    children: BTreeMap<u32, usize>,
}

impl Tree {
    fn visit(&self, hash: u64, threshold: u32, mut found: impl FnMut(usize)) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let mut queue = vec![0];
        while let Some(index) = queue.pop() {
            let node = &self.nodes[index];
            let distance = (node.hash ^ hash).count_ones();
            if distance <= threshold {
                found(node.index);
                if distance == 0 {
                    // This fingerprint was already compared against all others when inserted.
                    return true;
                }
            }
            queue.extend(
                node.children
                    .range(distance.saturating_sub(threshold)..=distance + threshold)
                    .map(|(_, child)| *child),
            );
        }
        false
    }

    fn insert(&mut self, hash: u64, index: usize) {
        let next = self.nodes.len();
        if next > 0 {
            let mut cursor = 0;
            loop {
                let node = &mut self.nodes[cursor];
                let distance = (node.hash ^ hash).count_ones();
                if let Some(&child) = node.children.get(&distance) {
                    cursor = child;
                } else {
                    node.children.insert(distance, next);
                    break;
                }
            }
        }
        self.nodes.push(Node {
            hash,
            index,
            children: BTreeMap::new(),
        });
    }
}

struct Components {
    parent: Vec<usize>,
    size: Vec<usize>,
}

impl Components {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
            size: vec![1; count],
        }
    }

    fn root(&mut self, mut node: usize) -> usize {
        while self.parent[node] != node {
            self.parent[node] = self.parent[self.parent[node]];
            node = self.parent[node];
        }
        node
    }

    fn unite(&mut self, a: usize, b: usize) {
        let mut a = self.root(a);
        let mut b = self.root(b);
        if a == b {
            return;
        }
        if self.size[a] < self.size[b] {
            std::mem::swap(&mut a, &mut b);
        }
        self.parent[b] = a;
        self.size[a] += self.size[b];
    }

    fn finish(mut self, indices: Vec<usize>) -> Vec<Vec<usize>> {
        let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
        for (position, index) in indices.into_iter().enumerate() {
            let root = self.root(position);
            if self.size[root] > 1 {
                groups.entry(root).or_default().push(index);
            }
        }
        let mut groups: Vec<_> = groups.into_values().collect();
        groups.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
        groups
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn an_external_reference_ranks_catalog_images_and_respects_exclusions() {
        let sandbox = tempfile::tempdir().unwrap();
        let library = sandbox.path().join("写真");
        let excluded = library.join("対象外");
        std::fs::create_dir_all(&excluded).unwrap();
        let reference = sandbox.path().join("基準.png");
        let exact = library.join("原本.png");
        let resized = library.join("縮小.png");
        let pixels = RgbaImage::from_fn(150, 100, |x, y| {
            let level = if y > x * x % 100 { 110 } else { 230 };
            Rgba([level, level, level, 255])
        });
        pixels.save(&reference).unwrap();
        pixels.save(&exact).unwrap();
        let adjusted = library.join("00-明るさを調整.png");
        image::imageops::brighten(&pixels, 8)
            .save(&adjusted)
            .unwrap();
        pixels
            .save(excluded.join("除外される同一画像.png"))
            .unwrap();
        image::imageops::resize(&pixels, 75, 50, image::imageops::FilterType::Triangle)
            .save(&resized)
            .unwrap();
        let mut registry = crate::settings::CatalogRegistry::default();
        registry.roots.insert(library, true);
        registry.excluded.insert(excluded);
        let job = start_reference(
            ReferenceSource::File(reference),
            ReferenceScope::Catalog(registry, false),
            12,
            false,
            &Context::default(),
        );
        loop {
            match job.events.recv_timeout(Duration::from_secs(5)).unwrap() {
                Update::ReferenceFinished {
                    hits,
                    checked,
                    unread,
                } => {
                    assert_eq!((checked, unread), (3, 0));
                    assert_eq!(hits.len(), 3);
                    assert_eq!(hits[0].path.as_ref(), exact.as_path());
                    assert_eq!(hits[0].distance, 0);
                    assert!(
                        hits.iter()
                            .any(|hit| hit.path.as_ref() == resized.as_path())
                    );
                    assert!(
                        hits.iter()
                            .any(|hit| hit.path.as_ref() == adjusted.as_path())
                    );
                    break;
                }
                Update::Progress { .. } => {}
                Update::Failed(error) => panic!("{error}"),
                Update::Finished { .. } => panic!("wrong search mode"),
            }
        }
    }

    #[test]
    fn thumbnail_fingerprints_tolerate_resize_and_minor_brightness_adjustments() {
        let source = RgbaImage::from_fn(173, 129, |x, y| {
            let gray = if y > (x * x % 173) / 2 + 15 { 150 } else { 42 };
            let stripe = ((x / 13 + y / 11) % 3) as u8 * 7;
            Rgba([gray + stripe, gray + stripe, gray + stripe, 255])
        });
        let changed = image::imageops::brighten(
            &image::imageops::resize(&source, 86, 64, image::imageops::FilterType::Triangle),
            7,
        );
        let finger = Fingerprint::new();
        let distance = (finger.hash(&source) ^ finger.hash(&changed)).count_ones();
        assert!(
            distance <= 8,
            "resize and brightness changed {distance} bits"
        );
    }

    #[test]
    fn similar_fingerprints_form_a_group_even_when_only_adjacent_pairs_match() {
        let mut tree = Tree::default();
        let mut components = Components::new(5);
        for (index, hash) in [0, 3, 15, 15, u64::MAX].into_iter().enumerate() {
            if !tree.visit(hash, 2, |candidate| components.unite(index, candidate)) {
                tree.insert(hash, index);
            }
        }
        assert_eq!(
            components.finish(vec![1, 2, 3, 4, 5]),
            vec![vec![1, 2, 3, 4]]
        );
    }
}
