use super::*;
use std::collections::BTreeSet;
use std::os::windows::fs::MetadataExt;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    TzSpecificLocalTimeToSystemTime,
};

const TICKS_PER_MINUTE: i64 = 600_000_000;

pub enum Base {
    Modified,
    Created,
    Capture { sidecars: bool },
    Exact(String),
}

pub struct Item {
    pub path: PathBuf,
    pub before: String,
    pub after: String,
    id: Identity,
    before_ticks: u64,
    after_ticks: u64,
}

#[derive(Default)]
pub struct Preview {
    pub items: Vec<Item>,
    pub errors: Vec<(PathBuf, String)>,
    pub unchanged: usize,
}

#[derive(Default)]
pub struct Changed {
    pub count: usize,
    pub errors: Vec<(PathBuf, String)>,
}

pub fn prepare(paths: Vec<PathBuf>, base: Base, offset_minutes: i32) -> io::Result<Preview> {
    let exact = match &base {
        Base::Exact(text) => Some(date_ticks(text, None)?),
        _ => None,
    };
    let mut preview = Preview::default();
    let mut ids = BTreeSet::new();
    for path in paths {
        match preview_item(&path, &base, exact, offset_minutes) {
            Ok(item) if !ids.insert((item.id.volume, item.id.file)) => preview.unchanged += 1,
            Ok(item) if item.before_ticks == item.after_ticks => preview.unchanged += 1,
            Ok(item) => preview.items.push(item),
            Err(error) => preview.errors.push((path, error.to_string())),
        }
    }
    Ok(preview)
}

fn preview_item(
    path: &Path,
    base: &Base,
    exact: Option<u64>,
    offset_minutes: i32,
) -> io::Result<Item> {
    let file = open_file(path, false)?;
    let id = identity(&file)?;
    let metadata = file.metadata()?;
    let before_ticks = metadata.last_write_time();
    let ticks = match base {
        Base::Modified => before_ticks,
        Base::Created => metadata.creation_time(),
        Base::Capture { sidecars } => capture_ticks(path, *sidecars)?,
        Base::Exact(_) => exact.ok_or_else(|| io::Error::other("日時を指定してください"))?,
    };
    let after_ticks = shift(ticks, i64::from(offset_minutes))
        .ok_or_else(|| io::Error::other("変更後の日時が範囲外です"))?;
    Ok(Item {
        path: path.to_owned(),
        id,
        before_ticks,
        after_ticks,
        before: local_label(before_ticks)?,
        after: local_label(after_ticks)?,
    })
}

pub fn apply(items: Vec<Item>) -> Changed {
    let mut changed = Changed::default();
    for item in items {
        match set(&item) {
            Ok(()) => changed.count += 1,
            Err(error) => changed.errors.push((item.path, error.to_string())),
        }
    }
    changed
}

fn set(item: &Item) -> io::Result<()> {
    let file = OpenOptions::new()
        .access_mode((FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES).0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&item.path)?;
    check_regular(&file)?;
    if identity(&file)? != item.id || file.metadata()?.last_write_time() != item.before_ticks {
        return Err(io::Error::other(
            "対象が変更されたため、確認からやり直してください",
        ));
    }
    unsafe {
        SetFileTime(
            HANDLE(file.as_raw_handle()),
            None,
            None,
            Some(&filetime(item.after_ticks)),
        )?;
    }
    Ok(())
}

fn capture_ticks(path: &Path, sidecars: bool) -> io::Result<u64> {
    let metadata = crate::metadata::read(path, sidecars)?;
    metadata
        .tags
        .iter()
        .filter(|tag| tag.name == "DateTimeOriginal")
        .find_map(|tag| {
            let offset = metadata.tags.iter().find(|offset| {
                offset.name == "OffsetTimeOriginal"
                    && offset.family == tag.family
                    && offset.source == tag.source
            });
            date_ticks(&tag.value, offset.map(|offset| offset.value.as_str())).ok()
        })
        .ok_or_else(|| io::Error::other("有効な撮影日時が見つかりません"))
}

pub(crate) fn date_ticks(text: &str, alternate_offset: Option<&str>) -> io::Result<u64> {
    let invalid = || io::Error::other("日時を YYYY-MM-DD hh:mm:ss の形式で指定してください");
    let text = text.trim();
    let calendar = text.get(..19).ok_or_else(invalid)?;
    let bytes = calendar.as_bytes();
    if !matches!(bytes[4], b'-' | b':')
        || bytes[7] != bytes[4]
        || !matches!(bytes[10], b' ' | b'T')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return Err(invalid());
    }
    let field = |start, end| {
        let digits = bytes.get(start..end).ok_or_else(invalid)?;
        if !digits.iter().all(u8::is_ascii_digit) {
            return Err(invalid());
        }
        std::str::from_utf8(digits)
            .ok()
            .and_then(|text| text.parse::<u16>().ok())
            .ok_or_else(invalid)
    };
    let clock = SYSTEMTIME {
        wYear: field(0, 4)?,
        wMonth: field(5, 7)?,
        wDay: field(8, 10)?,
        wHour: field(11, 13)?,
        wMinute: field(14, 16)?,
        wSecond: field(17, 19)?,
        ..Default::default()
    };
    let tail = text[19..].trim_start();
    let suffix = if let Some(fraction) = tail.strip_prefix('.') {
        let suffix = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if suffix.len() == fraction.len() {
            return Err(invalid());
        }
        suffix
    } else {
        tail
    };
    let zone = if suffix.is_empty() {
        alternate_offset.map(str::trim)
    } else {
        Some(suffix)
    };
    let mut utc = clock;
    let mut time = FILETIME::default();
    unsafe {
        if zone.is_none() {
            TzSpecificLocalTimeToSystemTime(None, &clock, &mut utc)?;
        }
        SystemTimeToFileTime(&utc, &mut time)?;
    }
    let ticks = u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    if let Some(zone) = zone {
        let minutes = offset(zone).ok_or_else(invalid)?;
        shift(ticks, -minutes).ok_or_else(invalid)
    } else {
        Ok(ticks)
    }
}

fn offset(zone: &str) -> Option<i64> {
    if zone == "Z" {
        return Some(0);
    }
    let sign = match zone.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let value = zone.get(1..)?;
    let (hour, minute) = match value.split_once(':') {
        Some(parts) => parts,
        None => (value.get(..2)?, value.get(2..)?),
    };
    if hour.len() != 2
        || minute.len() != 2
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let hour = hour.parse::<i64>().ok()?;
    let minute = minute.parse::<i64>().ok()?;
    (hour < 24 && minute < 60).then_some(sign * (hour * 60 + minute))
}

fn shift(ticks: u64, minutes: i64) -> Option<u64> {
    ticks.checked_add_signed(minutes.checked_mul(TICKS_PER_MINUTE)?)
}

fn filetime(ticks: u64) -> FILETIME {
    FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    }
}

fn local_label(ticks: u64) -> io::Result<String> {
    let mut utc = SYSTEMTIME::default();
    let mut date = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&filetime(ticks), &mut utc)?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut date)?;
    }
    Ok(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        date.wYear, date.wMonth, date.wDay, date.wHour, date.wMinute, date.wSecond
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_preview_applies_on_ntfs_and_preserves_rename_undo() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let source = root.join("旅行.jpg");
        let photo = root.join("桜.jpg");
        fs::write(&source, b"image bytes").unwrap();
        let created = fs::metadata(&source).unwrap().creation_time();
        let result = execute(
            root,
            Request::Rename {
                source: source.clone(),
                name: "桜.jpg".into(),
            },
            Options::default(),
        );
        assert!(result.error.is_none(), "{:?}", result.error);
        let chosen = "2024-03-01 00:30:00+09:00";
        let preview = prepare(vec![photo.clone()], Base::Exact(chosen.into()), -60).unwrap();
        assert_eq!(preview.items.len(), 1);
        let expected = date_ticks("2024-02-29 14:30:00Z", None).unwrap();
        let result = apply(preview.items);
        assert_eq!(result.count, 1, "{:?}", result.errors);
        assert_eq!(fs::metadata(&photo).unwrap().last_write_time(), expected);
        let stale = prepare(vec![photo.clone()], Base::Modified, 1).unwrap();
        let updated = prepare(vec![photo.clone()], Base::Modified, 2).unwrap();
        assert_eq!(apply(updated.items).count, 1);
        assert_eq!(apply(stale.items).errors.len(), 1);
        let result = execute(root, Request::Undo, Options::default());
        assert!(result.error.is_none(), "{:?}", result.error);
        let metadata = fs::metadata(&source).unwrap();
        assert_eq!(
            metadata.last_write_time(),
            expected + 2 * TICKS_PER_MINUTE as u64
        );
        assert_eq!(metadata.creation_time(), created);
        assert_eq!(fs::read(&source).unwrap(), b"image bytes");
    }

    #[test]
    fn capture_offset_and_inline_offset_allow_leap_days() {
        let before = date_ticks("2024:02:29 22:03:59", Some("-03:30")).unwrap();
        let after = date_ticks("2024-03-01T01:33:59Z", None).unwrap();
        assert_eq!(before, after);
        assert!(date_ticks("2023-02-29T01:33:59Z", None).is_err());
        assert!(date_ticks("2024-02-29T01:33:59+25:00", None).is_err());
    }
}
