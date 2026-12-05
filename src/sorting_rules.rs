use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, mpsc};

use eframe::egui::Context;
use serde::{Deserialize, Serialize};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};

use crate::catalog::Photo;
use crate::file_ops::{ReservedPreview, preview_reserved_moves_while};
use crate::settings::{CategoryChoice, Marks};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Kind {
    #[default]
    Any,
    Photo,
    Raw,
    Jpeg,
    Video,
    Pdf,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Any,
        Self::Photo,
        Self::Raw,
        Self::Jpeg,
        Self::Video,
        Self::Pdf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "画像・動画・PDF",
            Self::Photo => "写真（RAWを含む）",
            Self::Raw => "RAW",
            Self::Jpeg => "JPEG",
            Self::Video => "動画",
            Self::Pdf => "PDF",
        }
    }

    fn accepts(self, kind: Self) -> bool {
        self == Self::Any
            || self == kind
            || self == Self::Photo && matches!(kind, Self::Raw | Self::Jpeg)
    }

    fn of(photo: &Photo) -> Self {
        if photo.raw {
            Self::Raw
        } else if photo.video {
            Self::Video
        } else if photo.pdf {
            Self::Pdf
        } else if photo.path.extension().is_some_and(|ext| {
            ["jpg", "jpeg", "jfif"]
                .iter()
                .any(|jpeg| ext.eq_ignore_ascii_case(jpeg))
        }) {
            Self::Jpeg
        } else {
            Self::Photo
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Rule {
    pub enabled: bool,
    pub folder: Option<PathBuf>,
    pub filename: String,
    pub kind: Kind,
    pub stars: u8,
    pub checked: bool,
    pub color: Option<u8>,
    pub category: String,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            enabled: true,
            folder: None,
            filename: String::new(),
            kind: Kind::Any,
            stars: 0,
            checked: false,
            color: None,
            category: String::new(),
        }
    }
}

pub(crate) struct Sample {
    pub path: Arc<Path>,
    name: String,
    kind: Kind,
    marks: Option<Box<Marks>>,
}

impl Sample {
    pub fn new(photo: &Photo, marks: Option<&Marks>, categories: bool) -> Self {
        let marks = marks.map(|marks| {
            Box::new(Marks {
                stars: marks.stars,
                checked: marks.checked,
                color: marks.color,
                categories: if categories {
                    marks.categories.clone()
                } else {
                    BTreeSet::new()
                },
                ..Marks::default()
            })
        });
        Self {
            path: Arc::clone(&photo.path),
            name: photo.search_name.clone(),
            kind: Kind::of(photo),
            marks,
        }
    }
}

struct CompiledRule {
    name: String,
    rule: Rule,
    category: Option<CategoryChoice>,
    resolved: Option<PathBuf>,
}

impl CompiledRule {
    fn failures(&self, sample: &Sample) -> impl Iterator<Item = &'static str> {
        let marks = sample.marks.as_deref();
        [
            (!self.rule.kind.accepts(sample.kind), "形式が条件と違います"),
            (
                !self.rule.filename.is_empty() && !sample.name.contains(&self.rule.filename),
                "ファイル名に指定した文字がありません",
            ),
            (
                marks.map_or(0, |marks| marks.stars) < self.rule.stars,
                "星の評価が条件に届きません",
            ),
            (
                self.rule.checked && !marks.is_some_and(|marks| marks.checked),
                "チェックが付いていません",
            ),
            (
                self.rule
                    .color
                    .is_some_and(|color| color != marks.map_or(0, |marks| marks.color)),
                "色ラベルが違います",
            ),
            (
                self.category
                    .as_ref()
                    .is_some_and(|category| !category.accepts(marks)),
                "指定カテゴリに登録されていません",
            ),
        ]
        .into_iter()
        .filter_map(|(failed, label)| failed.then_some(label))
    }

    fn destination(&self) -> Option<&Path> {
        self.resolved.as_deref().or(self.rule.folder.as_deref())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Outcome {
    #[default]
    Ready,
    Conflict,
    Excluded,
    Blocked,
}

impl Outcome {
    pub const ALL: [Self; 4] = [Self::Ready, Self::Conflict, Self::Excluded, Self::Blocked];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "移動先あり",
            Self::Conflict => "ルールが競合",
            Self::Excluded => "条件の対象外",
            Self::Blocked => "移動できない",
        }
    }
}

pub(crate) struct Row {
    pub sample: Sample,
    pub outcome: Outcome,
    pub detail: String,
    pub destination: Option<PathBuf>,
}

pub(crate) struct Report {
    pub rows: Vec<Row>,
    pub groups: [Vec<usize>; 4],
    pub plan: ReservedPreview,
    rules: Vec<CompiledRule>,
}

impl Report {
    pub fn explain(&self, index: usize) -> impl Iterator<Item = (&str, Option<&Path>, String)> {
        self.rules.iter().map(move |rule| {
            let reasons: Vec<_> = rule.failures(&self.rows[index].sample).collect();
            let message = if reasons.is_empty() {
                "すべての条件に一致".to_owned()
            } else {
                reasons.join("・")
            };
            (rule.name.as_str(), rule.rule.folder.as_deref(), message)
        })
    }
}

pub(crate) struct Job {
    pub result: mpsc::Receiver<io::Result<Report>>,
    cancelled: Arc<AtomicBool>,
}

impl Job {
    pub fn start(
        samples: Vec<Sample>,
        rules: BTreeMap<String, Rule>,
        extensions: Option<String>,
        ctx: &Context,
    ) -> io::Result<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker = Arc::clone(&cancelled);
        let (sender, result) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("xyview-sorting-rules".into())
            .spawn(move || {
                let _ =
                    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
                let result = evaluate(samples, rules, extensions.as_deref(), &|| {
                    !worker.load(Relaxed)
                });
                let _ = sender.send(result);
                ctx.request_repaint();
            })?;
        Ok(Self { result, cancelled })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn compile(rules: BTreeMap<String, Rule>, wanted: &dyn Fn() -> bool) -> Vec<CompiledRule> {
    let mut folders = BTreeMap::new();
    rules
        .into_iter()
        .take_while(|_| wanted())
        .filter(|(_, rule)| rule.enabled)
        .map(|(name, mut rule)| {
            rule.filename = rule.filename.trim().to_lowercase();
            rule.folder = rule.folder.filter(|folder| folder.is_absolute());
            let category =
                (!rule.category.is_empty()).then(|| CategoryChoice::Named(rule.category.clone()));
            let resolved = rule.folder.as_ref().and_then(|path| {
                folders
                    .entry(path.clone())
                    .or_insert_with_key(|path| fs::canonicalize(path).ok())
                    .clone()
            });
            CompiledRule {
                name,
                rule,
                category,
                resolved,
            }
        })
        .collect()
}

fn evaluate(
    samples: Vec<Sample>,
    rules: BTreeMap<String, Rule>,
    extensions: Option<&str>,
    wanted: &dyn Fn() -> bool,
) -> io::Result<Report> {
    let interrupted = || io::Error::from(io::ErrorKind::Interrupted);
    let rules = compile(rules, wanted);
    let mut planned = Vec::new();
    let mut primaries = Vec::new();
    let mut rows = Vec::with_capacity(samples.len());
    for sample in samples {
        if !wanted() {
            return Err(interrupted());
        }
        let (outcome, detail, destination) = route(&sample, &rules);
        if outcome == Outcome::Ready
            && let Some(folder) = &destination
        {
            planned.push((sample.path.to_path_buf(), folder.clone()));
            primaries.push(rows.len());
        }
        rows.push(Row {
            sample,
            outcome,
            detail,
            destination,
        });
    }
    let mut plan =
        preview_reserved_moves_while(planned, extensions, wanted).ok_or_else(interrupted)?;
    let excluded: BTreeSet<_> = if extensions.is_some() {
        rows.iter()
            .filter(|row| row.outcome != Outcome::Ready)
            .map(|row| row.sample.path.to_string_lossy().to_lowercase())
            .collect()
    } else {
        BTreeSet::new()
    };
    let mut order = primaries.into_iter();
    let mut owners = Vec::with_capacity(plan.rows.len());
    for index in 0..plan.rows.len() {
        if !wanted() {
            return Err(interrupted());
        }
        let row = &plan.rows[index];
        let owner = row
            .parent
            .map_or_else(|| order.next(), |parent| owners.get(parent).copied())
            .expect("planned move has a preview row");
        owners.push(owner);
        let issue = row
            .issue
            .as_deref()
            .or(row
                .overlap
                .then_some("元ファイルまたは移動先が別の行と重複しています"))
            .or_else(|| {
                (row.parent.is_some()
                    && excluded.contains(&row.source.to_string_lossy().to_lowercase()))
                .then_some("見本で競合または対象外になっています")
            });
        if let Some(issue) = issue {
            let result = &mut rows[owner];
            result.outcome = Outcome::Blocked;
            result.detail = if row.parent.is_none() {
                issue.to_owned()
            } else {
                format!(
                    "関連ファイル {} · {issue}",
                    row.source.file_name().unwrap_or_default().to_string_lossy()
                )
            };
        }
    }
    for (row, owner) in plan.rows.iter_mut().zip(owners) {
        row.included &= rows[owner].outcome == Outcome::Ready;
    }
    let mut groups = [const { Vec::new() }; 4];
    for (index, row) in rows.iter().enumerate() {
        groups[row.outcome as usize].push(index);
    }
    Ok(Report {
        rows,
        groups,
        plan,
        rules,
    })
}

fn route(sample: &Sample, rules: &[CompiledRule]) -> (Outcome, String, Option<PathBuf>) {
    let mut selected = None;
    let mut conflict = false;
    let mut matches = Vec::new();
    let mut first_mismatch = None;
    for rule in rules {
        if let Some(failed) = rule.failures(sample).next() {
            first_mismatch.get_or_insert((rule.name.as_str(), failed));
            continue;
        }
        let destination = rule.destination();
        if let Some(previous) = selected {
            conflict |= previous != destination;
        }
        selected.get_or_insert(destination);
        matches.push(rule.name.as_str());
    }
    if conflict {
        return (
            Outcome::Conflict,
            format!("行き先が異なる複数のルールに一致 · {}", matches.join("、")),
            None,
        );
    }
    match selected {
        Some(Some(folder)) => (Outcome::Ready, matches.join("、"), Some(folder.to_owned())),
        Some(None) => (
            Outcome::Blocked,
            "一致したルールに移動先が設定されていません".to_owned(),
            None,
        ),
        None => {
            let reason = first_mismatch.map_or_else(
                || "有効なルールがありません".to_owned(),
                |(name, reason)| format!("{name} · {reason}"),
            );
            (Outcome::Excluded, reason, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_ops::{Options, Request, execute};

    fn sample(folder: &Path, name: &str, stars: u8) -> Sample {
        let path = folder.join(name);
        fs::write(&path, name.as_bytes()).unwrap();
        Sample::new(
            &Photo {
                name: name.to_owned(),
                search_name: name.to_lowercase(),
                raw: crate::catalog::is_raw(&path),
                video: crate::catalog::is_video(&path),
                pdf: crate::catalog::is_pdf(&path),
                hdr: crate::hdr::Format::for_path(&path),
                path: Arc::from(path),
                extra: None,
            },
            Some(&Marks {
                stars,
                ..Marks::default()
            }),
            true,
        )
    }

    #[test]
    fn preview_reports_conflicts_and_reasons_and_moves_only_ready_files_with_undo() {
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("見本");
        let original = work.path().join("原本保管");
        let screenshots = work.path().join("資料");
        let state = work.path().join("state");
        for folder in [&source, &original, &screenshots] {
            fs::create_dir(folder).unwrap();
        }
        let samples = vec![
            sample(&source, "優先.ARW", 5),
            sample(&source, "競合スクリーンショット.ARW", 5),
            sample(&source, "対象外.ARW", 3),
            sample(&source, "スクリーンショット.png", 0),
        ];
        fs::write(screenshots.join("スクリーンショット.png"), b"existing").unwrap();
        let mut settings = crate::settings::Settings::default();
        settings.sorting_rules = BTreeMap::from([
            (
                "5つ星のRAW".to_owned(),
                Rule {
                    folder: Some(original.clone()),
                    kind: Kind::Raw,
                    stars: 5,
                    ..Rule::default()
                },
            ),
            (
                "スクリーンショット".to_owned(),
                Rule {
                    folder: Some(screenshots.clone()),
                    filename: "スクリーンショット".to_owned(),
                    ..Rule::default()
                },
            ),
            (
                "同じ行き先".to_owned(),
                Rule {
                    folder: Some(original.clone()),
                    filename: "優先".to_owned(),
                    ..Rule::default()
                },
            ),
            (
                "無効なルール".to_owned(),
                Rule {
                    enabled: false,
                    folder: Some(screenshots.clone()),
                    ..Rule::default()
                },
            ),
        ]);
        settings.save(Some(&state)).unwrap();
        let saved = crate::settings::Settings::load(Some(&state));
        assert_eq!(saved.sorting_rules, settings.sorting_rules);
        let result = evaluate(samples, saved.sorting_rules, None, &|| true).unwrap();
        assert_eq!(result.groups.each_ref().map(Vec::len), [1, 1, 1, 1]);
        assert!(result.rows[0].detail.contains("同じ行き先"));
        assert!(result.rows[1].detail.contains("5つ星のRAW"));
        assert!(result.rows[1].detail.contains("スクリーンショット"));
        assert!(
            result
                .explain(2)
                .any(|(name, _, why)| name == "5つ星のRAW" && why.contains("星の評価"))
        );
        assert!(result.rows[3].detail.contains("同名ファイル"));
        assert!(source.join("優先.ARW").exists());
        assert!(!original.join("優先.ARW").exists());
        let plan = result.plan.plan().unwrap();
        let moved = execute(&state, Request::Apply(plan), Options::default());
        assert!(moved.error.is_none(), "{:?}", moved.error);
        assert_eq!(moved.changes.len(), 1);
        assert!(!source.join("優先.ARW").exists());
        assert_eq!(
            fs::read(original.join("優先.ARW")).unwrap(),
            "優先.ARW".as_bytes()
        );
        assert_eq!(
            fs::read(screenshots.join("スクリーンショット.png")).unwrap(),
            b"existing"
        );
        assert!(source.join("競合スクリーンショット.ARW").exists());
        assert!(source.join("対象外.ARW").exists());
        assert!(
            execute(&state, Request::Undo, Options::default())
                .error
                .is_none()
        );
        assert!(source.join("優先.ARW").exists());
        assert!(!original.join("優先.ARW").exists());
    }

    #[test]
    fn related_inputs_excluded_as_samples_cannot_be_moved_through_their_partner() {
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("source");
        let destination = work.path().join("destination");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        let raw = sample(&source, "pair.ARW", 5);
        let jpeg = sample(&source, "pair.JPG", 0);
        let rules = BTreeMap::from([(
            "Only RAW".to_owned(),
            Rule {
                folder: Some(destination),
                kind: Kind::Raw,
                ..Rule::default()
            },
        )]);
        let result = evaluate(vec![raw, jpeg], rules, Some("xmp"), &|| true).unwrap();
        assert_eq!(result.rows[0].outcome, Outcome::Blocked);
        assert_eq!(result.rows[1].outcome, Outcome::Excluded);
        assert!(result.rows[0].detail.contains("pair.JPG"));
        assert!(result.plan.plan().is_err());
    }
}
