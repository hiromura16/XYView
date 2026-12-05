use crate::metadata;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const SIDECAR_STAGE: &str = "output.xmp";

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Storage {
    #[default]
    Sidecar,
    Xmp,
    Iptc,
    Exif,
    FolderDescription,
    JpegComment,
    RemoveGroups,
}

impl Storage {
    pub const ALL: [Self; 7] = [
        Self::Sidecar,
        Self::Xmp,
        Self::Iptc,
        Self::Exif,
        Self::FolderDescription,
        Self::JpegComment,
        Self::RemoveGroups,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sidecar => "関連XMPファイル",
            Self::Xmp => "画像内のXMP",
            Self::Iptc => "画像内のIPTC",
            Self::Exif => "画像内のEXIF",
            Self::FolderDescription => "フォルダのコメント（descript.ion）",
            Self::JpegComment => "JPEG内のコメント",
            Self::RemoveGroups => "画像内の情報をまとめて削除",
        }
    }

    pub(crate) fn supports(self, path: &Path) -> bool {
        if matches!(self, Self::Sidecar | Self::FolderDescription) {
            return crate::catalog::supported(path);
        }
        let extension = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if self == Self::JpegComment {
            return matches!(extension.as_str(), "jpg" | "jpeg" | "jpe" | "jfif");
        }
        if self == Self::RemoveGroups {
            return matches!(
                extension.as_str(),
                "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "webp" | "tif" | "tiff"
            );
        }
        matches!(extension.as_str(), "jpg" | "jpeg" | "tif" | "tiff")
            || self == Self::Xmp && matches!(extension.as_str(), "png" | "webp")
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum Field {
    Title,
    Description,
    Creator,
    Copyright,
    Keywords,
    Taken,
    Latitude,
    Longitude,
}

impl Field {
    pub const ALL: [Self; 8] = [
        Self::Title,
        Self::Description,
        Self::Creator,
        Self::Copyright,
        Self::Keywords,
        Self::Taken,
        Self::Latitude,
        Self::Longitude,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Title => "タイトル",
            Self::Description => "説明",
            Self::Creator => "作成者",
            Self::Copyright => "著作権",
            Self::Keywords => "キーワード",
            Self::Taken => "撮影日時",
            Self::Latitude => "緯度",
            Self::Longitude => "経度",
        }
    }

    pub fn tag(self, storage: Storage) -> Option<&'static str> {
        let key = match (storage, self) {
            (Storage::Sidecar | Storage::Xmp, Self::Title) => "XMP-dc:Title",
            (Storage::Sidecar | Storage::Xmp, Self::Description) => "XMP-dc:Description",
            (Storage::Sidecar | Storage::Xmp, Self::Creator) => "XMP-dc:Creator",
            (Storage::Sidecar | Storage::Xmp, Self::Copyright) => "XMP-dc:Rights",
            (Storage::Sidecar | Storage::Xmp, Self::Keywords) => "XMP-dc:Subject",
            (Storage::Sidecar | Storage::Xmp, Self::Taken) => "XMP-exif:DateTimeOriginal",
            (Storage::Sidecar | Storage::Xmp, Self::Latitude) => "XMP-exif:GPSLatitude",
            (Storage::Sidecar | Storage::Xmp, Self::Longitude) => "XMP-exif:GPSLongitude",
            (Storage::Iptc, Self::Title) => "IPTC:ObjectName",
            (Storage::Iptc, Self::Description) => "IPTC:Caption-Abstract",
            (Storage::Iptc, Self::Creator) => "IPTC:By-line",
            (Storage::Iptc, Self::Copyright) => "IPTC:CopyrightNotice",
            (Storage::Iptc, Self::Keywords) => "IPTC:Keywords",
            (Storage::Exif, Self::Description) => "IFD0:ImageDescription",
            (Storage::Exif, Self::Creator) => "IFD0:Artist",
            (Storage::Exif, Self::Copyright) => "IFD0:Copyright",
            (Storage::Exif, Self::Taken) => "ExifIFD:DateTimeOriginal",
            (Storage::Exif, Self::Latitude) => "GPS:GPSLatitude",
            (Storage::Exif, Self::Longitude) => "GPS:GPSLongitude",
            (Storage::JpegComment, Self::Description) => "Comment",
            _ => return None,
        };
        Some(key)
    }

    pub fn supports(self, storage: Storage) -> bool {
        self.tag(storage).is_some()
            || storage == Storage::FolderDescription && self == Self::Description
    }

    pub fn coordinates(self) -> bool {
        matches!(self, Self::Latitude | Self::Longitude)
    }

    fn gps(self, tag: &str, storage: Storage, text: &str) -> io::Result<String> {
        let (limit, positive, negative) = if self == Self::Latitude {
            (90.0, 'N', 'S')
        } else {
            (180.0, 'E', 'W')
        };
        let value = text
            .trim()
            .replace('−', "-")
            .parse::<f64>()
            .ok()
            .filter(|value| value.abs() <= limit)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "{}には −{limit}〜{limit} の10進数を入力してください",
                        self.label()
                    ),
                )
            })?;
        if storage == Storage::Exif {
            let direction = if value.is_sign_negative() {
                negative
            } else {
                positive
            };
            Ok(format!("-{tag}={}\n-{tag}Ref={direction}\n", value.abs()))
        } else {
            Ok(format!("-{tag}={value}\n"))
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Value {
    pub text: String,
    pub remove: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Recipe {
    pub storage: Storage,
    pub values: BTreeMap<Field, Value>,
    pub append_keywords: bool,
    #[serde(default)]
    pub merge_keywords: bool,
    #[serde(default)]
    pub groups: MetadataGroups,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct MetadataGroups {
    pub exif: bool,
    pub iptc: bool,
    pub xmp: bool,
    pub profile: bool,
}

impl MetadataGroups {
    fn tags(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        [
            (self.exif, "EXIF:all", "EXIF"),
            (self.iptc, "IPTC:all", "IPTC"),
            (self.xmp, "XMP:all", "XMP"),
            (self.profile, "ICC_Profile", "ICCプロファイル"),
        ]
        .into_iter()
        .filter_map(|(include, tag, label)| include.then_some((tag, label)))
    }

    pub fn enabled(self) -> bool {
        self.exif || self.iptc || self.xmp || self.profile
    }

    pub fn labels(self) -> impl Iterator<Item = &'static str> {
        self.tags().map(|(_, label)| label)
    }

    fn can_remove_from(self, path: &Path) -> io::Result<()> {
        use image::ImageFormat;
        let mut header = [0; 16];
        fs::File::open(path)?.read_exact(&mut header)?;
        let format = image::guess_format(&header).ok();
        let reason = if !Storage::RemoveGroups.supports(path) {
            "一括削除に対応していない形式です"
        } else if self.exif && format == Some(ImageFormat::Tiff) {
            "TIFFはEXIF全体の削除に対応していません"
        } else if self.iptc && format == Some(ImageFormat::WebP) {
            "WebPはIPTCの編集に対応していません"
        } else if matches!(
            format,
            Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Tiff)
        ) {
            return Ok(());
        } else {
            "画像のファイル形式を確認できません"
        };
        Err(io::Error::new(io::ErrorKind::Unsupported, reason))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeywordMode {
    Replace,
    Append,
    Merge,
}

impl KeywordMode {
    pub const ALL: [Self; 3] = [Self::Replace, Self::Append, Self::Merge];

    pub fn label(self) -> &'static str {
        match self {
            Self::Replace => "置き換え",
            Self::Append => "追記",
            Self::Merge => "重複をまとめて統合",
        }
    }
}

impl Recipe {
    pub fn has_changes(&self, removals: bool) -> bool {
        if self.storage == Storage::RemoveGroups {
            return self.groups.enabled();
        }
        self.values.iter().any(|(field, value)| {
            field.supports(self.storage)
                && (removals && value.remove
                    || !value.remove
                        && if *field == Field::Keywords {
                            keyword_input(&value.text).next().is_some()
                        } else {
                            !value.text.trim().is_empty()
                        })
        })
    }

    pub fn keyword_mode(&self) -> KeywordMode {
        if self.merge_keywords {
            KeywordMode::Merge
        } else if self.append_keywords {
            KeywordMode::Append
        } else {
            KeywordMode::Replace
        }
    }

    pub fn set_keyword_mode(&mut self, mode: KeywordMode) {
        self.append_keywords = mode == KeywordMode::Append;
        self.merge_keywords = mode == KeywordMode::Merge;
    }

    pub fn prepare(&self, paths: Vec<PathBuf>) -> (Vec<Target>, Vec<(PathBuf, String)>) {
        let (mut targets, mut problems) = prepare(paths, self.storage);
        if self.storage == Storage::RemoveGroups {
            targets.retain(|target| {
                if let Err(error) = self.groups.can_remove_from(&target.path) {
                    problems.push((target.path.clone(), error.to_string()));
                    false
                } else {
                    true
                }
            });
        }
        (targets, problems)
    }

    fn arguments(
        &self,
        target: &Target,
        removals: bool,
        merged: Option<&[String]>,
    ) -> io::Result<String> {
        let mut args = String::new();
        if self.storage == Storage::Iptc {
            args.push_str("-IPTC:CodedCharacterSet=UTF8\n");
        }
        for (&field, value) in &self.values {
            let Some(tag) = field.tag(self.storage) else {
                continue;
            };
            if value.remove {
                if removals {
                    args.push_str(&format!("-{tag}=\n"));
                    if field.coordinates() && self.storage == Storage::Exif {
                        args.push_str(&format!("-{tag}Ref=\n"));
                    }
                }
                continue;
            }
            if value.text.trim().is_empty() {
                continue;
            }
            if value.text.contains('\0')
                || field != Field::Keywords
                    && self.storage != Storage::JpegComment
                    && value.text.contains(['\r', '\n'])
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "タグの値は1行で入力してください",
                ));
            }
            if field.coordinates() {
                args.push_str(&field.gps(tag, self.storage, &value.text)?);
            } else if field == Field::Keywords {
                let words = merged.map_or_else(
                    || corrected_keywords(keyword_input(&value.text)),
                    |words| words.to_vec(),
                );
                if words.iter().any(|word| word.contains('\0')) {
                    return Err(io::Error::other(
                        "既存のキーワードに保存できない文字が含まれています",
                    ));
                }
                let delimiter = if self.keyword_mode() == KeywordMode::Append {
                    "+="
                } else {
                    "="
                };
                for word in words {
                    args.push_str(&format!("-{tag}{delimiter}{}\n", escaped_value(&word)));
                }
            } else {
                args.push_str(&format!("-{tag}={}\n", escaped_value(value.text.trim())));
            }
        }
        if args.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "変更する項目を入力してください",
            ));
        }
        if target.stamp.is_none() {
            args.push_str(&format!("-o\n{SIDECAR_STAGE}\n"));
        } else {
            let name = target
                .path
                .to_str()
                .filter(|name| !name.contains(['\r', '\n']))
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "保存先をExifToolへ渡せません")
                })?;
            args.push_str("--\n");
            args.push_str(name);
            args.push('\n');
        }
        Ok(format!("-E\n{args}"))
    }
}

fn keyword_input(text: &str) -> impl Iterator<Item = &str> {
    text.split([',', '、', ';', '，', '；', '\r', '\n'])
        .map(str::trim)
        .filter(|word| !word.is_empty())
}

fn corrected_keywords<'a>(words: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    words
        .map(str::trim)
        .filter(|word| !word.is_empty() && seen.insert(word.to_lowercase()))
        .map(str::to_owned)
        .collect()
}

fn escaped_value(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('\r', "&#13;")
        .replace('\n', "&#10;")
}

#[derive(Clone, Eq, PartialEq)]
struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
}

fn stamp(path: &Path) -> io::Result<Option<Stamp>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(Stamp {
            size: meta.len(),
            modified: meta.modified().ok(),
        })),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "通常のファイルを指定してください",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub struct Target {
    pub path: PathBuf,
    stamp: Option<Stamp>,
    comment_names: Vec<OsString>,
}

impl Target {
    pub fn creates_sidecar(&self) -> bool {
        self.stamp.is_none()
    }

    pub(crate) fn comment_count(&self) -> usize {
        self.comment_names.len()
    }
}

pub fn prepare(paths: Vec<PathBuf>, storage: Storage) -> (Vec<Target>, Vec<(PathBuf, String)>) {
    if storage == Storage::FolderDescription {
        let mut groups: BTreeMap<PathBuf, Target> = BTreeMap::new();
        let mut errors = Vec::new();
        for source in paths {
            match target(&source, storage) {
                Ok(mut target) => {
                    if let Some(existing) = groups.get_mut(&target.path) {
                        existing.comment_names.append(&mut target.comment_names);
                    } else {
                        groups.insert(target.path.clone(), target);
                    }
                }
                Err(error) => errors.push((source, error.to_string())),
            }
        }
        return (groups.into_values().collect(), errors);
    }
    let mut targets = Vec::new();
    let mut errors = Vec::new();
    let mut seen = BTreeSet::new();
    for source in paths {
        match target(&source, storage) {
            Ok(target) if seen.insert(target.path.clone()) => targets.push(target),
            Ok(_) => {}
            Err(error) => errors.push((source, error.to_string())),
        }
    }
    (targets, errors)
}

fn target(path: &Path, storage: Storage) -> io::Result<Target> {
    if !storage.supports(path) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "選んだ保存方法に対応していない形式です",
        ));
    }
    let source = std::path::absolute(path)?;
    let source_stamp = stamp(&source)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "元のファイルが見つかりません"))?;
    if storage == Storage::FolderDescription {
        let path = crate::descriptions::path(&source)?;
        return Ok(Target {
            stamp: stamp(&path)?,
            path,
            comment_names: source.file_name().map(OsString::from).into_iter().collect(),
        });
    }
    if storage != Storage::Sidecar {
        return Ok(Target {
            path: source,
            stamp: Some(source_stamp),
            comment_names: Vec::new(),
        });
    }
    let mut appended = source.as_os_str().to_owned();
    appended.push(".xmp");
    let appended = PathBuf::from(appended);
    let standard = source.with_extension("xmp");
    if let Some(stamp) = stamp(&appended)? {
        return Ok(Target {
            path: appended,
            stamp: Some(stamp),
            comment_names: Vec::new(),
        });
    }
    if let Some(stamp) = stamp(&standard)? {
        return Ok(Target {
            path: standard,
            stamp: Some(stamp),
            comment_names: Vec::new(),
        });
    }
    Ok(Target {
        path: appended,
        stamp: None,
        comment_names: Vec::new(),
    })
}

pub(crate) fn catalog_target(path: &Path, sidecar: bool) -> io::Result<Target> {
    let mut target = target(
        path,
        if sidecar {
            Storage::Sidecar
        } else {
            Storage::Xmp
        },
    )?;
    if sidecar && target.creates_sidecar() && crate::catalog::is_raw(path) {
        target.path = std::path::absolute(path)?.with_extension("xmp");
    }
    Ok(target)
}

pub(crate) fn write_catalog_xmp(
    program: &Path,
    target: &Target,
    edits: &[crate::xmp_sync::Edit],
) -> io::Result<()> {
    use std::fmt::Write as _;
    let mut arguments = String::from("-E\n");
    for edit in edits {
        let tag = edit.tag.name();
        if edit.values.is_empty() {
            let _ = writeln!(arguments, "-{tag}=");
        } else {
            for value in &edit.values {
                if value.contains('\0') {
                    return Err(io::Error::other("保存できない制御文字が含まれています"));
                }
                if value.is_empty() {
                    let _ = writeln!(arguments, "-{tag}^=");
                } else {
                    let _ = writeln!(arguments, "-{tag}={}", escaped_value(value));
                }
            }
        }
    }
    if target.creates_sidecar() {
        let _ = writeln!(arguments, "-o\n{SIDECAR_STAGE}");
    } else {
        let path = target
            .path
            .to_str()
            .filter(|path| !path.contains(['\r', '\n']))
            .ok_or_else(|| io::Error::other("保存先をExifToolへ渡せません"))?;
        let _ = writeln!(arguments, "--\n{path}");
    }
    write_target(program, target, &arguments)
}

pub fn apply(program: &Path, target: &Target, recipe: &Recipe, removals: bool) -> io::Result<()> {
    if recipe.storage == Storage::RemoveGroups {
        use std::fmt::Write as _;
        recipe.groups.can_remove_from(&target.path)?;
        if target.creates_sidecar() || !recipe.groups.enabled() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "削除する画像と項目を選んでください",
            ));
        }
        let mut arguments = String::new();
        for (tag, _) in recipe.groups.tags() {
            let _ = writeln!(arguments, "-{tag}=");
        }
        let _ = writeln!(arguments, "--\n{}", path_argument(&target.path)?);
        return write_target(program, target, &arguments);
    }
    ensure_current(target)?;
    let merged = if recipe.keyword_mode() == KeywordMode::Merge
        && let Some(tag) = Field::Keywords.tag(recipe.storage)
        && let Some(value) = recipe
            .values
            .get(&Field::Keywords)
            .filter(|value| !value.remove && keyword_input(&value.text).next().is_some())
    {
        let original = if target.stamp.is_some() {
            stored_keywords(program, &target.path, tag)?
        } else {
            Vec::new()
        };
        ensure_current(target)?;
        Some(corrected_keywords(
            original
                .iter()
                .map(String::as_str)
                .chain(keyword_input(&value.text)),
        ))
    } else {
        None
    };
    let arguments = recipe.arguments(target, removals, merged.as_deref())?;
    write_target(program, target, &arguments)
}

fn write_target(program: &Path, target: &Target, arguments: &str) -> io::Result<()> {
    ensure_current(target)?;
    let stage = if target.creates_sidecar() {
        let parent = target
            .path
            .parent()
            .ok_or_else(|| io::Error::other("保存先が見つかりません"))?;
        Some(tempfile::tempdir_in(parent)?)
    } else {
        None
    };
    run(program, arguments, stage.as_ref().map(|stage| stage.path()))?;
    if let Some(stage) = stage {
        let output = stage.path().join(SIDECAR_STAGE);
        fs::OpenOptions::new()
            .write(true)
            .open(&output)?
            .sync_all()?;
        tempfile::TempPath::try_from_path(output)?
            .persist_noclobber(&target.path)
            .map_err(|error| error.error)?;
    } else if !target.path.is_file() {
        return Err(io::Error::other("メタデータの保存先を確認できません"));
    }
    Ok(())
}

pub(crate) fn ensure_current(target: &Target) -> io::Result<()> {
    if stamp(&target.path)? != target.stamp {
        return Err(io::Error::other(
            "確認したあとに保存先が変わりました。対象を確認し直してください",
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn extract_embedded_images(
    program: &Path,
    source: &Path,
    directory: &Path,
) -> io::Result<()> {
    let source = std::path::absolute(source)?;
    let source = path_argument(&source)?;
    let arguments = format!(
        "-a\n-b\n-W\n%t%-c.%s\n-ThumbnailImage\n-PreviewImage\n-JpgFromRaw\n-OtherImage\n-PhotoshopThumbnail\n-ThumbnailTIFF\n-PreviewTIFF\n-PreviewPNG\n--\n{source}\n"
    );
    run(program, &arguments, Some(directory))
}

#[cfg(windows)]
pub(crate) fn embedded_thumbnail_target(path: &Path) -> io::Result<Target> {
    // Thumbnail replacement accepts the same JPEG file extensions as the JPEG comment editor.
    target(path, Storage::JpegComment)
}

#[cfg(windows)]
pub(crate) fn write_embedded_thumbnail(
    program: &Path,
    target: &Target,
    jpeg: &[u8],
    orientation: u8,
) -> io::Result<()> {
    ensure_current(target)?;
    let mut temporary = tempfile::Builder::new().suffix(".jpg").tempfile()?;
    temporary.write_all(jpeg)?;
    temporary.as_file().sync_all()?;
    let path = path_argument(&target.path)?;
    let thumbnail = path_argument(temporary.path())?;
    let arguments = format!(
        "-IFD1:ThumbnailImage<={thumbnail}\n-IFD1:Orientation#={orientation}\n--\n{path}\n"
    );
    write_target(program, target, &arguments)
}

fn stored_keywords(program: &Path, path: &Path, tag: &str) -> io::Result<Vec<String>> {
    use serde_json::{Map, Value};
    let bytes = metadata::run_tool(
        program,
        &[path.to_path_buf()],
        &["-api", "StructFormat=JSONQ", "-Error", &format!("-{tag}")],
    )?;
    let records: Vec<Map<String, Value>> = serde_json::from_slice(&bytes)?;
    let record = records
        .first()
        .ok_or_else(|| io::Error::other("既存のキーワードを読み込めません"))?;
    if let Some(error) = record
        .iter()
        .find_map(|(key, value)| key.ends_with(":Error").then(|| value.as_str()).flatten())
    {
        return Err(io::Error::other(error.to_owned()));
    }
    let name = tag.rsplit(':').next().unwrap_or(tag);
    let mut words = Vec::new();
    for (key, value) in record {
        if key.rsplit(':').next() != Some(name) {
            continue;
        }
        match value {
            Value::String(text) => words.push(text.clone()),
            Value::Array(items) if items.iter().all(Value::is_string) => {
                words.extend(items.iter().filter_map(Value::as_str).map(str::to_owned))
            }
            _ => return Err(io::Error::other("キーワードの保存形式を読み取れません")),
        }
    }
    Ok(words)
}

pub(crate) fn apply_folder_description(
    target: &Target,
    recipe: &Recipe,
    removals: bool,
) -> io::Result<()> {
    let value = recipe
        .values
        .get(&Field::Description)
        .ok_or_else(|| io::Error::other("コメントを入力してください"))?;
    let comment = if value.remove && removals {
        None
    } else {
        Some(value.text.as_str())
    };
    crate::descriptions::update(&target.path, &target.comment_names, comment, &|| {
        ensure_current(target)
    })
}

fn run(program: &Path, arguments: &str, working_directory: Option<&Path>) -> io::Result<()> {
    let mut log = tempfile::tempfile()?;
    let mut command = Command::new(program);
    command
        .args(["-config", "", "-charset", "filename=UTF8", "-@", "-"])
        .env_remove("LC_ALL")
        .env_remove("LC_CTYPE")
        .env_remove("LANG")
        .stdin(Stdio::piped())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log.try_clone()?));
    if let Some(directory) = working_directory {
        command.current_dir(directory);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    }
    let mut child = command.spawn()?;
    let written = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(arguments.as_bytes());
    if let Err(error) = written {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            use std::io::Seek;
            log.rewind()?;
            let mut message = Vec::new();
            log.take(8192).read_to_end(&mut message)?;
            let message = String::from_utf8_lossy(&message);
            return Err(io::Error::other(if message.trim().is_empty() {
                format!("ExifToolから書き込み結果を取得できませんでした ({status})")
            } else {
                message.trim().to_owned()
            }));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "書き込みが時間内に完了しませんでした",
            ));
        }
        std::thread::sleep(Duration::from_millis(22));
    }
}

#[cfg(windows)]
pub(crate) fn finish_lossless_jpeg(
    program: &Path,
    output: &Path,
    [width, height]: [u32; 2],
) -> io::Result<()> {
    let output = path_argument(output)?;
    let arguments = format!(
        "-overwrite_original\n-wm\nw\n-IFD0:Orientation#=1\n-XMP-tiff:Orientation#=1\n-IFD0:ImageWidth={width}\n-IFD0:ImageHeight={height}\n-ExifIFD:ExifImageWidth={width}\n-ExifIFD:ExifImageHeight={height}\n-XMP-tiff:ImageWidth={width}\n-XMP-tiff:ImageHeight={height}\n-XMP-exif:ExifImageWidth={width}\n-XMP-exif:ExifImageHeight={height}\n-IFD1:all=\n-ThumbnailImage=\n-Photoshop:PhotoshopThumbnail=\n-XMP-xmp:Thumbnails=\n-XMP-mwg-rs:RegionInfo=\n--\n{output}\n"
    );
    run(program, &arguments, None)
}

#[cfg(windows)]
#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(from = "StoredExportMetadata")]
pub struct ExportMetadata {
    pub embedded: MetadataGroups,
    pub sidecar: bool,
}

#[cfg(windows)]
#[derive(Default, Deserialize)]
#[serde(default)]
struct StoredExportMetadata {
    embedded: Option<MetadataGroups>,
    tags: bool,
    profile: bool,
    sidecar: bool,
}

#[cfg(windows)]
impl From<StoredExportMetadata> for ExportMetadata {
    fn from(saved: StoredExportMetadata) -> Self {
        Self {
            embedded: saved.embedded.unwrap_or(MetadataGroups {
                exif: saved.tags,
                iptc: saved.tags,
                xmp: saved.tags,
                profile: saved.profile,
            }),
            sidecar: saved.sidecar,
        }
    }
}

#[cfg(windows)]
const COPY_EXCLUSIONS: &str = "--Orientation\n--ImageWidth\n--ImageHeight\n--ExifImageWidth\n--ExifImageHeight\n--PreviewImage\n--ThumbnailImage\n--JpgFromRaw\n--MakerNotes\n";

#[cfg(windows)]
impl ExportMetadata {
    pub fn enabled(self) -> bool {
        self.embedded.enabled() || self.sidecar
    }

    pub fn validate_format(self, format: crate::export::Format) -> Result<(), &'static str> {
        use crate::export::Format;
        match format {
            Format::Bmp if self.enabled() => {
                Err("BMPでは情報を保持できません。保持設定を外すか、別の出力形式を選んでください。")
            }
            Format::Webp if self.embedded.iptc => Err(
                "WebPではIPTCを保持できません。IPTCの保持を外すか、別の出力形式を選んでください。",
            ),
            _ => Ok(()),
        }
    }

    pub fn copy(self, program: &Path, input: &Path, output: &Path) -> io::Result<()> {
        use std::fmt::Write as _;
        let input = std::path::absolute(input)?;
        let output = std::path::absolute(output)?;
        if let Some(format) = crate::export::Format::existing(&output) {
            self.validate_format(format).map_err(io::Error::other)?;
        }
        let mut args = String::from("-overwrite_original\n");
        let mut stage = None;
        if self.embedded.enabled() {
            let source = copy_source(&input, "image", &mut stage)?;
            let _ = writeln!(args, "-tagsFromFile\n{source}");
            for (tag, _) in self.embedded.tags() {
                let _ = writeln!(args, "-{tag}");
            }
            args.push_str(COPY_EXCLUSIONS);
        }
        if self.sidecar {
            let mut complete = input.as_os_str().to_owned();
            complete.push(".xmp");
            if let Some(sidecar) = [PathBuf::from(complete), input.with_extension("xmp")]
                .into_iter()
                .find(|path| path.is_file())
            {
                let sidecar = copy_source(&sidecar, "sidecar", &mut stage)?;
                let _ = writeln!(args, "-tagsFromFile\n{sidecar}\n-XMP:all");
                args.push_str(COPY_EXCLUSIONS);
            }
        }
        if args.contains("-tagsFromFile\n") {
            let _ = writeln!(args, "--\n{}", path_argument(&output)?);
            run(program, &args, stage.as_ref().map(|stage| stage.path()))?;
        }
        if self.embedded.profile {
            validate_written_profile(&output)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn validate_written_profile(output: &Path) -> io::Result<()> {
    use image::{ColorType, ImageDecoder, ImageReader};
    let mut decoder = ImageReader::open(output)?
        .with_guessed_format()?
        .into_decoder()
        .map_err(io::Error::other)?;
    if let Some(profile) = decoder.icc_profile().map_err(io::Error::other)? {
        let expected = match decoder.color_type() {
            ColorType::L8 | ColorType::La8 | ColorType::L16 | ColorType::La16 => b"GRAY",
            _ => b"RGB ",
        };
        if profile.get(16..20) != Some(expected.as_slice()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "元のICCプロファイルを出力の色形式に適用できません。ICCの保持を外すか、色深度を変更してください。",
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn copy_source(
    path: &Path,
    name: &str,
    stage: &mut Option<tempfile::TempDir>,
) -> io::Result<String> {
    let original = path_argument(path)?;
    if !original.contains('%') {
        return Ok(original.to_owned());
    }
    // ExifTool expands percent codes in a -tagsFromFile operand, even when provided via an argfile.
    if stage.is_none() {
        *stage = Some(tempfile::tempdir()?);
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| {
            extension.len() <= 12 && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
        .unwrap_or("bin");
    let alias = format!("{name}.{extension}");
    let directory = stage
        .as_ref()
        .expect("temporary source directory was created");
    let target = directory.path().join(&alias);
    if fs::hard_link(path, &target).is_err() {
        fs::copy(path, &target)?;
    }
    Ok(alias)
}

fn path_argument(path: &Path) -> io::Result<&str> {
    path.to_str()
        .filter(|path| !path.contains(['\r', '\n']))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "保存先をExifToolへ渡せません"))
}

pub fn program() -> io::Result<PathBuf> {
    metadata::runtime()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_comments_batch_by_directory_and_reject_a_stale_preview() {
        let parent = tempfile::tempdir().unwrap();
        let first = parent.path().join("星の 写真.jpg");
        let second = parent.path().join("風景.jpg");
        fs::write(&first, b"first original").unwrap();
        fs::write(&second, b"second original").unwrap();
        let recipe = Recipe {
            storage: Storage::FolderDescription,
            values: BTreeMap::from([(
                Field::Description,
                Value {
                    text: "夜景\n散歩 & 風景".into(),
                    remove: false,
                },
            )]),
            ..Recipe::default()
        };
        let (targets, errors) = prepare(vec![first.clone(), second.clone()], recipe.storage);
        assert!(errors.is_empty());
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].comment_count(), 2);
        apply_folder_description(&targets[0], &recipe, false).unwrap();
        for file in [&first, &second] {
            assert_eq!(
                crate::descriptions::read(file).unwrap().as_deref(),
                Some("夜景\n散歩 & 風景")
            );
        }
        assert!(apply_folder_description(&targets[0], &recipe, false).is_err());
        assert_eq!(fs::read(first).unwrap(), b"first original");
        assert_eq!(fs::read(second).unwrap(), b"second original");
    }

    #[test]
    fn jpeg_comment_round_trips_newlines_and_literal_ampersands() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let parent = tempfile::tempdir().unwrap();
        let source = parent.path().join("写真 & メモ.jpg");
        image::RgbImage::new(14, 11).save(&source).unwrap();
        let original = fs::read(&source).unwrap();
        let text = "夜景 & #1\n次の行 &lt; を文字のまま保存";
        let recipe = Recipe {
            storage: Storage::JpegComment,
            values: BTreeMap::from([(
                Field::Description,
                Value {
                    text: text.into(),
                    remove: false,
                },
            )]),
            ..Recipe::default()
        };
        apply(
            program,
            &target(&source, recipe.storage).unwrap(),
            &recipe,
            false,
        )
        .unwrap();
        let tags = metadata::read_with(program, &source, false).unwrap().tags;
        assert!(
            tags.iter()
                .any(|tag| tag.family == "File" && tag.name == "Comment" && tag.value == text),
            "the embedded comment must survive a write and read"
        );
        assert_eq!(
            fs::read(parent.path().join("写真 & メモ.jpg_original")).unwrap(),
            original
        );
    }

    #[test]
    fn keyword_merge_deduplicates_existing_values_per_target_and_preserves_list_items() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let parent = tempfile::tempdir().unwrap();
        for storage in [Storage::Sidecar, Storage::Xmp, Storage::Iptc] {
            let folder = tempfile::tempdir_in(parent.path()).unwrap();
            let source = folder.path().join("比較.jpg");
            image::RgbImage::new(14, 11).save(&source).unwrap();
            let target_path = if storage == Storage::Sidecar {
                let mut name = source.as_os_str().to_owned();
                name.push(".xmp");
                PathBuf::from(name)
            } else {
                source.clone()
            };
            let tag = Field::Keywords.tag(storage).unwrap();
            let initial = target(&source, storage).unwrap();
            if storage == Storage::Sidecar {
                let mut seed = Recipe {
                    storage,
                    ..Recipe::default()
                };
                seed.values.insert(
                    Field::Title,
                    Value {
                        text: "見本".into(),
                        remove: false,
                    },
                );
                apply(program, &initial, &seed, false).unwrap();
            }
            let charset = if storage == Storage::Iptc {
                "-IPTC:CodedCharacterSet=UTF8\n"
            } else {
                ""
            };
            run(program, &format!("-overwrite_original\n{charset}-{tag}=山\n-{tag}=Forest\n-{tag}=forest\n-{tag}=東京, 夜\n-{tag}=001\n--\n{}\n", target_path.display()), None).unwrap();
            let mut recipe = Recipe {
                storage,
                values: BTreeMap::from([(
                    Field::Keywords,
                    Value {
                        text: " FOREST、 月；川\n月, 001，海 & 港 ".into(),
                        remove: false,
                    },
                )]),
                ..Recipe::default()
            };
            recipe.set_keyword_mode(KeywordMode::Merge);
            let preview = target(&source, storage).unwrap();
            apply(program, &preview, &recipe, false).unwrap();
            assert_eq!(
                stored_keywords(program, &target_path, tag).unwrap(),
                ["山", "Forest", "東京, 夜", "001", "月", "川", "海 & 港"]
            );
            recipe.set_keyword_mode(KeywordMode::Append);
            recipe.values.get_mut(&Field::Keywords).unwrap().text = "星".into();
            apply(program, &target(&source, storage).unwrap(), &recipe, false).unwrap();
            assert_eq!(
                stored_keywords(program, &target_path, tag)
                    .unwrap()
                    .last()
                    .map(String::as_str),
                Some("星")
            );
            recipe.set_keyword_mode(KeywordMode::Replace);
            apply(program, &target(&source, storage).unwrap(), &recipe, false).unwrap();
            assert_eq!(stored_keywords(program, &target_path, tag).unwrap(), ["星"]);
        }
        let legacy: Recipe =
            serde_json::from_str(r#"{"storage":"Sidecar","values":{},"append_keywords":true}"#)
                .unwrap();
        assert_eq!(legacy.keyword_mode(), KeywordMode::Append);
    }

    #[cfg(windows)]
    #[test]
    fn grouped_editing_and_batch_export_preserve_only_the_chosen_groups() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let profile = PathBuf::from(std::env::var_os("WINDIR").unwrap())
            .join("System32/spool/drivers/color/sRGB Color Space Profile.icm");
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("旅 %d の写真.jpg");
        let sidecar = original.with_extension("jpg.xmp");
        let output = temp.path().join("変換先");
        image::RgbImage::from_pixel(20, 12, image::Rgb([30, 100, 160]))
            .save(&original)
            .unwrap();
        run(program, &format!(
            "-overwrite_original\n-EXIF:Orientation#=6\n-EXIF:DateTimeOriginal=2024:05:06 07:08:09\n-IPTC:Keywords=basin\n-XMP-dc:Title=埋め込み\n-ICC_Profile<={}\n--\n{}\n",
            profile.display(), original.display()
        ), None).unwrap();
        let original_bytes = fs::read(&original).unwrap();
        let original_pixels = image::open(&original).unwrap().into_rgb8();
        let companion = Recipe {
            values: BTreeMap::from([(
                Field::Title,
                Value {
                    text: "関連のタイトル".into(),
                    remove: false,
                },
            )]),
            ..Recipe::default()
        };
        apply(
            program,
            &target(&original, companion.storage).unwrap(),
            &companion,
            false,
        )
        .unwrap();
        let sidecar_bytes = fs::read(&sidecar).unwrap();
        let inspect = |path: &Path| {
            let bytes = metadata::run_tool(
                program,
                &[path.to_owned()],
                &[
                    "-EXIF:all",
                    "-IPTC:all",
                    "-XMP:all",
                    "-ICC_Profile:ProfileDescription",
                ],
            )
            .unwrap();
            let mut records: Vec<serde_json::Map<String, serde_json::Value>> =
                serde_json::from_slice(&bytes).unwrap();
            records.pop().unwrap()
        };
        let has = |tags: &serde_json::Map<String, serde_json::Value>, group: &str| {
            tags.keys().any(|tag| tag.starts_with(group))
        };
        let base = inspect(&original);
        for group in ["EXIF:", "IPTC:", "XMP:", "ICC_Profile:"] {
            assert!(has(&base, group), "{group}: {base:?}");
        }

        let recipe = crate::batch_convert::Recipe {
            format: Some(crate::export::Format::Png),
            metadata: ExportMetadata {
                embedded: MetadataGroups {
                    exif: true,
                    profile: true,
                    ..Default::default()
                },
                sidecar: true,
            },
            ..Default::default()
        };
        let report = crate::batch_convert::save_with_program(
            &[crate::batch_convert::Input::file(original.clone())],
            &recipe,
            &output,
            true,
            Some(program),
            |_| true,
        )
        .unwrap();
        assert_eq!(report.files, 1, "{:?}", report.issues);
        let copy = output.join("旅 %d の写真.png");
        let tags = inspect(&copy);
        assert!(
            has(&tags, "EXIF:") && has(&tags, "ICC_Profile:"),
            "{tags:?}"
        );
        assert!(!has(&tags, "IPTC:"));
        assert!(
            tags.values()
                .any(|value| value.as_str() == Some("関連のタイトル"))
        );
        assert!(
            !tags
                .values()
                .any(|value| value.as_str() == Some("埋め込み"))
        );
        assert!(!tags.keys().any(|tag| tag.ends_with(":Orientation")));
        assert_eq!(fs::read(&original).unwrap(), original_bytes);

        let merged = output.join("両方のXMP.png");
        original_pixels.save(&merged).unwrap();
        let mut selected_groups = recipe.metadata;
        selected_groups.embedded.xmp = true;
        selected_groups.copy(program, &original, &merged).unwrap();
        let tags = inspect(&merged);
        assert!(
            tags.values()
                .any(|value| value.as_str() == Some("関連のタイトル"))
        );
        assert!(
            !tags
                .values()
                .any(|value| value.as_str() == Some("埋め込み"))
        );

        let gray = crate::batch_convert::Recipe {
            encoding: crate::export::Encoding {
                depth: crate::export::ColorDepth::Gray8,
                ..Default::default()
            },
            ..recipe
        };
        let gray_output = temp.path().join("グレーの変換先");
        let report = crate::batch_convert::save_with_program(
            &[crate::batch_convert::Input::file(original.clone())],
            &gray,
            &gray_output,
            true,
            Some(program),
            |_| true,
        )
        .unwrap();
        assert_eq!(report.files, 0);
        assert_eq!(report.failed, 1);
        assert!(!gray_output.join("旅 %d の写真.png").exists());

        let removal = Recipe {
            storage: Storage::RemoveGroups,
            groups: MetadataGroups {
                exif: true,
                profile: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let tiff = temp.path().join("標本.tiff");
        original_pixels.save(&tiff).unwrap();
        let mislabeled = temp.path().join("拡張子を変えた標本.jpg");
        fs::copy(&tiff, &mislabeled).unwrap();
        let (targets, errors) = removal.prepare(vec![original.clone(), tiff.clone(), mislabeled]);
        assert_eq!(targets.len(), 1);
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].0, tiff);
        apply(program, &targets[0], &removal, false).unwrap();
        assert!(apply(program, &targets[0], &removal, false).is_err());
        assert_eq!(
            fs::read(original.with_extension("jpg_original")).unwrap(),
            original_bytes
        );
        assert_eq!(fs::read(sidecar).unwrap(), sidecar_bytes);
        let tags = inspect(&original);
        assert!(
            !has(&tags, "EXIF:") && !has(&tags, "ICC_Profile:"),
            "{tags:?}"
        );
        assert!(has(&tags, "IPTC:") && has(&tags, "XMP:"));
        assert_eq!(image::open(original).unwrap().into_rgb8(), original_pixels);
    }

    #[cfg(windows)]
    #[test]
    fn metadata_groups_are_removed_from_png_webp_and_tiff_without_reencoding_pixels() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let profile = PathBuf::from(std::env::var_os("WINDIR").unwrap())
            .join("System32/spool/drivers/color/sRGB Color Space Profile.icm");
        let temp = tempfile::tempdir().unwrap();
        for (extension, exif, iptc) in [
            ("png", true, true),
            ("webp", true, false),
            ("tiff", false, true),
        ] {
            let source = temp.path().join(format!("現像前.{extension}"));
            let pixels = image::RgbImage::from_pixel(14, 12, image::Rgb([40, 180, 240]));
            pixels.save(&source).unwrap();
            let iptc_argument = if iptc { "-IPTC:Keywords=sample\n" } else { "" };
            run(program, &format!(
                "-overwrite_original\n-EXIF:DateTimeOriginal=2024:05:06 07:08:09\n{iptc_argument}-XMP-dc:Title=remove-me\n-ICC_Profile<={}\n--\n{}\n",
                profile.display(), source.display(),
            ), None).unwrap();
            let examine = || {
                let bytes = metadata::run_tool(
                    program,
                    std::slice::from_ref(&source),
                    &[
                        "-EXIF:DateTimeOriginal",
                        "-IPTC:Keywords",
                        "-XMP-dc:Title",
                        "-ICC_Profile:ProfileDescription",
                    ],
                )
                .unwrap();
                let mut list: Vec<serde_json::Map<String, serde_json::Value>> =
                    serde_json::from_slice(&bytes).unwrap();
                list.pop().unwrap()
            };
            let groups = |record: &serde_json::Map<String, serde_json::Value>| {
                ["EXIF:", "IPTC:", "XMP:", "ICC_Profile:"]
                    .map(|family| record.keys().any(|key| key.starts_with(family)))
            };
            let before = examine();
            assert_eq!(
                groups(&before),
                [true, iptc, true, true],
                "{extension}: {before:?}"
            );
            let original = fs::read(&source).unwrap();
            let recipe = Recipe {
                storage: Storage::RemoveGroups,
                groups: MetadataGroups {
                    exif,
                    iptc,
                    xmp: true,
                    profile: true,
                },
                ..Default::default()
            };
            let (targets, problems) = recipe.prepare(vec![source.clone()]);
            assert!(problems.is_empty(), "{problems:?}");
            apply(program, &targets[0], &recipe, false).unwrap();
            let after = examine();
            assert_eq!(
                groups(&after),
                [!exif, false, false, false],
                "{extension}: {after:?}"
            );
            assert_eq!(image::open(&source).unwrap().into_rgb8(), pixels);
            assert_eq!(
                fs::read(source.with_extension(format!("{extension}_original"))).unwrap(),
                original
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn export_metadata_presets_keep_the_legacy_flags_and_round_trip_individual_choices() {
        let mut options: ExportMetadata =
            serde_json::from_str(r#"{"tags":true,"profile":true,"sidecar":true}"#).unwrap();
        assert_eq!(options.embedded.labels().count(), 4);
        assert!(options.sidecar);
        options.embedded.xmp = false;
        let saved = serde_json::to_string(&options).unwrap();
        let restored = serde_json::from_str::<ExportMetadata>(&saved).unwrap();
        assert!(restored == options);
        assert!(!restored.embedded.xmp && restored.embedded.exif && restored.embedded.profile);
        assert!(
            restored
                .validate_format(crate::export::Format::Webp)
                .is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    fn copies_export_metadata_from_unicode_and_percent_paths_without_stale_orientation() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("旅 %d の写真.jpg");
        let exported = temp.path().join("変換済み.jpg");
        image::RgbImage::new(40, 20).save(&original).unwrap();
        image::RgbImage::new(20, 40).save(&exported).unwrap();
        let args = format!(
            "-overwrite_original\n-EXIF:Orientation#=6\n-EXIF:DateTimeOriginal=2024:05:06 07:08:09\n-XMP-dc:Title=元の写真\n--\n{}\n",
            original.display()
        );
        run(program, &args, None).unwrap();
        let original_bytes = fs::read(&original).unwrap();
        let options = ExportMetadata {
            embedded: MetadataGroups {
                exif: true,
                xmp: true,
                ..Default::default()
            },
            ..Default::default()
        };
        options.copy(program, &original, &exported).unwrap();
        let tags = metadata::read_with(program, &exported, false).unwrap().tags;
        assert!(
            tags.iter()
                .any(|tag| tag.name == "Title" && tag.value.contains("元の写真"))
        );
        assert!(
            tags.iter()
                .any(|tag| tag.name == "DateTimeOriginal" && tag.value.contains("2024:05:06"))
        );
        assert!(
            !tags
                .iter()
                .any(|tag| tag.name == "Orientation" && tag.value != "1")
        );
        assert_eq!(image::image_dimensions(exported).unwrap(), (20, 40));
        assert_eq!(fs::read(original).unwrap(), original_bytes);
    }

    #[test]
    fn writes_japanese_sidecar_and_retains_original_when_embedding_iptc() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let temp = tempfile::tempdir().unwrap();
        let image = temp.path().join("旅 %d の写真.jpg");
        image::RgbImage::new(32, 24).save(&image).unwrap();
        let original = fs::read(&image).unwrap();
        let mut recipe = Recipe::default();
        recipe.values.insert(
            Field::Title,
            Value {
                text: "山の散歩".into(),
                remove: false,
            },
        );
        recipe.values.insert(
            Field::Keywords,
            Value {
                text: "旅行,雪,旅行".into(),
                remove: false,
            },
        );
        recipe.values.insert(
            Field::Latitude,
            Value {
                text: "-35.5".into(),
                remove: false,
            },
        );
        recipe.values.insert(
            Field::Longitude,
            Value {
                text: "120.25".into(),
                remove: false,
            },
        );
        let sidecar = target(&image, Storage::Sidecar).unwrap();
        assert!(sidecar.creates_sidecar());
        apply(program, &sidecar, &recipe, true).unwrap();
        assert_eq!(fs::read(&image).unwrap(), original);
        let result = metadata::read_with(program, &image, true).unwrap();
        assert_eq!(result.location(), Some((-35.5, 120.25)));
        let tags = result.tags;
        assert!(tags.iter().any(|tag| tag.family == "XMP"
            && tag.name == "Title"
            && tag.value == "山の散歩"
            && tag.source.is_some()));
        assert!(tags.iter().any(|tag| tag.name == "Subject"
            && tag.value.contains("旅行")
            && tag.value.contains("雪")));
        let mut embedded = Recipe {
            storage: Storage::Iptc,
            ..Recipe::default()
        };
        embedded.values.insert(
            Field::Description,
            Value {
                text: "雪の朝".into(),
                remove: false,
            },
        );
        let jpeg = target(&image, Storage::Iptc).unwrap();
        apply(program, &jpeg, &embedded, true).unwrap();
        assert_eq!(
            fs::read(temp.path().join("旅 %d の写真.jpg_original")).unwrap(),
            original
        );
        let tags = metadata::read_with(program, &image, false).unwrap().tags;
        assert!(tags.iter().any(|tag| tag.family == "IPTC"
            && tag.name == "Caption-Abstract"
            && tag.value == "雪の朝"));
        assert!(
            apply(program, &jpeg, &embedded, true).is_err(),
            "a stale preview must not write again"
        );
        let gps_photo = temp.path().join("位置情報.jpg");
        fs::write(&gps_photo, original).unwrap();
        let mut gps = Recipe {
            storage: Storage::Exif,
            ..Recipe::default()
        };
        gps.values.insert(
            Field::Latitude,
            Value {
                text: "35.5".into(),
                remove: false,
            },
        );
        gps.values.insert(
            Field::Longitude,
            Value {
                text: "-120.25".into(),
                remove: false,
            },
        );
        apply(
            program,
            &target(&gps_photo, Storage::Exif).unwrap(),
            &gps,
            true,
        )
        .unwrap();
        assert_eq!(
            metadata::read_with(program, &gps_photo, false)
                .unwrap()
                .location(),
            Some((35.5, -120.25))
        );
    }
}
