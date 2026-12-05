use crate::{catalog, metadata, photos};
use eframe::egui::Context;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Logic {
    #[default]
    All,
    Any,
}

impl Logic {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "すべて一致",
            Self::Any => "いずれかに一致",
        }
    }

    fn evaluate<T>(
        self,
        entries: &[T],
        mut evaluate: impl FnMut(&T) -> Option<bool>,
    ) -> Option<bool> {
        let decisive = self == Self::Any;
        let mut unknown = false;
        for entry in entries {
            match evaluate(entry) {
                Some(found) if found == decisive => return Some(decisive),
                Some(_) => {}
                None => unknown = true,
            }
        }
        (!unknown).then_some(!decisive)
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Field {
    #[default]
    Name,
    Extension,
    Size,
    Width,
    Height,
    Modified,
    Exif,
    Iptc,
    Xmp,
    Tag,
}

impl Field {
    pub const ALL: [Self; 10] = [
        Self::Name,
        Self::Extension,
        Self::Size,
        Self::Width,
        Self::Height,
        Self::Modified,
        Self::Exif,
        Self::Iptc,
        Self::Xmp,
        Self::Tag,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "ファイル名",
            Self::Extension => "形式",
            Self::Size => "サイズ（KiB）",
            Self::Width => "横幅（px）",
            Self::Height => "高さ（px）",
            Self::Modified => "更新日時",
            Self::Exif => "EXIF",
            Self::Iptc => "IPTC",
            Self::Xmp => "XMP",
            Self::Tag => "すべてのタグ",
        }
    }

    pub fn tags(self) -> bool {
        matches!(self, Self::Exif | Self::Iptc | Self::Xmp | Self::Tag)
    }

    fn family(self) -> Option<&'static str> {
        match self {
            Self::Exif => Some("EXIF"),
            Self::Iptc => Some("IPTC"),
            Self::Xmp => Some("XMP"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Operator {
    #[default]
    Contains,
    Exact,
    AtLeast,
    AtMost,
    Present,
    Absent,
}

impl Operator {
    pub const ALL: [Self; 6] = [
        Self::Contains,
        Self::Exact,
        Self::AtLeast,
        Self::AtMost,
        Self::Present,
        Self::Absent,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Contains => "含む",
            Self::Exact => "完全一致",
            Self::AtLeast => "以上",
            Self::AtMost => "以下",
            Self::Present => "値がある",
            Self::Absent => "値がない",
        }
    }

    pub fn needs_value(self) -> bool {
        !matches!(self, Self::Present | Self::Absent)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Condition {
    pub field: Field,
    pub operator: Operator,
    pub tag: String,
    pub value: String,
}

impl Condition {
    fn accepts<'a>(&self, values: impl Iterator<Item = &'a str>) -> bool {
        let mut values = values.map(str::trim).filter(|value| !value.is_empty());
        match self.operator {
            Operator::Present => values.next().is_some(),
            Operator::Absent => values.next().is_none(),
            operator => values.any(|value| match operator {
                Operator::Contains => value.to_lowercase().contains(&self.value),
                Operator::Exact
                    if matches!(self.field, Field::Size | Field::Width | Field::Height) =>
                {
                    compare_values(value, &self.value, self.field)
                        .is_some_and(|order| order.is_eq())
                }
                Operator::Exact => value.to_lowercase() == self.value,
                Operator::AtLeast => compare_values(value, &self.value, self.field)
                    .is_some_and(|order| order.is_ge()),
                Operator::AtMost => compare_values(value, &self.value, self.field)
                    .is_some_and(|order| order.is_le()),
                _ => unreachable!(),
            }),
        }
    }
}

fn compare_values(left: &str, right: &str, field: Field) -> Option<std::cmp::Ordering> {
    fn number(text: &str) -> Option<f64> {
        let first = text.trim_start_matches("f/").split_whitespace().next()?;
        if let Some((numerator, denominator)) = first.split_once('/') {
            let denominator = denominator.parse::<f64>().ok()?;
            (denominator != 0.0).then_some(numerator.parse::<f64>().ok()? / denominator)
        } else {
            first.parse().ok()
        }
    }
    if let Some((left, right)) = number(left).zip(number(right)) {
        return left.partial_cmp(&right);
    }
    if matches!(field, Field::Size | Field::Width | Field::Height) {
        return None;
    }
    fn date_key(value: &str) -> String {
        let mut normalized = value.to_lowercase();
        if normalized.as_bytes().get(4) == Some(&b':')
            && normalized.as_bytes().get(7) == Some(&b':')
        {
            normalized.replace_range(4..5, "-");
            normalized.replace_range(7..8, "-");
        }
        normalized
    }
    Some(date_key(left).cmp(&date_key(right)))
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Group {
    pub logic: Logic,
    pub exclude: bool,
    pub conditions: Vec<Condition>,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            logic: Logic::All,
            exclude: false,
            conditions: vec![Condition::default()],
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Query {
    pub logic: Logic,
    pub groups: Vec<Group>,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            logic: Logic::All,
            groups: vec![Group::default()],
        }
    }
}

impl Query {
    pub fn valid(&self) -> bool {
        !self.groups.is_empty()
            && self.groups.iter().all(|group| {
                !group.conditions.is_empty()
                    && group.conditions.iter().all(|condition| {
                        !condition.operator.needs_value() || !condition.value.trim().is_empty()
                    })
            })
    }

    fn matching(&self, file: &mut FileInfo<'_>) -> bool {
        self.logic.evaluate(&self.groups, |group| {
            group
                .logic
                .evaluate(&group.conditions, |condition| file.check(condition))
                .map(|matched| matched != group.exclude)
        }) == Some(true)
    }

    fn normalize(&mut self) {
        for condition in self
            .groups
            .iter_mut()
            .flat_map(|group| &mut group.conditions)
        {
            condition.value = condition.value.trim().to_lowercase();
            condition.tag = condition.tag.trim().to_lowercase();
        }
    }
}

struct FileInfo<'a> {
    path: &'a Path,
    decoder: &'a photos::Decoder,
    sidecars: bool,
    stat: Option<Option<fs::Metadata>>,
    dimensions: Option<Option<(u32, u32)>>,
    metadata: Option<std::io::Result<metadata::Metadata>>,
    unread: bool,
}

impl FileInfo<'_> {
    fn check(&mut self, condition: &Condition) -> Option<bool> {
        let value = match condition.field {
            Field::Name => self
                .path
                .file_name()
                .map(|value| value.to_string_lossy().into_owned()),
            Field::Extension => self
                .path
                .extension()
                .map(|value| value.to_string_lossy().into_owned()),
            Field::Size | Field::Modified => {
                let attributes = self.stat.get_or_insert_with(|| self.path.metadata().ok());
                if attributes.is_none() {
                    self.unread = true;
                    return None;
                }
                attributes.as_ref().and_then(|attributes| {
                    if condition.field == Field::Size {
                        Some(format!("{}", attributes.len() as f64 / 1024.0))
                    } else {
                        photos::modified_label(attributes)
                    }
                })
            }
            Field::Width | Field::Height => self
                .dimensions
                .get_or_insert_with(|| self.decoder.dimensions(self.path))
                .map(|(width, height)| {
                    if condition.field == Field::Width {
                        width.to_string()
                    } else {
                        height.to_string()
                    }
                }),
            _ => {
                let read = self
                    .metadata
                    .get_or_insert_with(|| metadata::read(self.path, self.sidecars));
                let Ok(read) = read else {
                    self.unread = true;
                    return None;
                };
                let tags = read.tags.iter().filter(|tag| {
                    condition
                        .field
                        .family()
                        .is_none_or(|family| family == tag.family)
                        && (condition.tag.is_empty()
                            || tag.name.to_lowercase() == condition.tag
                            || tag.key.to_lowercase() == condition.tag
                            || tag.label().to_lowercase() == condition.tag)
                });
                return Some(condition.accepts(tags.map(|tag| tag.value.as_str())));
            }
        };
        Some(condition.accepts(value.as_deref().into_iter()))
    }
}

pub enum Source {
    Files(Vec<Arc<Path>>),
    Folder(PathBuf, bool),
    Catalog(crate::settings::CatalogRegistry),
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Scope {
    #[default]
    Visible,
    Folder,
    Descendants,
    Catalog,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Visible => "現在の一覧",
            Self::Folder => "指定フォルダ",
            Self::Descendants => "指定フォルダと配下",
            Self::Catalog => "登録カタログ",
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Preset {
    pub scope: Scope,
    pub query: Query,
}

#[derive(Default)]
pub struct Progress {
    pub checked: usize,
    pub unread: usize,
    pub matched: Vec<Arc<Path>>,
    pub finished: bool,
    pub error: Option<String>,
}

pub struct Search {
    cancel: Arc<AtomicBool>,
    pub events: Receiver<Progress>,
}

#[derive(Clone, Copy)]
pub struct Options {
    pub sidecars: bool,
    pub hidden: bool,
    pub raw: bool,
    pub video: bool,
}

impl Search {
    pub fn start(source: Source, mut query: Query, options: Options, ctx: Context) -> Self {
        query.normalize();
        let (send, events) = mpsc::sync_channel(4);
        let cancel = Arc::new(AtomicBool::new(false));
        let running = Arc::clone(&cancel);
        std::thread::spawn(move || run(source, &query, options, &ctx, &running, &send));
        Self { cancel, events }
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn run(
    source: Source,
    query: &Query,
    options: Options,
    ctx: &Context,
    cancel: &AtomicBool,
    sender: &SyncSender<Progress>,
) {
    let decoder = photos::Decoder::new();
    let mut progress = Progress::default();
    let mut last = Instant::now();
    let mut evaluate = |path: Arc<Path>| {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let mut file = FileInfo {
            path: &path,
            decoder: &decoder,
            sidecars: options.sidecars,
            stat: None,
            dimensions: None,
            metadata: None,
            unread: false,
        };
        let matched = query.matching(&mut file);
        progress.checked += 1;
        progress.unread += usize::from(file.unread);
        if matched {
            progress.matched.push(path);
        }
        if last.elapsed() >= Duration::from_millis(60) || progress.matched.len() >= 192 {
            let event = Progress {
                checked: progress.checked,
                unread: progress.unread,
                matched: std::mem::take(&mut progress.matched),
                ..Progress::default()
            };
            if sender.send(event).is_err() {
                return false;
            }
            ctx.request_repaint();
            last = Instant::now();
        }
        true
    };
    let mut scan_skipped = 0;
    let mut error = None;
    match source {
        Source::Files(paths) => {
            for path in paths {
                if !evaluate(path) {
                    return;
                }
            }
        }
        source => {
            let scanner = catalog::Scanner::new();
            let scan = match source {
                Source::Folder(path, recursive) => scanner.open(
                    path,
                    recursive,
                    options.hidden,
                    None,
                    Default::default(),
                    ctx.clone(),
                ),
                Source::Catalog(registry) => {
                    scanner.open_catalog(registry, options.hidden, Default::default(), ctx.clone())
                }
                Source::Files(_) => unreachable!(),
            };
            while !cancel.load(Ordering::Relaxed) {
                match scan.recv_timeout(Duration::from_millis(100)) {
                    Ok(catalog::Change::Batch(photos)) => {
                        for photo in photos {
                            if (options.raw || !photo.raw)
                                && (options.video || !photo.video)
                                && !evaluate(photo.path)
                            {
                                return;
                            }
                        }
                    }
                    Ok(catalog::Change::Skipped(count)) => scan_skipped = count,
                    Ok(catalog::Change::Sorted(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        break;
                    }
                    Ok(catalog::Change::Failed(problem)) => {
                        error = Some(problem.to_string());
                        break;
                    }
                    Ok(catalog::Change::Subfolders(_)) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }
    if !cancel.load(Ordering::Relaxed) {
        progress.finished = true;
        progress.error = error;
        progress.unread += scan_skipped;
        let _ = sender.send(progress);
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_file_properties_with_groups_and_exclusion() {
        let temp = tempfile::tempdir().unwrap();
        let keep = temp.path().join("採用 winter.PNG");
        let reject = temp.path().join("下書き winter.PNG");
        let narrow = temp.path().join("採用 summer.PNG");
        for (path, width) in [(&keep, 120), (&reject, 120), (&narrow, 32)] {
            image::RgbaImage::new(width, 60).save(path).unwrap();
        }
        let query = Query {
            logic: Logic::All,
            groups: vec![
                Group {
                    logic: Logic::Any,
                    exclude: false,
                    conditions: vec![
                        Condition {
                            field: Field::Width,
                            operator: Operator::AtLeast,
                            value: "100".into(),
                            ..Condition::default()
                        },
                        Condition {
                            field: Field::Name,
                            operator: Operator::Contains,
                            value: "指定".into(),
                            ..Condition::default()
                        },
                    ],
                },
                Group {
                    logic: Logic::All,
                    exclude: true,
                    conditions: vec![Condition {
                        field: Field::Name,
                        operator: Operator::Contains,
                        value: "下書き".into(),
                        ..Condition::default()
                    }],
                },
            ],
        };
        let options = Options {
            sidecars: false,
            hidden: true,
            raw: true,
            video: true,
        };
        let task = Search::start(
            Source::Folder(temp.path().to_owned(), false),
            query,
            options,
            Context::default(),
        );
        let mut hits = Vec::new();
        loop {
            let event = task.events.recv_timeout(Duration::from_secs(5)).unwrap();
            hits.extend(event.matched.into_iter().map(|path| path.to_path_buf()));
            if event.finished {
                assert_eq!(event.checked, 3);
                break;
            }
        }
        assert_eq!(hits, [keep]);
        assert!(
            compare_values("1/250 s", "1/60", Field::Exif)
                .unwrap()
                .is_lt()
        );
        assert!(
            compare_values("2026:12:01 13:10:00", "2026-12-01", Field::Exif)
                .unwrap()
                .is_gt()
        );
    }
}
