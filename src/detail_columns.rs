use std::borrow::Cow;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::settings::Feature;

pub(crate) const MAX_COLUMNS: usize = 32;

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum Column {
    Format,
    Size,
    Modified,
    Created,
    Dimensions,
    Tag { name: TagName, heading: String },
}

pub(crate) const FILE_COLUMNS: &[Column] = &[
    Column::Format,
    Column::Size,
    Column::Modified,
    Column::Created,
    Column::Dimensions,
];

pub(crate) const COMMON_TAGS: &[(&str, &str)] = &[
    ("EXIF:DateTimeOriginal", "撮影日時"),
    ("EXIF:Make", "メーカー"),
    ("EXIF:Model", "カメラ"),
    ("LensModel", "レンズ"),
    ("EXIF:ISO", "ISO感度"),
    ("EXIF:ExposureTime", "露出時間"),
    ("EXIF:FNumber", "絞り"),
    ("EXIF:FocalLength", "焦点距離"),
    ("Duration", "再生時間"),
];

pub(crate) fn default_columns() -> Vec<Column> {
    vec![
        Column::Format,
        Column::Size,
        Column::Modified,
        Column::Dimensions,
    ]
}

impl Column {
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Format => "形式",
            Self::Size => "サイズ",
            Self::Modified => "更新日時",
            Self::Created => "作成日時",
            Self::Dimensions => "寸法",
            Self::Tag { heading, .. } => heading,
        }
    }

    pub(crate) fn feature(&self) -> Option<Feature> {
        Some(match self {
            Self::Format => Feature::DetailFormat,
            Self::Size => Feature::DetailSize,
            Self::Modified => Feature::DetailDate,
            Self::Dimensions => Feature::DetailDimensions,
            Self::Created | Self::Tag { .. } => return None,
        })
    }

    pub(crate) fn uses_file_properties(&self) -> bool {
        matches!(
            self,
            Self::Size | Self::Modified | Self::Created | Self::Dimensions
        )
    }

    pub(crate) fn width(&self) -> f32 {
        match self {
            Self::Format => 56.0,
            Self::Size => 84.0,
            Self::Modified | Self::Created => 138.0,
            Self::Dimensions => 112.0,
            Self::Tag { name, .. } if name.matches_name("ISO") => 82.0,
            Self::Tag { .. } => 152.0,
        }
    }

    pub(crate) fn same_field(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Tag { name, .. }, Self::Tag { name: other, .. }) => name == other,
            _ => self == other,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct TagName(String);

impl TagName {
    pub(crate) fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        let (group, name) = input.split_once(':').unwrap_or(("All", input));
        let valid = |part: &str| {
            part.len() <= 64
                && part
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        };
        if !valid(group) || !valid(name) || name.eq_ignore_ascii_case("All") {
            return None;
        }
        // Always pass a qualified tag selector, including for unqualified UI input.
        Some(Self(format!(
            "{}:{}",
            group.to_ascii_lowercase(),
            name.to_ascii_lowercase()
        )))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    fn matches_name(&self, name: &str) -> bool {
        self.parts().1.eq_ignore_ascii_case(name)
    }

    fn parts(&self) -> (&str, &str) {
        self.0.split_once(':').expect("qualified tag name")
    }

    fn value(&self, record: &Map<String, Value>) -> Option<String> {
        let (group, name) = self.parts();
        record
            .iter()
            .filter_map(|(key, value)| {
                let (families, tag) = key.rsplit_once(':')?;
                let belongs = families
                    .split(':')
                    .any(|family| family.eq_ignore_ascii_case(group));
                if !tag.eq_ignore_ascii_case(name) || (group != "all" && !belongs) {
                    return None;
                }
                let text = crate::metadata::value_text(value)?;
                (!text.trim().is_empty()).then_some((!families.starts_with("EXIF:"), text))
            })
            .min_by_key(|(not_exif, _)| *not_exif)
            .map(|(_, value)| value)
    }
}

impl<'de> Deserialize<'de> for TagName {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = Cow::<str>::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("invalid ExifTool column tag"))
    }
}

pub(crate) fn read_tags(
    program: &Path,
    paths: &[PathBuf],
    tags: &[TagName],
) -> io::Result<Vec<Vec<Option<String>>>> {
    if tags.is_empty() || paths.is_empty() {
        return Ok(vec![vec![]; paths.len()]);
    }
    let selectors: Vec<_> = tags
        .iter()
        .map(|tag| format!("-{}", tag.as_str()))
        .collect();
    let selectors: Vec<_> = selectors.iter().map(String::as_str).collect();
    let bytes = crate::metadata::run_tool(program, paths, &selectors)?;
    let records: Vec<Map<String, Value>> = serde_json::from_slice(&bytes)?;
    let records: HashMap<_, _> = records
        .iter()
        .filter_map(|record| {
            Some((
                crate::metadata::source_path(record.get("SourceFile")?.as_str()?),
                record,
            ))
        })
        .collect();
    Ok(paths
        .iter()
        .map(|path| {
            let record = records.get(&crate::metadata::source_path(&path.to_string_lossy()));
            tags.iter()
                .map(|tag| record.and_then(|record| tag.value(record)))
                .collect()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualified_columns_validate_names_and_presets_round_trip_in_order() {
        for invalid in [
            "-o",
            "-execute",
            "Exif:all",
            "EXIF:*",
            "EXIF:Model\n-execute",
            "EXIF:--Model",
            "All:EXIF:Model",
        ] {
            assert!(TagName::parse(invalid).is_none(), "{invalid}");
        }
        let temp = tempfile::tempdir().unwrap();
        let mut settings = crate::settings::Settings::load(Some(temp.path()));
        assert_eq!(settings.detail_columns, default_columns());
        let columns = vec![
            Column::Tag {
                name: TagName::parse("XMP-dc:Title").unwrap(),
                heading: "タイトル".into(),
            },
            Column::Created,
            Column::Size,
        ];
        settings.detail_columns.clone_from(&columns);
        settings
            .detail_column_presets
            .insert("撮影情報".into(), columns.clone());
        settings.save(Some(temp.path())).unwrap();
        let restored = crate::settings::Settings::load(Some(temp.path()));
        assert_eq!(restored.detail_columns, columns);
        assert_eq!(restored.detail_column_presets["撮影情報"], columns);
    }

    #[cfg(windows)]
    #[test]
    fn windows_batch_reads_explicit_and_unqualified_tags_from_real_camera_file() {
        let (Some(program), Some(photo)) = (
            std::env::var_os("XYVIEW_TEST_EXIFTOOL"),
            std::env::var_os("XYVIEW_TEST_EXIF_IMAGE"),
        ) else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let empty = temp.path().join("メタデータなし.png");
        image::RgbaImage::new(4, 4).save(&empty).unwrap();
        let tags = ["EXIF:Model", "Model", "ISO", "XMP-dc:Title"]
            .map(|input| TagName::parse(input).unwrap());
        let cells = read_tags(Path::new(&program), &[PathBuf::from(photo), empty], &tags).unwrap();
        assert_eq!(cells[0][0].as_deref(), Some("ILCE-7M3"));
        assert_eq!(cells[0][0], cells[0][1]);
        assert!(cells[0][2].is_some());
        assert!(cells[1].iter().all(Option::is_none));
    }
}
