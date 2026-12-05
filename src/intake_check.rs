use std::collections::{HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, mpsc};

use eframe::egui::Context;
use serde_json::{Map, Value};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};

use crate::{catalog, metadata, photos, raw};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) enum Issue {
    #[default]
    Copy,
    Empty,
    Decode,
    Pair,
    Orphan,
    Date,
    Unchecked,
}

impl Issue {
    pub const ALL: [Self; 7] = [
        Self::Copy,
        Self::Empty,
        Self::Decode,
        Self::Pair,
        Self::Orphan,
        Self::Date,
        Self::Unchecked,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "コピー不一致",
            Self::Empty => "0バイト",
            Self::Decode => "デコード不可",
            Self::Pair => "RAW・JPEGの片方だけ",
            Self::Orphan => "孤立したXMP",
            Self::Date => "撮影日時なし",
            Self::Unchecked => "確認できなかった項目",
        }
    }
}

pub(crate) struct Finding {
    pub path: Arc<Path>,
    pub detail: String,
}

pub(crate) struct ImportReference {
    pub root: PathBuf,
    pairs: Vec<(PathBuf, PathBuf)>,
}

impl ImportReference {
    pub fn from_request(request: &crate::file_ops::Request) -> Option<Self> {
        let crate::file_ops::Request::Apply(plan) = request else {
            return None;
        };
        let output = plan.import.as_ref()?;
        let pairs = plan
            .items
            .iter()
            .filter(|item| {
                item.included && !(output.metadata.is_some() && is_xmp(&item.destination))
            })
            .map(|item| (item.source.clone(), item.destination.clone()))
            .collect();
        Some(Self {
            root: output.root.clone(),
            pairs,
        })
    }
}

pub(crate) enum Reference {
    None,
    Folder(PathBuf),
    Import(Arc<ImportReference>),
}

pub(crate) struct Options {
    pub folder: PathBuf,
    pub recursive: bool,
    pub reference: Reference,
}

#[derive(Default)]
pub(crate) struct Report {
    groups: [Vec<Finding>; 7],
    pub inspected: usize,
    pub compared: usize,
    pub no_metadata_tool: bool,
}

impl Report {
    pub fn findings(&self, issue: Issue) -> &[Finding] {
        &self.groups[issue as usize]
    }

    fn push(&mut self, issue: Issue, path: Arc<Path>, detail: impl Into<String>) {
        self.groups[issue as usize].push(Finding {
            path,
            detail: detail.into(),
        });
    }

    fn unreadable(&mut self, path: &Path, detail: impl ToString) {
        self.push(Issue::Unchecked, Arc::from(path), detail.to_string());
    }
}

#[derive(Default)]
struct Progress {
    cancelled: AtomicBool,
    checked: AtomicUsize,
}

impl Progress {
    fn keep_going(&self) -> bool {
        !self.cancelled.load(Relaxed)
    }
}

pub(crate) struct Job {
    progress: Arc<Progress>,
    pub result: mpsc::Receiver<io::Result<Report>>,
}

impl Job {
    pub fn start(options: Options, ctx: &Context) -> io::Result<Self> {
        let progress = Arc::new(Progress::default());
        let worker = Arc::clone(&progress);
        let (send, result) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("xyview-intake-check".to_owned())
            .spawn(move || {
                // This dedicated thread also issues the filesystem reads. Lower their priority together.
                let _ =
                    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
                let tool = metadata::runtime().ok();
                let result = check(options, tool.as_deref(), &worker);
                let _ = send.send(result);
                ctx.request_repaint();
            })?;
        Ok(Self { progress, result })
    }

    pub fn checked(&self) -> usize {
        self.progress.checked.load(Relaxed)
    }

    pub fn cancel(&self) {
        self.progress.cancelled.store(true, Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        !self.progress.keep_going()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.progress.cancelled.store(true, Relaxed);
    }
}

fn check(options: Options, tool: Option<&Path>, progress: &Progress) -> io::Result<Report> {
    let root = std::path::absolute(&options.folder)?;
    let mut report = Report {
        no_metadata_tool: tool.is_none(),
        ..Report::default()
    };
    let decoder = photos::Decoder::new();
    let wanted = || progress.keep_going();
    let mut pending = vec![root.clone()];
    while let Some(folder) = pending.pop() {
        if !wanted() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let reader = match fs::read_dir(&folder) {
            Ok(reader) => reader,
            Err(error) if folder == root => return Err(error),
            Err(error) => {
                report.unreadable(&folder, error);
                continue;
            }
        };
        let mut files = Vec::new();
        for entry in reader {
            if !wanted() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    report.unreadable(&folder, error);
                    continue;
                }
            };
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_file() && relevant(&path) => files.push(entry),
                Ok(kind) if options.recursive && catalog::can_walk(&entry, kind) => {
                    pending.push(path)
                }
                Ok(_) => {}
                Err(error) => report.unreadable(&path, error),
            }
        }
        check_files(&files, &decoder, tool, progress, &mut report);
    }
    if let Err(error) = check_reference(
        &root,
        options.reference,
        options.recursive,
        progress,
        &mut report,
    ) {
        if error.kind() == io::ErrorKind::Interrupted {
            return Err(error);
        }
        report.unreadable(&root, format!("コピーを照合できません ({error})"));
    }
    if !wanted() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    for findings in &mut report.groups {
        findings.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    }
    Ok(report)
}

fn is_xmp(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xmp"))
}

fn relevant(path: &Path) -> bool {
    catalog::supported(path) || is_xmp(path)
}

fn name_key(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}

fn check_files(
    files: &[fs::DirEntry],
    decoder: &photos::Decoder,
    tool: Option<&Path>,
    progress: &Progress,
    report: &mut Report,
) {
    let wanted = || progress.keep_going();
    let mut by_name = HashSet::new();
    let mut by_stem = HashSet::new();
    let mut pairs: HashMap<String, (bool, bool)> = HashMap::new();
    let mut sidecars = HashMap::new();
    for file in files {
        if !wanted() {
            return;
        }
        let path = file.path();
        let name = file.file_name();
        if is_xmp(&path) {
            sidecars.insert(name_key(path.file_stem().unwrap_or_default()), path);
        } else {
            by_name.insert(name_key(&name));
            by_stem.insert(name_key(path.file_stem().unwrap_or_default()));
            if let Some(pair) = crate::file_ops::photo_set_key(&path) {
                let (raw, jpeg) = pairs.entry(pair).or_default();
                if catalog::is_raw(&path) {
                    *raw = true;
                } else {
                    *jpeg = true;
                }
            }
        }
    }
    let mut date_batch = Vec::with_capacity(64);
    for entry in files {
        if !wanted() {
            return;
        }
        let path = entry.path();
        let reading = entry.metadata();
        if let Err(error) = &reading {
            report.unreadable(&path, error);
            continue;
        }
        report.inspected += 1;
        progress.checked.fetch_add(1, Relaxed);
        let empty = reading.is_ok_and(|info| info.len() == 0);
        if empty {
            report.push(
                Issue::Empty,
                Arc::from(path.as_path()),
                "ファイルサイズは0バイトです",
            );
        }
        let stem = name_key(path.file_stem().unwrap_or_default());
        if is_xmp(&path) {
            if !by_name.contains(&stem) && !by_stem.contains(&stem) {
                report.push(
                    Issue::Orphan,
                    Arc::from(path.as_path()),
                    "同じ名前の画像・動画が同じフォルダにありません",
                );
            }
            continue;
        }
        if let Some(pair) = crate::file_ops::photo_set_key(&path)
            && let Some(&(raw, jpeg)) = pairs.get(&pair)
            && raw != jpeg
        {
            report.push(
                Issue::Pair,
                Arc::from(path.as_path()),
                if raw {
                    "対応するJPEGが見つかりません"
                } else {
                    "対応するRAWが見つかりません"
                },
            );
        }
        if empty {
            continue;
        }
        let decoded = if catalog::is_video(&path) {
            decoder.video_thumbnail(&path, 120, &wanted).is_some()
        } else if catalog::is_raw(&path) {
            raw::thumbnail(&path, 120, false, &wanted).is_some()
                || decoder
                    .read_when_wanted(&path, 120, false, &wanted)
                    .is_some()
        } else {
            decoder
                .read_when_wanted(&path, 120, false, &wanted)
                .is_some()
        };
        if !wanted() {
            return;
        }
        if !decoded {
            report.push(
                Issue::Decode,
                Arc::from(path.as_path()),
                "現在のデコーダーで画像または動画の最初の映像を読み込めません",
            );
        } else if !catalog::is_pdf(&path)
            && let Some(tool) = tool
        {
            let attached = sidecars.get(&name_key(&entry.file_name()));
            date_batch.push(DateInput {
                sidecars: [sidecars.get(&stem), attached],
                path,
            });
            if date_batch.len() == date_batch.capacity() {
                check_dates(&date_batch, tool, &wanted, report);
                date_batch.clear();
            }
        }
    }
    if let Some(tool) = tool
        && !date_batch.is_empty()
        && wanted()
    {
        check_dates(&date_batch, tool, &wanted, report);
    }
}

struct DateInput<'a> {
    path: PathBuf,
    sidecars: [Option<&'a PathBuf>; 2],
}

fn check_dates(
    batch: &[DateInput<'_>],
    tool: &Path,
    wanted: &dyn Fn() -> bool,
    report: &mut Report,
) {
    let paths: HashSet<_> = batch
        .iter()
        .flat_map(|item| std::iter::once(&item.path).chain(item.sidecars.into_iter().flatten()))
        .cloned()
        .collect();
    let paths: Vec<_> = paths.into_iter().collect();
    let tags = [
        "-DateTimeOriginal",
        "-CreationDate",
        "-CreateDate",
        "-MediaCreateDate",
        "-DateCreated",
        "-Error",
    ];
    let records = metadata::run_tool_inner(tool, &paths, &tags, Some(wanted)).and_then(|data| {
        serde_json::from_slice::<Vec<Map<String, Value>>>(&data).map_err(io::Error::other)
    });
    if !wanted() {
        return;
    }
    let records = match records {
        Ok(records) => records,
        Err(error) => {
            for item in batch {
                report.unreadable(&item.path, format!("撮影日時を確認できません ({error})"));
            }
            return;
        }
    };
    let records: HashMap<_, _> = records
        .iter()
        .filter_map(|record| {
            Some((
                metadata::source_path(record.get("SourceFile")?.as_str()?),
                record,
            ))
        })
        .collect();
    for item in batch {
        let keys = std::iter::once(&item.path).chain(item.sidecars.into_iter().flatten());
        let (mut valid, mut unknown) = (false, false);
        for path in keys {
            match records.get(&metadata::source_path(&path.to_string_lossy())) {
                Some(record)
                    if !record
                        .keys()
                        .any(|key| key.ends_with(":Error") || key == "Error") =>
                {
                    valid |= has_capture_date(record, catalog::is_video(&item.path));
                }
                _ => unknown = true,
            }
        }
        if !valid && unknown {
            report.unreadable(&item.path, "撮影日時を確認できません");
        } else if !valid {
            report.push(
                Issue::Date,
                Arc::from(item.path.as_path()),
                "ファイルと対応するXMPに有効な撮影日時がありません",
            );
        }
    }
}

fn has_capture_date(record: &Map<String, Value>, video: bool) -> bool {
    record.iter().any(|(key, value)| {
        let field = key.rsplit(':').next().unwrap_or(key);
        let capture = matches!(field, "DateTimeOriginal" | "DateCreated")
            || video && matches!(field, "CreationDate" | "MediaCreateDate" | "CreateDate");
        capture
            && value
                .as_str()
                .is_some_and(|text| crate::file_ops::times::date_ticks(text, None).is_ok())
    })
}

fn check_reference(
    root: &Path,
    reference: Reference,
    recursive: bool,
    progress: &Progress,
    report: &mut Report,
) -> io::Result<()> {
    let mut comparer = CopyComparer::new();
    match reference {
        Reference::None => {}
        Reference::Import(import) => {
            if fs::canonicalize(&import.root)? != fs::canonicalize(root)? {
                return Err(io::Error::other(
                    "取り込みの保存先と検査フォルダをそろえてください",
                ));
            }
            for (source, destination) in &import.pairs {
                if !progress.keep_going() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                comparer.report(source, destination, progress, report);
            }
        }
        Reference::Folder(source) => {
            let source = fs::canonicalize(source)?;
            if source == fs::canonicalize(root)? {
                return Err(io::Error::other("照合元には別のフォルダを選んでください"));
            }
            let mut pending = vec![source.clone()];
            while let Some(folder) = pending.pop() {
                for entry in match fs::read_dir(&folder) {
                    Ok(reader) => reader,
                    Err(error) => {
                        report.unreadable(&folder, error);
                        continue;
                    }
                } {
                    if !progress.keep_going() {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(error) => {
                            report.unreadable(&folder, error);
                            continue;
                        }
                    };
                    let path = entry.path();
                    match entry.file_type() {
                        Ok(kind) if kind.is_file() && relevant(&path) => {
                            if let Ok(relative) = path.strip_prefix(&source) {
                                comparer.report(&path, &root.join(relative), progress, report);
                            }
                        }
                        Ok(kind) if recursive && catalog::can_walk(&entry, kind) => {
                            pending.push(path)
                        }
                        Ok(_) => {}
                        Err(error) => report.unreadable(&path, error),
                    }
                }
            }
        }
    }
    Ok(())
}

struct CopyComparer {
    source: Vec<u8>,
    copy: Vec<u8>,
}

impl CopyComparer {
    fn new() -> Self {
        Self {
            source: vec![0; 128 * 1024],
            copy: vec![0; 128 * 1024],
        }
    }

    fn report(
        &mut self,
        source: &Path,
        destination: &Path,
        progress: &Progress,
        report: &mut Report,
    ) {
        match self.compare(source, destination, progress) {
            Ok(result) => {
                if let Some(detail) = result {
                    report.push(Issue::Copy, Arc::from(destination), detail);
                }
                report.compared += 1;
            }
            Err(error) if error.kind() != io::ErrorKind::Interrupted => {
                report.unreadable(
                    destination,
                    format!(
                        "コピーを照合できません。元のファイル {} ({error})",
                        source.display()
                    ),
                );
            }
            Err(_) => {}
        }
        progress.checked.fetch_add(1, Relaxed);
    }

    fn compare(
        &mut self,
        source: &Path,
        destination: &Path,
        progress: &Progress,
    ) -> io::Result<Option<String>> {
        let mut source = File::open(source)?;
        let original = source.metadata()?;
        let mut destination = match File::open(destination) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Some("コピー先にファイルがありません".to_owned()));
            }
            Err(error) => return Err(error),
        };
        let copied = destination.metadata()?;
        if original.len() != copied.len() {
            let label = if copied.len() < original.len() {
                "コピーが元より短い"
            } else {
                "コピーが元より長い"
            };
            return Ok(Some(format!(
                "{label}（コピー {} B、元 {} B）",
                copied.len(),
                original.len()
            )));
        }
        let mut remaining = original.len();
        let mut different = false;
        while remaining > 0 {
            if !progress.keep_going() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let length = remaining.min(self.source.len() as u64) as usize;
            let (expected, actual) = (&mut self.source[..length], &mut self.copy[..length]);
            source.read_exact(expected)?;
            destination.read_exact(actual)?;
            if expected != actual {
                different = true;
                break;
            }
            remaining -= length as u64;
        }
        let unchanged = |file: &File, before: &Metadata| {
            file.metadata().is_ok_and(|now| {
                now.len() == before.len() && now.modified().ok() == before.modified().ok()
            })
        };
        if !unchanged(&source, &original) || !unchanged(&destination, &copied) {
            return Err(io::Error::other("照合中にファイルが変わりました"));
        }
        Ok(different.then(|| "サイズは同じですが内容が元のファイルと異なります".to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(report: &Report, issue: Issue) -> Vec<String> {
        report
            .findings(issue)
            .iter()
            .map(|row| {
                row.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    #[test]
    fn classifies_incomplete_copy_and_missing_files_separately_from_bad_media_and_orphan_xmp() {
        let work = tempfile::tempdir().unwrap();
        let original = work.path().join("原本");
        let target = work.path().join("取り込み");
        let child = target.join("写真");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir_all(original.join("写真")).unwrap();
        for (file, original_data, copied_data) in [
            ("短い.xmp", &b"1234567890"[..], Some(&b"123"[..])),
            ("同じサイズで異なる.xmp", &b"1234"[..], Some(&b"1235"[..])),
            ("ファイルがない.xmp", &b"xyz"[..], None),
        ] {
            fs::write(original.join("写真").join(file), original_data).unwrap();
            if let Some(copied_data) = copied_data {
                fs::write(child.join(file), copied_data).unwrap();
            }
        }
        fs::write(child.join("空.png"), b"").unwrap();
        fs::write(child.join("不良.png"), b"broken image").unwrap();
        fs::write(child.join("不良.png.xmp"), b"matching path").unwrap();
        fs::write(child.join("ペア.ARW"), b"").unwrap();
        image::RgbImage::new(12, 8)
            .save(child.join("ペア.JPG"))
            .unwrap();
        image::RgbImage::new(12, 8)
            .save(child.join("JPEGだけ.jpg"))
            .unwrap();
        let report = check(
            Options {
                folder: target,
                recursive: true,
                reference: Reference::Folder(original),
            },
            None,
            &Progress::default(),
        )
        .unwrap();
        let has = |issue, name: &str| names(&report, issue).iter().any(|file| file == name);
        assert_eq!(report.compared, 3);
        assert_eq!(report.findings(Issue::Copy).len(), 3);
        assert!(
            report
                .findings(Issue::Copy)
                .iter()
                .any(|row| row.detail.contains("元より短い"))
        );
        assert!(
            report
                .findings(Issue::Copy)
                .iter()
                .any(|row| row.detail.contains("サイズは同じ"))
        );
        assert!(
            report
                .findings(Issue::Copy)
                .iter()
                .any(|row| row.detail.contains("ファイルがありません"))
        );
        assert!(has(Issue::Empty, "空.png"));
        assert_eq!(names(&report, Issue::Decode), ["不良.png"]);
        assert_eq!(names(&report, Issue::Pair), ["JPEGだけ.jpg"]);
        assert_eq!(report.findings(Issue::Orphan).len(), 2);
        assert!(!has(Issue::Orphan, "不良.png.xmp"));
        assert!(report.no_metadata_tool);
        assert!(report.findings(Issue::Date).is_empty());
    }

    #[test]
    fn import_reference_checks_the_planned_destination_after_rename_and_cancels() {
        let work = tempfile::tempdir().unwrap();
        let original = work.path().join("original");
        let target = work.path().join("target");
        fs::create_dir_all(&original).unwrap();
        fs::create_dir_all(&target).unwrap();
        let source = original.join("original.png");
        image::RgbImage::new(12, 8).save(&source).unwrap();
        let copied = target.join("名前変更.png");
        let plan = crate::file_ops::plan_import(
            vec![(source.clone(), copied.clone())],
            None,
            crate::media_import::Output {
                root: target.clone(),
                metadata: None,
            },
        )
        .unwrap();
        let reference = Arc::new(
            ImportReference::from_request(&crate::file_ops::Request::Apply(plan)).unwrap(),
        );
        fs::write(&copied, b"short").unwrap();
        let options = || Options {
            folder: target.clone(),
            recursive: false,
            reference: Reference::Import(Arc::clone(&reference)),
        };
        let report = check(options(), None, &Progress::default()).unwrap();
        assert_eq!(names(&report, Issue::Copy), ["名前変更.png"]);
        fs::copy(&source, &copied).unwrap();
        let report = check(options(), None, &Progress::default()).unwrap();
        assert_eq!(report.compared, 1);
        assert!(report.findings(Issue::Copy).is_empty());
        let cancelled = Progress::default();
        cancelled.cancelled.store(true, Relaxed);
        assert!(
            matches!(check(options(), None, &cancelled), Err(error) if error.kind() == io::ErrorKind::Interrupted)
        );
    }

    #[test]
    fn camera_timestamp_falls_back_to_its_xmp_and_does_not_use_the_filesystem_date() {
        let Some(tool) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let work = tempfile::tempdir().unwrap();
        let folder = work.path().join("日付検査");
        fs::create_dir(&folder).unwrap();
        for name in ["撮影日時あり.png", "撮影日時なし.png"] {
            image::RgbaImage::new(12, 8)
                .save(folder.join(name))
                .unwrap();
        }
        fs::write(folder.join("撮影日時あり.png.xmp"), br#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:exif="http://ns.adobe.com/exif/1.0/" exif:DateTimeOriginal="2024-05-06T07:08:09+09:00"/>
</rdf:RDF>
</x:xmpmeta>"#).unwrap();
        let options = Options {
            folder,
            recursive: false,
            reference: Reference::None,
        };
        let report = check(options, Some(Path::new(&tool)), &Progress::default()).unwrap();
        assert_eq!(names(&report, Issue::Date), ["撮影日時なし.png"]);
        assert!(report.findings(Issue::Unchecked).is_empty());
    }
}
