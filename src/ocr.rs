use crate::photos::Decoder;
use eframe::egui::Context;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::HSTRING;

const CACHE_SLOTS: u64 = 4096;

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Locale {
    #[default]
    Windows,
    Japanese,
    English,
}

impl Locale {
    pub const CHOICES: [Self; 3] = [Self::Windows, Self::Japanese, Self::English];

    pub fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windowsの設定",
            Self::Japanese => "日本語",
            Self::English => "英語",
        }
    }

    fn tag(self) -> Option<&'static str> {
        match self {
            Self::Windows => None,
            Self::Japanese => Some("ja"),
            Self::English => Some("en-US"),
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Line {
    text: String,
    bounds: [f32; 4],
}

#[derive(Deserialize, Serialize)]
struct Cached {
    key: u64,
    lines: Vec<Line>,
}

#[derive(Clone)]
pub struct Hit {
    pub index: usize,
    pub excerpt: String,
    pub bounds: Vec<[f32; 4]>,
}

#[derive(Default)]
pub struct Progress {
    pub examined: usize,
    pub total: usize,
    pub unread: usize,
    pub hits: Vec<Hit>,
    pub finished: bool,
    pub error: Option<String>,
}

pub struct Search {
    cancel: Arc<AtomicBool>,
    pub events: Receiver<Progress>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub fn start(
    files: Vec<(usize, Arc<Path>)>,
    query: String,
    locale: Locale,
    cache: Option<PathBuf>,
    ctx: &Context,
) -> Search {
    let (send, events) = mpsc::sync_channel(4);
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut progress = Progress {
            total: files.len(),
            ..Default::default()
        };
        let engine = match Engine::new(locale) {
            Ok(engine) => engine,
            Err(error) => {
                progress.error = Some(error.to_string());
                progress.finished = true;
                let _ = send.send(progress);
                ctx.request_repaint();
                return;
            }
        };
        let cache = cache
            .map(|root| root.join("ocr-v1"))
            .filter(|dir| fs::create_dir_all(dir).is_ok());
        let decoder = Decoder::new();
        let query = normalized(&query);
        let mut last_update = Instant::now();
        for (index, path) in files {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let result = load_lines(&engine, &decoder, &path, cache.as_deref());
            progress.examined += 1;
            match result {
                Ok(lines) => {
                    if let Some(hit) = find(index, &lines, &query) {
                        progress.hits.push(hit);
                    }
                }
                Err(_) => progress.unread += 1,
            }
            if last_update.elapsed() >= Duration::from_millis(85) || progress.hits.len() >= 32 {
                let hits = std::mem::take(&mut progress.hits);
                let update = Progress {
                    examined: progress.examined,
                    total: progress.total,
                    unread: progress.unread,
                    hits,
                    ..Default::default()
                };
                if send.send(update).is_err() {
                    return;
                }
                last_update = Instant::now();
                ctx.request_repaint();
            }
        }
        progress.finished = true;
        let _ = send.send(progress);
        ctx.request_repaint();
    });
    Search { cancel, events }
}

fn normalized(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn find(index: usize, lines: &[Line], query: &str) -> Option<Hit> {
    let mut matches = lines
        .iter()
        .filter(|line| normalized(&line.text).contains(query));
    let first = matches.next()?;
    let bounds = std::iter::once(first)
        .chain(matches)
        .take(48)
        .map(|line| line.bounds)
        .collect();
    Some(Hit {
        index,
        excerpt: first.text.chars().take(240).collect(),
        bounds,
    })
}

fn load_lines(
    engine: &Engine,
    decoder: &Decoder,
    path: &Path,
    cache: Option<&Path>,
) -> io::Result<Vec<Line>> {
    let cache_path = cache.and_then(|cache| {
        let key = cache_key(path, &engine.language).ok()?;
        Some((cache.join(format!("{:04x}.json", key % CACHE_SLOTS)), key))
    });
    if let Some((cached, key)) = &cache_path {
        let mut bytes = Vec::new();
        if fs::File::open(cached)
            .and_then(|file| file.take(512 * 1024 + 1).read_to_end(&mut bytes))
            .is_ok()
        {
            if bytes.len() <= 512 * 1024 {
                if let Ok(value) = serde_json::from_slice::<Cached>(&bytes) {
                    if value.key == *key {
                        return Ok(value.lines);
                    }
                }
            }
        }
    }
    let picture = if crate::catalog::is_raw(path) {
        decoder.raw(path, engine.edge, false)
    } else {
        decoder.read(path, engine.edge)
    }
    .ok_or_else(|| io::Error::other("画像を開けません"))?;
    let lines = engine.recognize(&picture)?;
    if let Some((file, key)) = cache_path {
        if cache_key(path, &engine.language).ok() == Some(key) {
            if let Some(directory) = file.parent() {
                if let Ok(mut temporary) = tempfile::NamedTempFile::new_in(directory) {
                    if let Ok(bytes) = serde_json::to_vec(&Cached {
                        key,
                        lines: lines.clone(),
                    }) {
                        if bytes.len() <= 512 * 1024 && temporary.write_all(&bytes).is_ok() {
                            let _ = temporary.persist(file);
                        }
                    }
                }
            }
        }
    }
    Ok(lines)
}

fn cache_key(path: &Path, locale: &str) -> io::Result<u64> {
    let meta = fs::metadata(path)?;
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    locale.hash(&mut hash);
    meta.len().hash(&mut hash);
    meta.modified()?.hash(&mut hash);
    Ok(hash.finish())
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

struct Engine {
    recognizer: OcrEngine,
    language: String,
    edge: u32,
    _apartment: Apartment,
}

impl Engine {
    fn new(locale: Locale) -> io::Result<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(io::Error::other)?;
        let apartment = Apartment;
        let recognizer = if let Some(tag) = locale.tag() {
            Language::CreateLanguage(&HSTRING::from(tag))
                .and_then(|language| OcrEngine::TryCreateFromLanguage(&language))
        } else {
            OcrEngine::TryCreateFromUserProfileLanguages()
        }
        .map_err(|_| {
            io::Error::other(format!(
                "WindowsのOCR言語を利用できません。選択中の言語は「{}」です",
                locale.label()
            ))
        })?;
        let language = recognizer
            .RecognizerLanguage()
            .and_then(|language| language.LanguageTag())
            .map_err(io::Error::other)?
            .to_string_lossy();
        let edge = OcrEngine::MaxImageDimension()
            .map_err(io::Error::other)?
            .min(3072);
        Ok(Self {
            recognizer,
            language,
            edge,
            _apartment: apartment,
        })
    }

    fn recognize(&self, image: &RgbaImage) -> io::Result<Vec<Line>> {
        let grayscale: Vec<u8> = image
            .pixels()
            .map(|pixel| {
                let [r, g, b, a] = pixel.0.map(u32::from);
                let gray = (77 * r + 150 * g + 29 * b) >> 8;
                (255 - (255 - gray) * a / 255) as u8
            })
            .collect();
        let recognize = || -> windows::core::Result<_> {
            let writer = DataWriter::new()?;
            writer.WriteBytes(&grayscale)?;
            let buffer = writer.DetachBuffer()?;
            let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
                &buffer,
                BitmapPixelFormat::Gray8,
                image.width() as i32,
                image.height() as i32,
            )?;
            self.recognizer.RecognizeAsync(&bitmap)?.join()
        };
        let recognized = recognize().map_err(io::Error::other)?;
        let mut lines = Vec::new();
        for line in recognized
            .Lines()
            .map_err(io::Error::other)?
            .into_iter()
            .take(1024)
        {
            let text = line.Text().map_err(io::Error::other)?.to_string_lossy();
            let words = line.Words().map_err(io::Error::other)?;
            let mut bounds = [1.0_f32, 1.0, 0.0, 0.0];
            for word in words {
                let rect = word.BoundingRect().map_err(io::Error::other)?;
                bounds[0] = bounds[0].min(rect.X / image.width() as f32);
                bounds[1] = bounds[1].min(rect.Y / image.height() as f32);
                bounds[2] = bounds[2].max((rect.X + rect.Width) / image.width() as f32);
                bounds[3] = bounds[3].max((rect.Y + rect.Height) / image.height() as f32);
            }
            if bounds[0] < bounds[2] && bounds[1] < bounds[3] {
                lines.push(Line {
                    text: text.chars().take(1200).collect(),
                    bounds,
                });
            }
        }
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_original_text_and_retains_matched_image_bounds() {
        let line = Line {
            text: "旅行 レ シ ー ト".into(),
            bounds: [0.1, 0.2, 0.6, 0.3],
        };
        let hit = find(2, &[line], &normalized("レシート")).unwrap();
        assert_eq!(hit.index, 2);
        assert_eq!(hit.bounds, [[0.1, 0.2, 0.6, 0.3]]);
    }

    #[test]
    fn reads_japanese_and_english_test_images_with_windows_ocr() {
        let Some(samples) = std::env::var_os("XYVIEW_TEST_OCR_DIR") else {
            return;
        };
        for (locale, filename, expected) in [
            (Locale::Japanese, "japanese.png", "領収書"),
            (Locale::English, "english.png", "review245"),
        ] {
            let engine = Engine::new(locale).unwrap();
            let image = image::open(Path::new(&samples).join(filename))
                .unwrap()
                .into_rgba8();
            let lines = engine.recognize(&image).unwrap();
            assert!(
                find(0, &lines, expected).is_some(),
                "{:?}",
                lines.iter().map(|line| &line.text).collect::<Vec<_>>()
            );
        }
    }
}
