use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";
const NEWLINE_EXTENSION: &[u8] = b"\x04\xc3\x82";

#[derive(Clone, Copy)]
enum Encoding {
    Utf8 {
        bom: bool,
    },
    Utf16 {
        big_endian: bool,
    },
    #[cfg(windows)]
    Ansi,
}

struct Document {
    encoding: Encoding,
    records: Vec<u8>,
    dos_eof: bool,
}

impl Document {
    fn parse(bytes: Vec<u8>, new_file: bool) -> io::Result<Self> {
        let (encoding, mut records) = if let Some(rest) = bytes.strip_prefix(UTF8_BOM) {
            (Encoding::Utf8 { bom: true }, rest.to_vec())
        } else if let Some(rest) = bytes
            .strip_prefix(b"\xff\xfe")
            .or_else(|| bytes.strip_prefix(b"\xfe\xff"))
        {
            let big_endian = bytes[0] == 0xfe;
            if rest.len() % 2 != 0 {
                return Err(invalid_encoding());
            }
            let units: Vec<_> = rest
                .chunks_exact(2)
                .map(|unit| {
                    let bytes = [unit[0], unit[1]];
                    if big_endian {
                        u16::from_be_bytes(bytes)
                    } else {
                        u16::from_le_bytes(bytes)
                    }
                })
                .collect();
            let text = String::from_utf16(&units).map_err(|_| invalid_encoding())?;
            (Encoding::Utf16 { big_endian }, text.into_bytes())
        } else {
            #[cfg(windows)]
            let legacy =
                !new_file && std::str::from_utf8(&bytes).is_err() && !has_utf8_text(&bytes);
            #[cfg(windows)]
            if legacy {
                (Encoding::Ansi, bytes)
            } else {
                (Encoding::Utf8 { bom: new_file }, bytes)
            }
            #[cfg(not(windows))]
            (Encoding::Utf8 { bom: new_file }, bytes)
        };
        let dos_eof = records.last() == Some(&0x1a);
        if dos_eof {
            records.pop();
        }
        Ok(Self {
            encoding,
            records,
            dos_eof,
        })
    }

    fn into_bytes(self) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        if let Encoding::Utf16 { big_endian } = self.encoding {
            let text = std::str::from_utf8(&self.records).map_err(|_| invalid_encoding())?;
            out.extend_from_slice(if big_endian { b"\xfe\xff" } else { b"\xff\xfe" });
            for unit in text.encode_utf16().chain(self.dos_eof.then_some(0x1a)) {
                out.extend_from_slice(&if big_endian {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                });
            }
        } else {
            if matches!(self.encoding, Encoding::Utf8 { bom: true }) {
                out.extend_from_slice(UTF8_BOM);
            }
            out.extend_from_slice(&self.records);
            if self.dos_eof {
                out.push(0x1a);
            }
        }
        Ok(out)
    }
}

impl Encoding {
    fn decode(self, bytes: &[u8]) -> io::Result<Cow<'_, str>> {
        match self {
            #[cfg(windows)]
            Self::Ansi => decode_ansi(bytes).map(Cow::Owned),
            _ => std::str::from_utf8(bytes)
                .map(Cow::Borrowed)
                .map_err(|_| invalid_encoding()),
        }
    }

    fn encode(self, text: &str) -> io::Result<Vec<u8>> {
        match self {
            #[cfg(windows)]
            Self::Ansi => encode_ansi(text),
            _ => Ok(text.as_bytes().to_vec()),
        }
    }

    fn newline_extension(self) -> &'static [u8] {
        #[cfg(windows)]
        if matches!(self, Self::Ansi) {
            return b"\x04\xc2";
        }
        NEWLINE_EXTENSION
    }
}

fn invalid_encoding() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "descript.ionの文字コードを読み取れません",
    )
}

#[cfg(windows)]
fn has_utf8_text(bytes: &[u8]) -> bool {
    let mut unicode = false;
    for record in lines(bytes).filter_map(|(line, _)| Record::parse(line)) {
        for part in [record.name, record.comment] {
            if std::str::from_utf8(part).is_err() {
                return false;
            }
            unicode |= !part.is_ascii();
        }
    }
    unicode
}

#[cfg(windows)]
fn decode_ansi(bytes: &[u8]) -> io::Result<String> {
    use windows::Win32::Globalization::{GetACP, MB_ERR_INVALID_CHARS, MultiByteToWideChar};
    if bytes.is_empty() {
        return Ok(String::new());
    }
    let cp = unsafe { GetACP() };
    let size = unsafe { MultiByteToWideChar(cp, MB_ERR_INVALID_CHARS, bytes, None) };
    if size == 0 {
        return Err(invalid_encoding());
    }
    let mut wide = vec![0; size as usize];
    if unsafe { MultiByteToWideChar(cp, MB_ERR_INVALID_CHARS, bytes, Some(&mut wide)) } != size {
        return Err(invalid_encoding());
    }
    String::from_utf16(&wide).map_err(|_| invalid_encoding())
}

#[cfg(windows)]
fn encode_ansi(text: &str) -> io::Result<Vec<u8>> {
    use windows::Win32::Globalization::{
        CP_UTF8, GetACP, WC_NO_BEST_FIT_CHARS, WideCharToMultiByte,
    };
    use windows::core::PCSTR;
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let cp = unsafe { GetACP() };
    if cp == CP_UTF8 {
        return Ok(text.as_bytes().to_vec());
    }
    let wide: Vec<_> = text.encode_utf16().collect();
    let size =
        unsafe { WideCharToMultiByte(cp, WC_NO_BEST_FIT_CHARS, &wide, None, PCSTR::null(), None) };
    let mut bytes = vec![0; size as usize];
    if size == 0
        || unsafe {
            WideCharToMultiByte(
                cp,
                WC_NO_BEST_FIT_CHARS,
                &wide,
                Some(&mut bytes),
                PCSTR::null(),
                None,
            )
        } != size
        || decode_ansi(&bytes).as_deref().ok() != Some(text)
    {
        return Err(io::Error::other(
            "既存のdescript.ionの文字コードではこの文字を保存できません。UTF-8 BOM付きのファイルへ変換してください",
        ));
    }
    Ok(bytes)
}

fn lines(mut bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        if bytes.is_empty() {
            return None;
        }
        let end = bytes
            .iter()
            .position(|byte| matches!(byte, b'\r' | b'\n'))
            .unwrap_or(bytes.len());
        let newline = match bytes.get(end..) {
            Some(rest) if rest.starts_with(b"\r\n") => 2,
            Some(rest) if !rest.is_empty() => 1,
            _ => 0,
        };
        let line = (&bytes[..end], &bytes[end..end + newline]);
        bytes = &bytes[end + newline..];
        Some(line)
    })
}

struct Record<'a> {
    name: &'a [u8],
    comment: &'a [u8],
    extensions: &'a [u8],
}

impl Record<'_> {
    fn parse(line: &[u8]) -> Option<Record<'_>> {
        let separator = |byte: &u8| matches!(byte, b' ' | b'\t');
        let line = line.trim_ascii_start();
        let (name, rest) = if let Some(quoted) = line.strip_prefix(b"\"") {
            let close = quoted.iter().position(|byte| *byte == b'"')?;
            (&quoted[..close], &quoted[close + 1..])
        } else {
            let split = line.iter().position(separator)?;
            (&line[..split], &line[split..])
        };
        if name.is_empty() || !rest.first().is_some_and(separator) {
            return None;
        }
        let text = &rest[1..];
        let marker = text
            .iter()
            .position(|&byte| byte == 0x04)
            .unwrap_or(text.len());
        Some(Record {
            name,
            comment: &text[..marker],
            extensions: &text[marker..],
        })
    }

    fn extensions(&self) -> impl Iterator<Item = &[u8]> {
        self.extensions.split(|&byte| byte == 0x04).skip(1)
    }
}

fn newline_marker(extension: &[u8]) -> bool {
    extension == b"\xc2" || extension == b"\xc3\x82" || extension == b"\xef\xbf\xbd"
}

fn decode_newlines(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek() {
                Some('n') => {
                    chars.next();
                    decoded.push('\n');
                    continue;
                }
                Some('\\') => {
                    chars.next();
                    decoded.push('\\');
                    continue;
                }
                _ => {}
            }
        }
        decoded.push(ch);
    }
    decoded
}

fn key(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_owned()
    }
}

pub(crate) fn path(source: &Path) -> io::Result<PathBuf> {
    source
        .parent()
        .map(|folder| folder.join("descript.ion"))
        .ok_or_else(|| io::Error::other("コメントの保存先を取得できません"))
}

pub(crate) fn read(source: &Path) -> io::Result<Option<String>> {
    let Some(name) = source.file_name().and_then(|name| name.to_str()) else {
        return Ok(None);
    };
    let bytes = match fs::read(path(source)?) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let document = Document::parse(bytes, false)?;
    let wanted = key(name);
    let mut found = None;
    for (line, _) in lines(&document.records) {
        if let Some(record) = Record::parse(line)
            && document.encoding.decode(record.name).is_ok_and(|name| {
                if cfg!(windows) && name.is_ascii() {
                    name.eq_ignore_ascii_case(&wanted)
                } else {
                    key(&name) == wanted
                }
            })
        {
            let text = document.encoding.decode(record.comment)?;
            found = (!text.is_empty()).then(|| {
                if record.extensions().any(newline_marker) {
                    decode_newlines(&text)
                } else {
                    text.into_owned()
                }
            });
        }
    }
    Ok(found)
}

pub(crate) fn update(
    path: &Path,
    names: &[OsString],
    comment: Option<&str>,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    check()?;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
        options.share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0);
    }
    let mut original = match options.open(path) {
        Ok(file) => {
            file.try_lock()
                .map_err(|_| io::Error::other("別のアプリがdescript.ionを編集中です"))?;
            Some(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if original.is_none() && comment.is_none() {
        return Ok(());
    }
    let mut original_bytes = Vec::new();
    if let Some(file) = &mut original {
        file.read_to_end(&mut original_bytes)?;
    }
    let mut document = Document::parse(original_bytes.clone(), original.is_none())?;
    let mut names = names
        .iter()
        .map(|name| {
            let name = name
                .to_str()
                .filter(|name| !name.chars().any(|ch| ch == '"' || ch.is_control()))
                .ok_or_else(|| io::Error::other("ファイル名をdescript.ionへ保存できません"))?;
            Ok((key(name), (document.encoding.encode(name)?, false)))
        })
        .collect::<io::Result<BTreeMap<_, _>>>()?;
    let comment = comment.map(|text| text.replace("\r\n", "\n").replace('\r', "\n"));
    if comment.as_ref().is_some_and(|text| {
        text.chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
    }) {
        return Err(io::Error::other(
            "コメントに使えない制御文字が含まれています",
        ));
    }
    let multiline = comment.as_ref().is_some_and(|text| text.contains('\n'));
    let comment = comment
        .as_ref()
        .map(|text| {
            if multiline {
                document
                    .encoding
                    .encode(&text.replace('\\', "\\\\").replace('\n', "\\n"))
            } else {
                document.encoding.encode(text)
            }
        })
        .transpose()?;
    let mut output = Vec::with_capacity(document.records.len());
    let newline = lines(&document.records)
        .find_map(|(_, ending)| (!ending.is_empty()).then_some(ending))
        .unwrap_or(b"\r\n");
    for (line, ending) in lines(&document.records) {
        if let Some(record) = Record::parse(line)
            && let Ok(name) = document.encoding.decode(record.name)
            && let Some((_, exists)) = names.get_mut(&key(&name))
        {
            *exists = true;
            let extensions: Vec<_> = record
                .extensions()
                .filter(|extension| !newline_marker(extension))
                .collect();
            if comment.is_some() || !extensions.is_empty() {
                write_record(
                    &mut output,
                    record.name,
                    comment.as_deref().unwrap_or_default(),
                    multiline.then(|| document.encoding.newline_extension()),
                    extensions,
                );
                output.extend_from_slice(ending);
            }
        } else {
            output.extend_from_slice(line);
            output.extend_from_slice(ending);
        }
    }
    if let Some(comment) = &comment {
        for (name, found) in names.into_values() {
            if found {
                continue;
            }
            if !output.is_empty() && !output.ends_with(b"\r") && !output.ends_with(b"\n") {
                output.extend_from_slice(newline);
            }
            write_record(
                &mut output,
                &name,
                comment,
                multiline.then(|| document.encoding.newline_extension()),
                Vec::new(),
            );
            output.extend_from_slice(newline);
        }
    }
    document.records = output;
    if matches!(document.encoding, Encoding::Utf8 { bom: false })
        && original_bytes.is_ascii()
        && !document.records.is_ascii()
    {
        document.encoding = Encoding::Utf8 { bom: true };
    }
    let updated = document.into_bytes()?;
    if updated == original_bytes {
        return Ok(());
    }
    let mut temp = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| io::Error::other("コメントの保存先を取得できません"))?,
    )?;
    temp.write_all(&updated)?;
    temp.as_file().sync_all()?;
    check()?;
    if let Some(original) = original {
        replace(temp, path)?;
        drop(original);
    } else {
        temp.persist_noclobber(path).map_err(|error| error.error)?;
    }
    Ok(())
}

fn write_record(
    output: &mut Vec<u8>,
    name: &[u8],
    comment: &[u8],
    newline: Option<&[u8]>,
    extensions: Vec<&[u8]>,
) {
    if name.contains(&b' ') {
        output.push(b'"');
    }
    output.extend_from_slice(name);
    if name.contains(&b' ') {
        output.push(b'"');
    }
    output.push(b' ');
    output.extend_from_slice(comment);
    if let Some(newline) = newline {
        output.extend_from_slice(newline);
    }
    for extension in extensions {
        output.push(0x04);
        output.extend_from_slice(extension);
    }
}

fn replace(temp: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW};
        use windows::core::PCWSTR;
        let temp = temp.into_temp_path();
        let wide =
            |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain(Some(0)).collect() };
        let destination = wide(path);
        let source = wide(&temp);
        unsafe {
            ReplaceFileW(
                PCWSTR(destination.as_ptr()),
                PCWSTR(source.as_ptr()),
                PCWSTR::null(),
                REPLACE_FILE_FLAGS(0),
                None,
                None,
            )
        }
        .map_err(io::Error::other)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        temp.persist(path).map(|_| ()).map_err(|error| error.error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_quoted_entries_without_losing_foreign_data_or_other_lines() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("同行 写真.jpg");
        let untouched = folder.path().join("他の写真.jpg");
        let file = path(&source).unwrap();
        let mut bytes = UTF8_BOM.to_vec();
        bytes.extend_from_slice("\"同行 写真.jpg\" 前の行\\n次の行".as_bytes());
        bytes.extend_from_slice(b"\x04\xc2\x04!program data\r\n");
        let untouched_line = "他の写真.jpg 手を触れない\u{0004}%keep\r\n".as_bytes();
        bytes.extend_from_slice(untouched_line);
        bytes.push(0x1a);
        fs::write(&file, &bytes).unwrap();
        assert_eq!(read(&source).unwrap().as_deref(), Some("前の行\n次の行"));
        let name = source.file_name().unwrap().to_owned();
        let comment = "東京\\nは文字\n行を変える\\保存";
        update(
            &file,
            std::slice::from_ref(&name),
            Some(comment),
            &|| Ok(()),
        )
        .unwrap();
        assert_eq!(read(&source).unwrap().as_deref(), Some(comment));
        assert_eq!(read(&untouched).unwrap().as_deref(), Some("手を触れない"));
        let changed = fs::read(&file).unwrap();
        assert!(changed.starts_with(UTF8_BOM));
        assert!(changed.ends_with(&[0x1a]));
        assert!(
            changed
                .windows(untouched_line.len())
                .any(|line| line == untouched_line)
        );
        assert!(
            changed
                .windows(b"\x04!program data".len())
                .any(|line| line == b"\x04!program data")
        );
        update(&file, &[name], None, &|| Ok(())).unwrap();
        assert_eq!(read(&source).unwrap(), None);
        assert!(
            fs::read(file)
                .unwrap()
                .windows(b"\x04!program data".len())
                .any(|line| line == b"\x04!program data")
        );
    }

    #[test]
    fn keeps_utf16_byte_order_and_other_records() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("旅.jpg");
        let file = path(&source).unwrap();
        let both = "旅.jpg 旧コメント\r隣.jpg 残す情報\r";
        let write = |big| {
            let marker = if big { b"\xfe\xff" } else { b"\xff\xfe" };
            let mut bytes = marker.to_vec();
            for unit in both.encode_utf16() {
                bytes.extend_from_slice(&if big {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                });
            }
            fs::write(&file, bytes).unwrap();
            update(
                &file,
                &[source.file_name().unwrap().to_owned()],
                Some("星空🌟"),
                &|| Ok(()),
            )
            .unwrap();
            assert_eq!(read(&source).unwrap().as_deref(), Some("星空🌟"));
            assert_eq!(
                read(&folder.path().join("隣.jpg")).unwrap().as_deref(),
                Some("残す情報")
            );
            assert!(fs::read(&file).unwrap().starts_with(marker));
        };
        write(false);
        write(true);
    }

    #[cfg(windows)]
    #[test]
    fn updates_a_hidden_legacy_document_with_raw_multiline_marker() {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};
        use windows::core::PCWSTR;
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("old name.jpg");
        let file = path(&source).unwrap();
        fs::write(&file, b"\"old name.jpg\" one\\ntwo\x04\xc2\r\n").unwrap();
        let wide: Vec<_> = file.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_ATTRIBUTE_HIDDEN) }.unwrap();
        assert_eq!(read(&source).unwrap().as_deref(), Some("one\ntwo"));
        update(
            &file,
            &[source.file_name().unwrap().to_owned()],
            Some("three\nfour"),
            &|| Ok(()),
        )
        .unwrap();
        assert_eq!(read(&source).unwrap().as_deref(), Some("three\nfour"));
        assert!(fs::read(&file).unwrap().ends_with(b"\x04\xc2\r\n"));
        assert_ne!(
            fs::metadata(file).unwrap().file_attributes() & FILE_ATTRIBUTE_HIDDEN.0,
            0
        );
    }
}
