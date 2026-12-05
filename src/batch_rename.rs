use crate::file_ops::{self, Plan};
use serde::{Deserialize, Serialize};
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{NormalizationD, NormalizeString};
use windows::Win32::System::Time::FileTimeToSystemTime;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum LetterCase {
    #[default]
    Keep,
    Lower,
    Upper,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Recipe {
    pub template: String,
    pub first: u32,
    pub width: usize,
    pub find: String,
    pub replace: String,
    pub letter_case: LetterCase,
    pub strip_accents: bool,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            template: "{name}_{n}".into(),
            first: 1,
            width: 3,
            find: String::new(),
            replace: String::new(),
            letter_case: LetterCase::Keep,
            strip_accents: false,
        }
    }
}

#[derive(Clone, Copy)]
enum Part<'a> {
    Text(&'a str),
    Name,
    Number,
    Modified,
    Tag(&'a str),
}

fn parse(mut rest: &str) -> io::Result<Vec<Part<'_>>> {
    let mut parts = Vec::new();
    loop {
        let (current, tail) = match rest.split_once('{') {
            Some((text, tail)) => (text, Some(tail)),
            None => (rest, None),
        };
        if current.contains('}') {
            return Err(io::Error::other("対応する { のない } があります"));
        }
        parts.push(Part::Text(current));
        let Some(tail) = tail else { return Ok(parts) };
        let (field, remainder) = tail
            .split_once('}')
            .ok_or_else(|| io::Error::other("{ に対応する } を入力してください"))?;
        let part = match field {
            "name" => Part::Name,
            "n" => Part::Number,
            "date" => Part::Modified,
            "shot" => Part::Tag("DateTimeOriginal"),
            _ if field.starts_with("tag:") && field.len() > 4 && !field.contains('{') => {
                Part::Tag(&field[4..])
            }
            _ => return Err(io::Error::other(format!("使えない項目です ({{{field}}})"))),
        };
        parts.push(part);
        rest = remainder;
    }
}

pub fn prepare(
    recipe: &Recipe,
    paths: Vec<PathBuf>,
    extensions: Option<&str>,
    sidecars: bool,
) -> io::Result<Plan> {
    file_ops::plan_renames(names(recipe, paths, sidecars)?, extensions)
}

pub(crate) fn names(
    recipe: &Recipe,
    paths: Vec<PathBuf>,
    sidecars: bool,
) -> io::Result<Vec<(PathBuf, String)>> {
    let parts = parse(&recipe.template)?;
    let mut names = Vec::with_capacity(paths.len());
    for (index, path) in paths.into_iter().enumerate() {
        let result = filename(recipe, &parts, &path, index, sidecars)
            .map_err(|error| io::Error::other(format!("{}\n{error}", path.display())))?;
        names.push((path, result));
    }
    Ok(names)
}

fn filename(
    recipe: &Recipe,
    parts: &[Part<'_>],
    path: &Path,
    index: usize,
    sidecars: bool,
) -> io::Result<String> {
    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("元のファイル名を読み込めません"))?;
    let name = if recipe.find.is_empty() {
        name.to_owned()
    } else {
        name.replace(&recipe.find, &recipe.replace)
    };
    let metadata = if parts.iter().any(|part| matches!(part, Part::Tag(_))) {
        Some(crate::metadata::read(path, sidecars)?)
    } else {
        None
    };
    let mut candidate = String::new();
    for &part in parts {
        match part {
            Part::Text(text) => candidate.push_str(text),
            Part::Name => candidate.push_str(&name),
            Part::Number => {
                use std::fmt::Write;
                let number = u64::from(recipe.first) + index as u64;
                let width = recipe.width.min(12);
                let _ = write!(candidate, "{number:0width$}");
            }
            Part::Modified => candidate.push_str(&modified(path)?),
            Part::Tag(key) => {
                let tag = metadata
                    .as_ref()
                    .and_then(|metadata| {
                        metadata.tags.iter().find(|tag| {
                            !tag.value.trim().is_empty()
                                && (tag.name.eq_ignore_ascii_case(key)
                                    || tag.key.eq_ignore_ascii_case(key))
                        })
                    })
                    .ok_or_else(|| io::Error::other(format!("タグ {key} が見つかりません")))?;
                let representation = if key == "DateTimeOriginal" {
                    let date = tag
                        .value
                        .get(..19)
                        .filter(|prefix| prefix.bytes().filter(u8::is_ascii_digit).count() == 14)
                        .ok_or_else(|| io::Error::other("撮影日時の形式を読み取れません"))?;
                    let digits: String = date
                        .bytes()
                        .filter(u8::is_ascii_digit)
                        .map(char::from)
                        .collect();
                    format!("{}-{}", &digits[..8], &digits[8..])
                } else {
                    tag.value
                        .trim()
                        .chars()
                        .map(|ch| {
                            if ch.is_control() || "<>:\"/\\|?*".contains(ch) {
                                '_'
                            } else {
                                ch
                            }
                        })
                        .collect()
                };
                candidate.push_str(&representation);
            }
        }
    }
    if candidate.trim().is_empty() {
        return Err(io::Error::other("変更後のファイル名が空です"));
    }
    let mut name = match recipe.letter_case {
        LetterCase::Keep => candidate,
        LetterCase::Lower => candidate.to_lowercase(),
        LetterCase::Upper => candidate.to_uppercase(),
    };
    if recipe.strip_accents {
        name = strip_latin_accents(&name);
    }
    if let Some(extension) = path.extension().and_then(|ext| ext.to_str()) {
        name.push('.');
        name.push_str(extension);
    }
    if name.encode_utf16().count() > 255 || !file_ops::valid_filename(&name) {
        return Err(io::Error::other(format!(
            "Windowsで使えない名前です ({name})"
        )));
    }
    Ok(name)
}

fn strip_latin_accents(name: &str) -> String {
    let mut plain = String::with_capacity(name.len());
    let mut follows_latin = false;
    for letter in name.chars() {
        if follows_latin && ('\u{0300}'..='\u{036f}').contains(&letter) {
            continue;
        }
        follows_latin = letter.is_ascii_alphabetic()
            || matches!(letter, '\u{00c0}'..='\u{00d6}' | '\u{00d8}'..='\u{00f6}' | '\u{00f8}'..='\u{024f}' | '\u{1e00}'..='\u{1eff}');
        if follows_latin && !letter.is_ascii() {
            let mut encoded = [0; 2];
            let mut decomposition = [0; 16];
            let count = unsafe {
                NormalizeString(
                    NormalizationD,
                    letter.encode_utf16(&mut encoded),
                    Some(&mut decomposition),
                )
            };
            if count > 1
                && let Some(base) = char::from_u32(u32::from(decomposition[0]))
            {
                plain.push(base);
                continue;
            }
        }
        plain.push(letter);
    }
    plain
}

fn modified(path: &Path) -> io::Result<String> {
    let ticks = std::fs::metadata(path)?.last_write_time();
    let time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    unsafe { FileTimeToSystemTime(&time, &mut utc) }
        .map_err(|error| io::Error::other(error.to_string()))?;
    Ok(format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        utc.wYear, utc.wMonth, utc.wDay, utc.wHour, utc.wMinute, utc.wSecond
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_ops::{Options, Request};

    #[test]
    fn removes_latin_accents_during_name_preview_and_keeps_japanese_and_extension() {
        let temp = tempfile::tempdir().unwrap();
        let filename = "Café Noe\u{0308}l か\u{3099}ぞう.JPEG";
        let source = temp.path().join(filename);
        std::fs::write(&source, b"image bytes").unwrap();
        let recipe = Recipe {
            template: "{name}".into(),
            strip_accents: true,
            ..Default::default()
        };
        let preview = prepare(&recipe, vec![source], None, false).unwrap();
        assert_eq!(
            preview.items[0].destination,
            temp.path().join("Cafe Noel か\u{3099}ぞう.JPEG")
        );
        let restored: Recipe = serde_json::from_str(r#"{"template":"{name}"}"#).unwrap();
        assert!(!restored.strip_accents);
    }

    #[test]
    fn renames_in_selection_order_with_sidecars_and_undoes_the_whole_batch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let journal = root.join("journal");
        let first = root.join("撮影 No.1.JPG");
        let second = root.join("撮影 No.2.PNG");
        let sidecar = root.join("撮影 No.1.JPG.xmp");
        for file in [&first, &second, &sidecar] {
            std::fs::write(file, b"original").unwrap();
        }
        let recipe = Recipe {
            template: "{name}_{n}".into(),
            first: 3,
            width: 2,
            find: "No.".into(),
            replace: "Cut".into(),
            letter_case: LetterCase::Lower,
            strip_accents: false,
        };
        let paths = [first.clone(), second.clone()];
        let plan = prepare(&recipe, paths.to_vec(), Some("xmp"), false).unwrap();
        assert_eq!(plan.items.len(), 3);
        assert_eq!(plan.items[0].destination, root.join("撮影 cut1_03.JPG"));
        assert_eq!(plan.items[1].destination, root.join("撮影 cut1_03.JPG.xmp"));
        assert_eq!(plan.items[2].destination, root.join("撮影 cut2_04.PNG"));
        let applied = file_ops::execute(&journal, Request::Apply(plan), Options::default());
        assert!(applied.error.is_none(), "{:?}", applied.error);
        assert_eq!(applied.changes.len(), 3);
        assert!(!first.exists());
        let undo = file_ops::execute(&journal, Request::Undo, Options::default());
        assert!(undo.error.is_none(), "{:?}", undo.error);
        assert_eq!(undo.changes.len(), 3);
        assert!(first.is_file() && second.is_file() && sidecar.is_file());
        let collision = root.join("固定.JPG");
        std::fs::write(&collision, b"keep").unwrap();
        let recipe = Recipe {
            template: "固定".into(),
            ..Recipe::default()
        };
        assert!(prepare(&recipe, paths.to_vec(), None, false).is_err());
        assert_eq!(std::fs::read(collision).unwrap(), b"keep");
        assert!(parse("first} or {invalid}").is_err());
        assert!(parse("broken-{n").is_err());
    }
}
