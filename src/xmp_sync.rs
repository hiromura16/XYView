use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::metadata::{self, source_path};
use crate::metadata_write::{self, Target};
use crate::settings::{Marks, normalize_category};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Source {
    #[default]
    PreferSidecar,
    Sidecar,
    Embedded,
}

impl Source {
    pub const ALL: [Self; 3] = [Self::PreferSidecar, Self::Sidecar, Self::Embedded];

    pub fn label(self) -> &'static str {
        match self {
            Self::PreferSidecar => "関連XMPを優先",
            Self::Sidecar => "関連XMP",
            Self::Embedded => "画像内のXMP",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Destination {
    #[default]
    Sidecar,
    Embedded,
}

impl Destination {
    pub const ALL: [Self; 2] = [Self::Sidecar, Self::Embedded];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sidecar => "関連XMP",
            Self::Embedded => "画像内のXMP",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Options {
    pub source: Source,
    pub destination: Destination,
    pub rating: bool,
    pub label: bool,
    pub categories: bool,
    pub read_flat: bool,
    pub write_flat: bool,
    pub merge_categories: bool,
    pub clear_missing: bool,
    pub labels: [String; 5],
    pub auto_import: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            source: Source::default(),
            destination: Destination::default(),
            rating: true,
            label: true,
            categories: true,
            read_flat: true,
            write_flat: true,
            merge_categories: true,
            clear_missing: false,
            labels: ["Red", "Yellow", "Green", "Blue", "Purple"].map(str::to_owned),
            auto_import: false,
        }
    }
}

impl Options {
    pub fn has_fields(&self) -> bool {
        self.rating || self.label || self.categories
    }

    pub fn valid_labels(&self) -> bool {
        !self.label
            || (self.labels.iter().all(|label| !label.trim().is_empty())
                && self
                    .labels
                    .iter()
                    .map(|label| label.trim().to_lowercase())
                    .collect::<BTreeSet<_>>()
                    .len()
                    == self.labels.len())
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Values {
    pub stars: u8,
    pub color: u8,
    pub categories: BTreeSet<String>,
}

impl Values {
    pub fn snapshot(marks: Option<&Marks>) -> Self {
        marks.map_or_else(Self::default, |marks| Self {
            stars: marks.stars,
            color: marks.color,
            categories: marks.categories.clone(),
        })
    }

    pub fn apply(self, marks: &mut Marks) {
        marks.stars = self.stars;
        marks.color = self.color;
        marks.categories = self.categories;
    }

    pub fn matches(&self, marks: Option<&Marks>) -> bool {
        marks.map_or_else(
            || self.stars == 0 && self.color == 0 && self.categories.is_empty(),
            |marks| {
                self.stars == marks.stars
                    && self.color == marks.color
                    && self.categories == marks.categories
            },
        )
    }
}

pub(crate) struct Sample {
    pub photo: Arc<Path>,
    pub values: Values,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tag {
    Rating,
    Label,
    Hierarchy,
    Flat,
}

impl Tag {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rating => "XMP-xmp:Rating",
            Self::Label => "XMP-xmp:Label",
            Self::Hierarchy => "XMP-lr:HierarchicalSubject",
            Self::Flat => "XMP-dc:Subject",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rating => "星",
            Self::Label => "色ラベル",
            Self::Hierarchy => "階層キーワード",
            Self::Flat => "キーワード",
        }
    }
}

pub(crate) struct Edit {
    pub tag: Tag,
    pub values: Vec<String>,
}

#[derive(Default)]
struct Packet {
    rating: Option<String>,
    label: Option<String>,
    hierarchical: Option<Vec<String>>,
    flat: Option<Vec<String>>,
}

impl Packet {
    fn parse(record: &Map<String, Value>) -> Result<Self, String> {
        if let Some(error) = record.iter().find_map(|(key, value)| {
            (key == "Error" || key.ends_with(":Error"))
                .then(|| metadata::value_text(value))
                .flatten()
        }) {
            return Err(error);
        }
        let data = |tag: Tag| {
            record
                .iter()
                .find(|(key, _)| {
                    key.as_str() == tag.name() || key.strip_prefix("XMP:") == Some(tag.name())
                })
                .map(|(_, value)| value)
        };
        let strings = |tag| -> Result<Option<Vec<String>>, String> {
            let Some(value) = data(tag) else {
                return Ok(None);
            };
            let values = match value {
                Value::Array(values) => {
                    values.iter().map(Value::as_str).collect::<Option<Vec<_>>>()
                }
                single => single.as_str().map(|text| vec![text]),
            }
            .ok_or_else(|| "XMPの値を読めません".to_owned())?;
            Ok(Some(values.into_iter().map(str::to_owned).collect()))
        };
        let scalar = |tag| -> Result<Option<String>, String> {
            match strings(tag)? {
                Some(mut values) if values.len() == 1 => Ok(values.pop()),
                Some(_) => Err("XMPの値を一つに絞れません".to_owned()),
                None => Ok(None),
            }
        };
        Ok(Self {
            rating: scalar(Tag::Rating)?,
            label: scalar(Tag::Label)?,
            hierarchical: strings(Tag::Hierarchy)?,
            flat: strings(Tag::Flat)?,
        })
    }
}

pub(crate) enum Change {
    Import { before: Values, after: Values },
    Export { target: Target, edits: Vec<Edit> },
}

pub(crate) struct Row {
    pub photo: Arc<Path>,
    pub path: Option<PathBuf>,
    pub change: Option<Change>,
    pub note: Option<String>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Direction {
    Import,
    Export,
}

pub(crate) struct Report {
    pub direction: Direction,
    pub rows: Vec<Row>,
    pub ready: usize,
    pub warnings: usize,
    pub visible_changes: Vec<usize>,
}

fn xmp_path(path: &Path, source: Source) -> io::Result<Option<PathBuf>> {
    match source {
        Source::Embedded => Ok(Some(std::path::absolute(path)?)),
        Source::Sidecar | Source::PreferSidecar => {
            let target = metadata_write::catalog_target(path, true)?;
            if !target.creates_sidecar() {
                Ok(Some(target.path))
            } else if source == Source::PreferSidecar {
                Ok(Some(std::path::absolute(path)?))
            } else {
                Ok(None)
            }
        }
    }
}

fn read_packets(
    program: &Path,
    paths: &[PathBuf],
    wanted: &dyn Fn() -> bool,
) -> io::Result<HashMap<String, Result<Packet, String>>> {
    let tags = [
        "-api",
        "StructFormat=JSONQ",
        "-XMP-xmp:Rating",
        "-XMP-xmp:Label",
        "-XMP-lr:HierarchicalSubject",
        "-XMP-dc:Subject",
        "-Error",
    ];
    let bytes = metadata::run_tool_inner(program, paths, &tags, Some(wanted))?;
    let records: Vec<Map<String, Value>> = serde_json::from_slice(&bytes)?;
    Ok(records
        .iter()
        .filter_map(|record| {
            Some((
                source_path(record.get("SourceFile")?.as_str()?),
                Packet::parse(record),
            ))
        })
        .collect())
}

struct Pending {
    sample: Sample,
    path: Option<PathBuf>,
    target: Option<Target>,
    note: Option<String>,
}

pub(crate) fn prepare(
    program: &Path,
    samples: Vec<Sample>,
    direction: Direction,
    options: &Options,
    wanted: &dyn Fn() -> bool,
) -> io::Result<Report> {
    let interrupted = || io::Error::from(io::ErrorKind::Interrupted);
    let mut pending = Vec::with_capacity(samples.len());
    let mut targets = BTreeMap::new();
    for sample in samples {
        if !wanted() {
            return Err(interrupted());
        }
        let (path, target, note) = match direction {
            Direction::Import => match xmp_path(&sample.photo, options.source) {
                Ok(Some(path)) => (Some(path), None, None),
                Ok(None) => (None, None, Some("関連XMPが見つかりません".to_owned())),
                Err(error) => (None, None, Some(error.to_string())),
            },
            Direction::Export => match metadata_write::catalog_target(
                &sample.photo,
                options.destination == Destination::Sidecar,
            ) {
                Ok(target) => {
                    *targets.entry(path_key(&target.path)).or_insert(0usize) += 1;
                    (Some(target.path.clone()), Some(target), None)
                }
                Err(error) => (None, None, Some(error.to_string())),
            },
        };
        pending.push(Pending {
            sample,
            path,
            target,
            note,
        });
    }

    let mut rows = Vec::with_capacity(pending.len());
    for batch in pending.chunks_mut(96) {
        if !wanted() {
            return Err(interrupted());
        }
        let paths: Vec<_> = batch
            .iter()
            .filter_map(|item| {
                let path = item.path.as_ref()?;
                let readable = item
                    .target
                    .as_ref()
                    .is_none_or(|target| !target.creates_sidecar());
                readable.then(|| path.clone())
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let packets = if paths.is_empty() {
            Ok(HashMap::new())
        } else {
            read_packets(program, &paths, wanted)
        };
        for item in batch {
            if !wanted() {
                return Err(interrupted());
            }
            let sample = std::mem::take(&mut item.sample.values);
            let path = item.path.take();
            let target = item.target.take();
            let (change, note) = if let Some(path) = &path {
                if targets.get(&path_key(path)).is_some_and(|&count| count > 1) {
                    (
                        None,
                        Some("複数の写真が同じ関連XMPを使用しています".to_owned()),
                    )
                } else if target.as_ref().is_some_and(Target::creates_sidecar) {
                    changes(direction, sample, target, &Packet::default(), options)
                } else {
                    match &packets {
                        Ok(packets) => match packets.get(&path_key(path)) {
                            Some(Ok(packet)) => changes(direction, sample, target, packet, options),
                            Some(Err(error)) => (None, Some(error.clone())),
                            None => (None, Some("XMPの読み取り結果がありません".to_owned())),
                        },
                        Err(error) => (None, Some(error.to_string())),
                    }
                }
            } else {
                (None, item.note.take())
            };
            rows.push(Row {
                photo: Arc::clone(&item.sample.photo),
                path,
                change,
                note,
            });
        }
    }
    let ready = rows.iter().filter(|row| row.change.is_some()).count();
    let warnings = rows.iter().filter(|row| row.note.is_some()).count();
    let visible_changes = rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| (row.change.is_some() || row.note.is_some()).then_some(index))
        .collect();
    Ok(Report {
        direction,
        rows,
        ready,
        warnings,
        visible_changes,
    })
}

fn path_key(path: &Path) -> String {
    source_path(&path.to_string_lossy())
}

fn changes(
    direction: Direction,
    values: Values,
    target: Option<Target>,
    packet: &Packet,
    options: &Options,
) -> (Option<Change>, Option<String>) {
    match direction {
        Direction::Import => {
            let (after, note) = read_values(&values, packet, options);
            (
                (after != values).then(|| Change::Import {
                    before: values,
                    after,
                }),
                note,
            )
        }
        Direction::Export => {
            let (edits, note) = write_values(&values, packet, options);
            (
                target
                    .filter(|_| !edits.is_empty())
                    .map(|target| Change::Export { target, edits }),
                note,
            )
        }
    }
}

fn read_values(before: &Values, packet: &Packet, options: &Options) -> (Values, Option<String>) {
    let mut after = before.clone();
    let mut notes = Vec::new();
    if options.rating {
        match &packet.rating {
            Some(text) => match rating(text) {
                Some(value) => after.stars = value,
                None => notes.push("対応していない星の値があります"),
            },
            None if options.clear_missing => after.stars = 0,
            None => {}
        }
    }
    if options.label {
        match packet.label.as_deref().map(str::trim) {
            Some("") => after.color = 0,
            Some(label) => {
                let name = label.to_lowercase();
                if let Some(color) = options
                    .labels
                    .iter()
                    .position(|label| label.trim().to_lowercase() == name)
                {
                    after.color = color as u8 + 1;
                } else {
                    notes.push("未登録の色ラベルがあります");
                }
            }
            None if options.clear_missing => after.color = 0,
            None => {}
        }
    }
    if options.categories {
        let imported = packet
            .hierarchical
            .as_ref()
            .or(packet.flat.as_ref().filter(|_| options.read_flat));
        if let Some(list) = imported {
            if !options.merge_categories {
                after.categories.clear();
            }
            after.categories.extend(
                list.iter()
                    .map(|entry| normalize_category(&entry.replace('|', "/")))
                    .filter(|name| !name.is_empty()),
            );
        } else if options.clear_missing {
            after.categories.clear();
        }
    }
    (after, (!notes.is_empty()).then(|| notes.join("・")))
}

fn rating(text: &str) -> Option<u8> {
    let value = text.parse::<f64>().ok()?;
    ((0.0..=5.0).contains(&value) && value.fract() == 0.0).then_some(value as u8)
}

fn write_values(
    values: &Values,
    packet: &Packet,
    options: &Options,
) -> (Vec<Edit>, Option<String>) {
    let mut edits = Vec::new();
    let mut note = None;
    if options.rating && packet.rating.as_deref().and_then(rating).unwrap_or(0) != values.stars {
        edits.push(Edit {
            tag: Tag::Rating,
            values: vec![values.stars.to_string()],
        });
    }
    if options.label {
        let label = values
            .color
            .checked_sub(1)
            .and_then(|index| options.labels.get(index as usize))
            .map_or("", |label| label.trim());
        if label != packet.label.as_deref().unwrap_or_default() {
            edits.push(Edit {
                tag: Tag::Label,
                values: vec![label.to_owned()],
            });
        }
    }
    if options.categories {
        if values
            .categories
            .iter()
            .any(|path| path.contains(['|', '\0']))
        {
            note = Some("名前に | を含むカテゴリはXMPの階層へ変換できません".to_owned());
        } else {
            let hierarchy: Vec<_> = values
                .categories
                .iter()
                .map(|category| category.replace('/', "|"))
                .collect();
            let existing = packet.hierarchical.as_deref().unwrap_or_default();
            let existing_set: BTreeSet<_> = existing.iter().collect();
            if existing_set != hierarchy.iter().collect() {
                edits.push(Edit {
                    tag: Tag::Hierarchy,
                    values: hierarchy,
                });
            }
            if options.write_flat {
                let old_leaves: BTreeSet<_> = existing.iter().map(|name| leaf(name, '|')).collect();
                let existing = packet.flat.as_deref().unwrap_or_default();
                let mut seen = BTreeSet::new();
                let flat: Vec<_> = existing
                    .iter()
                    .map(String::as_str)
                    .filter(|word| !old_leaves.contains(word))
                    .chain(values.categories.iter().map(|path| leaf(path, '/')))
                    .filter(|word| seen.insert(*word))
                    .map(str::to_owned)
                    .collect();
                if flat.as_slice() != existing {
                    edits.push(Edit {
                        tag: Tag::Flat,
                        values: flat,
                    });
                }
            }
        }
    }
    (edits, note)
}

fn leaf(name: &str, separator: char) -> &str {
    name.rsplit(separator).next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(path: &Path, stars: u8, color: u8, categories: &[&str]) -> Sample {
        Sample {
            photo: Arc::from(path),
            values: Values {
                stars,
                color,
                categories: categories.iter().map(|&name| name.to_owned()).collect(),
            },
        }
    }

    #[test]
    fn synchronizes_hierarchy_stars_labels_and_preserves_unrelated_jpeg_metadata() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let folder = tempfile::tempdir().unwrap();
        let image = folder.path().join("東京の 写真.jpg");
        image::RgbImage::new(12, 14).save(&image).unwrap();
        let seed = metadata_write::catalog_target(&image, false).unwrap();
        metadata_write::write_catalog_xmp(
            program,
            &seed,
            &[
                Edit {
                    tag: Tag::Hierarchy,
                    values: vec!["旧|消す".into()],
                },
                Edit {
                    tag: Tag::Flat,
                    values: vec!["外部キーワード".into(), "消す".into()],
                },
            ],
        )
        .unwrap();
        let options = Options {
            destination: Destination::Embedded,
            source: Source::Embedded,
            ..Options::default()
        };
        let report = prepare(
            program,
            vec![sample(&image, 5, 2, &["旅行/東京/夜景", "作品/雨"])],
            Direction::Export,
            &options,
            &|| true,
        )
        .unwrap();
        assert_eq!(report.ready, 1, "{:?}", report.rows[0].note);
        let Some(Change::Export { target, edits }) = &report.rows[0].change else {
            panic!("expected a writable catalog preview")
        };
        metadata_write::write_catalog_xmp(program, target, edits).unwrap();
        let packets = read_packets(program, std::slice::from_ref(&image), &|| true).unwrap();
        let packet = packets[&path_key(&image)].as_ref().unwrap();
        assert_eq!(packet.rating.as_deref(), Some("5"));
        assert_eq!(packet.label.as_deref(), Some("Yellow"));
        assert_eq!(
            packet.hierarchical.as_deref().unwrap(),
            ["作品|雨", "旅行|東京|夜景"]
        );
        assert_eq!(
            packet.flat.as_deref().unwrap(),
            ["外部キーワード", "雨", "夜景"]
        );
        let imported = prepare(
            program,
            vec![sample(&image, 0, 0, &[])],
            Direction::Import,
            &options,
            &|| true,
        )
        .unwrap();
        let Some(Change::Import { after, .. }) = &imported.rows[0].change else {
            panic!("the written XMP should be readable")
        };
        assert_eq!(
            *after,
            sample(&image, 5, 2, &["旅行/東京/夜景", "作品/雨"]).values
        );
        assert_eq!(
            xmp_sync_unchanged(program, &image, after.clone(), &options),
            0
        );
    }

    fn xmp_sync_unchanged(
        program: &Path,
        image: &Path,
        values: Values,
        options: &Options,
    ) -> usize {
        prepare(
            program,
            vec![Sample {
                photo: Arc::from(image),
                values,
            }],
            Direction::Export,
            options,
            &|| true,
        )
        .unwrap()
        .ready
    }

    #[test]
    fn uses_a_standard_raw_sidecar_and_rejects_shared_batch_targets() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let folder = tempfile::tempdir().unwrap();
        let original = folder.path().join("RAW 原本.ARW");
        if let Some(fixtures) = std::env::var_os("XYVIEW_RAW_TEST_DIR") {
            std::fs::copy(Path::new(&fixtures).join("Sony-a7III.ARW"), &original).unwrap();
        } else {
            std::fs::write(&original, b"raw bytes").unwrap();
        }
        let original_bytes = std::fs::read(&original).unwrap();
        let options = Options::default();
        let report = prepare(
            program,
            vec![sample(&original, 3, 4, &["取材/都市"])],
            Direction::Export,
            &options,
            &|| true,
        )
        .unwrap();
        let Some(Change::Export { target, edits }) = &report.rows[0].change else {
            panic!("the sidecar should be created")
        };
        assert_eq!(target.path, original.with_extension("xmp"));
        metadata_write::write_catalog_xmp(program, target, edits).unwrap();
        assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
        let imported = prepare(
            program,
            vec![sample(&original, 2, 0, &["既存"])],
            Direction::Import,
            &options,
            &|| true,
        )
        .unwrap();
        let Some(Change::Import { after, .. }) = &imported.rows[0].change else {
            panic!("the sidecar should be read")
        };
        assert_eq!(
            *after,
            sample(&original, 3, 4, &["取材/都市", "既存"]).values
        );
        let jpeg = original.with_extension("jpg");
        image::RgbImage::new(12, 14).save(&jpeg).unwrap();
        let conflict = prepare(
            program,
            vec![sample(&original, 4, 0, &[]), sample(&jpeg, 1, 0, &[])],
            Direction::Export,
            &options,
            &|| true,
        )
        .unwrap();
        assert_eq!(conflict.ready, 0);
        assert_eq!(conflict.warnings, 2);
        assert!(conflict.rows.iter().all(|row| {
            row.note
                .as_deref()
                .is_some_and(|note| note.contains("同じ関連XMP"))
        }));
    }

    #[test]
    fn unknown_values_preserve_catalog_marks_and_empty_fields_require_opt_in() {
        let before = Values {
            stars: 4,
            color: 3,
            categories: BTreeSet::from(["保持/分類".to_owned()]),
        };
        let packet = Packet {
            rating: Some("-1".to_owned()),
            label: Some("Custom foreign label".to_owned()),
            ..Packet::default()
        };
        let (after, note) = read_values(&before, &packet, &Options::default());
        assert_eq!(after, before);
        assert!(note.unwrap().contains("未登録"));
        let (cleared, _) = read_values(
            &before,
            &Packet::default(),
            &Options {
                clear_missing: true,
                ..Options::default()
            },
        );
        assert_eq!(cleared, Values::default());
        let mut marks = Marks {
            checked: true,
            note: "メモ".to_owned(),
            review: Some(crate::settings::ReviewMark::Keep),
            ..Marks::default()
        };
        before.apply(&mut marks);
        assert!(marks.checked && marks.review.is_some());
        assert_eq!(marks.note, "メモ");
    }
}
