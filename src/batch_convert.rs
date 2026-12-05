use crate::edits::{self, Edit};
use crate::export::{self, Format};
use crate::metadata_write::{self, ExportMetadata};
use image::{DynamicImage, RgbaImage, imageops};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone)]
pub struct Input {
    pub path: PathBuf,
    pub relative: Option<PathBuf>,
}

impl Input {
    pub fn file(path: PathBuf) -> Self {
        Self {
            path,
            relative: None,
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Conflict {
    #[default]
    Suffix,
    Skip,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Recipe {
    pub edits: Vec<Edit>,
    pub format: Option<Format>,
    pub quality: u8,
    pub encoding: export::Encoding,
    pub pattern: String,
    pub preserve_folders: bool,
    pub conflict: Conflict,
    pub variants: Vec<u32>,
    pub workers: usize,
    pub metadata: ExportMetadata,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            edits: Vec::new(),
            format: Some(Format::Jpeg),
            quality: 90,
            encoding: export::Encoding::default(),
            pattern: "{name}".into(),
            preserve_folders: true,
            conflict: Conflict::Suffix,
            variants: Vec::new(),
            workers: 2,
            metadata: ExportMetadata::default(),
        }
    }
}

pub fn folder_inputs(
    root: &Path,
    recursive: bool,
    allow_raw: bool,
    hidden: bool,
) -> io::Result<Vec<Input>> {
    let mut directories = vec![root.to_owned()];
    let mut paths = Vec::new();
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory)? {
            let entry = entry?;
            if !hidden && crate::catalog::entry_is_hidden(&entry) {
                continue;
            }
            let kind = entry.file_type()?;
            if recursive && crate::catalog::can_walk(&entry, kind) {
                directories.push(entry.path());
            } else {
                let path = entry.path();
                if kind.is_file() && accepts(&path, allow_raw) {
                    let relative = path
                        .parent()
                        .and_then(|path| path.strip_prefix(root).ok())
                        .map(Path::to_owned);
                    paths.push(Input { path, relative });
                }
            }
        }
    }
    paths.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(paths)
}

pub fn accepts(path: &Path, allow_raw: bool) -> bool {
    crate::catalog::supported(path)
        && !crate::catalog::is_video(path)
        && !crate::catalog::is_pdf(path)
        && (allow_raw || !crate::catalog::is_raw(path))
}

pub fn apply(path: &Path, edits: &[Edit]) -> Result<RgbaImage, String> {
    edits.iter().try_fold(edits::read(path)?, |image, edit| {
        edit.apply(image).map_err(|error| error.to_string())
    })
}

struct Output {
    path: PathBuf,
    edge: Option<u32>,
}

struct Work<'a> {
    input: &'a Path,
    format: Format,
    outputs: Vec<Output>,
}

#[derive(Default)]
pub struct Report {
    pub files: usize,
    pub skipped: usize,
    pub failed: usize,
    pub issues: Vec<String>,
    pub cancelled: bool,
}

impl Report {
    fn failed(&mut self, path: &Path, error: &str) {
        self.failed += 1;
        if self.issues.len() < 12 {
            self.issues.push(format!("{}  {error}", path.display()));
        }
    }
}

pub fn save(
    inputs: &[Input],
    recipe: &Recipe,
    destination: &Path,
    bmp: bool,
    proceed: impl FnMut(usize) -> bool + Send,
) -> Result<Report, String> {
    let metadata_program = recipe
        .metadata
        .enabled()
        .then(metadata_write::program)
        .transpose()
        .map_err(|error| error.to_string())?;
    save_with_program(
        inputs,
        recipe,
        destination,
        bmp,
        metadata_program.as_deref(),
        proceed,
    )
}

pub(crate) fn save_with_program(
    inputs: &[Input],
    recipe: &Recipe,
    destination: &Path,
    bmp: bool,
    metadata_program: Option<&Path>,
    mut proceed: impl FnMut(usize) -> bool + Send,
) -> Result<Report, String> {
    let mut report = Report::default();
    let mut reserved = BTreeSet::new();
    let mut work = Vec::with_capacity(inputs.len());
    let variants: BTreeSet<u32> = recipe
        .variants
        .iter()
        .copied()
        .filter(|size| *size > 0)
        .collect();
    for (index, input) in inputs.iter().enumerate() {
        if !proceed(0) {
            report.cancelled = true;
            return Ok(report);
        }
        match plan_outputs(
            input,
            index,
            recipe,
            destination,
            bmp,
            &variants,
            &mut reserved,
        ) {
            Ok((task, skipped)) => {
                work.push(task);
                report.skipped += skipped;
            }
            Err(error) => report.failed(&input.path, &error),
        }
    }
    let progress = Mutex::new((report, proceed, inputs.len() - work.len()));
    let index = AtomicUsize::new(0);
    let count = recipe.workers.clamp(1, 4).min(work.len());
    std::thread::scope(|threads| {
        for _ in 0..count {
            threads.spawn(|| {
                while let Some(task) = work.get(index.fetch_add(1, Ordering::Relaxed)) {
                    if !update(&progress) {
                        break;
                    }
                    let mut saved = 0;
                    let result = save_outputs(task, recipe, metadata_program, &mut saved);
                    {
                        let (report, _, done) = &mut *progress.lock().unwrap();
                        report.files += saved;
                        if let Err(error) = result {
                            report.failed(task.input, &error);
                        }
                        *done += 1;
                    }
                    if !update(&progress) {
                        break;
                    }
                }
            });
        }
    });
    Ok(progress.into_inner().unwrap().0)
}

fn update(progress: &Mutex<(Report, impl FnMut(usize) -> bool + Send, usize)>) -> bool {
    let (report, proceed, done) = &mut *progress.lock().unwrap();
    let running = !report.cancelled && proceed(*done);
    report.cancelled = !running;
    running
}

fn plan_outputs<'a>(
    input: &'a Input,
    index: usize,
    recipe: &Recipe,
    destination: &Path,
    bmp: bool,
    variants: &BTreeSet<u32>,
    reserved: &mut BTreeSet<String>,
) -> Result<(Work<'a>, usize), String> {
    let format = recipe
        .format
        .or_else(|| Format::existing(&input.path))
        .ok_or("元の形式では作成できません。出力形式を選んでください")?;
    if !format.enabled(bmp) {
        return Err("BMP書き出しは機能設定でオフです。出力形式を選んでください。".into());
    }
    recipe.metadata.validate_format(format)?;
    let filename = input
        .path
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or("ファイル名を読み取れません")?;
    let stem = output_name(&recipe.pattern, filename, index + 1)?;
    let mut folder = destination.to_owned();
    if recipe.preserve_folders
        && let Some(relative) = &input.relative
    {
        if relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err("出力するフォルダ階層を確認してください".into());
        }
        folder.push(relative);
    }
    let mut outputs = Vec::new();
    let mut skipped = 0;
    for edge in std::iter::once(None).chain(variants.iter().copied().map(Some)) {
        let folder = edge.map_or_else(|| folder.clone(), |edge| folder.join(format!("{edge}px")));
        match reserve(&folder, &stem, format, recipe.conflict, reserved)? {
            Some(path) => outputs.push(Output { path, edge }),
            None => skipped += 1,
        }
    }
    Ok((
        Work {
            input: &input.path,
            format,
            outputs,
        },
        skipped,
    ))
}

fn output_name(pattern: &str, name: &str, index: usize) -> Result<String, String> {
    let mut pattern = pattern.trim();
    let mut output = String::new();
    loop {
        let (text, tail) = match pattern.split_once('{') {
            Some((text, tail)) => (text, Some(tail)),
            None => (pattern, None),
        };
        if text.contains('}') {
            return Err("出力名の書式で { と } の対応を確認してください".into());
        }
        output.push_str(text);
        let Some(tail) = tail else { break };
        let (key, next) = tail
            .split_once('}')
            .ok_or("出力名の書式で { と } の対応を確認してください")?;
        match key {
            "name" => output.push_str(name),
            "n" => output.push_str(&format!("{index:03}")),
            _ => return Err(format!("出力名の書式に使えない項目です ({{{key}}})")),
        }
        pattern = next;
    }
    if output.trim().is_empty()
        || output.encode_utf16().count() > 237
        || !crate::file_ops::valid_filename(&output)
    {
        return Err(format!(
            "Windowsで使える出力名を指定してください ({output})"
        ));
    }
    Ok(output)
}

fn reserve(
    folder: &Path,
    stem: &str,
    format: Format,
    conflict: Conflict,
    reserved: &mut BTreeSet<String>,
) -> Result<Option<PathBuf>, String> {
    let extension = format.extension();
    for index in 0..10_000 {
        let suffix = if index > 0 {
            format!(" ({index})")
        } else {
            String::new()
        };
        let path = folder.join(format!("{stem}{suffix}.{extension}"));
        let key = path.to_string_lossy().to_lowercase();
        let present = match std::fs::symlink_metadata(&path) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.to_string()),
        };
        if !present && reserved.insert(key) {
            return Ok(Some(path));
        }
        if conflict == Conflict::Skip {
            return Ok(None);
        }
    }
    Err("空いている出力名を確保できません".into())
}

fn save_outputs(
    task: &Work<'_>,
    recipe: &Recipe,
    metadata_program: Option<&Path>,
    saved: &mut usize,
) -> Result<(), String> {
    if task.outputs.is_empty() {
        return Ok(());
    }
    let converted = apply(task.input, &recipe.edits)?;
    let original = DynamicImage::ImageRgba8(converted);
    let save = export::Recipe {
        format: task.format,
        quality: recipe.quality,
        encoding: recipe.encoding,
        ..Default::default()
    };
    for output in &task.outputs {
        let scaled = output
            .edge
            .filter(|&edge| original.width().max(original.height()) > edge)
            .map(|edge| original.resize(edge, edge, imageops::FilterType::Lanczos3));
        let folder = output.path.parent().ok_or("出力先を指定してください")?;
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        let mut pending = tempfile::Builder::new()
            .suffix(&format!(".{}", task.format.extension()))
            .tempfile_in(folder)
            .map_err(|error| error.to_string())?;
        export::write_image(scaled.as_ref().unwrap_or(&original), &mut pending, save)
            .map_err(|error| error.to_string())?;
        let pending = pending.into_temp_path();
        if let Some(program) = metadata_program {
            recipe
                .metadata
                .copy(program, task.input, &pending)
                .map_err(|error| error.to_string())?;
        }
        pending
            .persist_noclobber(&output.path)
            .map_err(|error| format!("{} ({})", output.path.display(), error.error))?;
        *saved += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmp_original_format_respects_the_export_switch() {
        let sandbox = tempfile::tempdir().unwrap();
        let path = sandbox.path().join("写真.bmp");
        let output = sandbox.path().join("output");
        std::fs::create_dir(&output).unwrap();
        let image = image::RgbaImage::from_pixel(5, 11, image::Rgba([8, 9, 10, 99]));
        image.save(&path).unwrap();
        let sources = [Input::file(path)];
        let recipe = Recipe {
            format: None,
            ..Default::default()
        };
        let off = save(&sources, &recipe, &output, false, |_| true).unwrap();
        assert_eq!((off.files, off.failed), (0, 1));
        assert!(!output.join("写真.bmp").exists());
        let on = save(&sources, &recipe, &output, true, |_| true).unwrap();
        assert_eq!((on.files, on.failed), (1, 0));
        let decoded = image::open(output.join("写真.bmp")).unwrap().to_rgba8();
        assert_eq!(decoded, image);
    }
    use image::{Rgba, RgbaImage};

    #[test]
    fn converts_in_order_with_variants_and_stable_same_name_conflicts() {
        let temp = tempfile::tempdir().unwrap();
        let left = temp.path().join("素材A");
        let right = temp.path().join("素材B");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let [a, b] = [left, right].map(|root| root.join("写真.png"));
        RgbaImage::from_pixel(80, 40, Rgba([210, 40, 20, 255]))
            .save(&a)
            .unwrap();
        RgbaImage::from_pixel(80, 40, Rgba([30, 70, 220, 255]))
            .save(&b)
            .unwrap();
        let destination = temp.path().join("結果");
        let recipe = Recipe {
            edits: vec![Edit::Orientation {
                degrees: 90.0,
                flip_x: false,
                flip_y: false,
            }],
            format: None,
            variants: vec![32],
            workers: 2,
            ..Recipe::default()
        };
        let inputs = [a, b].map(Input::file);
        let result = save(&inputs, &recipe, &destination, true, |_| true).unwrap();
        assert_eq!(result.files, 4);
        assert_eq!(result.failed, 0);
        let primary = image::open(destination.join("写真.png"))
            .unwrap()
            .into_rgba8();
        let alternate = image::open(destination.join("写真 (1).png"))
            .unwrap()
            .into_rgba8();
        assert_eq!(primary.dimensions(), (40, 80));
        assert_eq!(primary.get_pixel(0, 0)[0], 210);
        assert_eq!(alternate.get_pixel(0, 0)[2], 220);
        assert_eq!(
            image::image_dimensions(destination.join("32px/写真.png")).unwrap(),
            (16, 32)
        );
        let skip = Recipe {
            conflict: Conflict::Skip,
            ..recipe
        };
        let result = save(&inputs, &skip, &destination, true, |_| true).unwrap();
        assert_eq!((result.files, result.skipped), (0, 4));
    }
}
