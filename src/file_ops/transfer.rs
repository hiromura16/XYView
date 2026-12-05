use super::*;
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use windows::Win32::Foundation::GENERIC_READ;
use windows::core::PCWSTR;

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct StagedCopy {
    pub(super) path: PathBuf,
    source: Stamp,
    destination: Stamp,
}

#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
struct Stamp {
    length: u64,
    modified: u64,
}

impl Stamp {
    fn read(file: &File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            length: meta.file_size(),
            modified: meta.last_write_time(),
        })
    }
}

pub(super) struct Transfer {
    pub(super) record: StagedCopy,
    pub(super) source: File,
    pub(super) destination: File,
    // Retain read locks on the alternate streams until the original has been removed.
    _streams: Vec<File>,
    _temporary: tempfile::TempDir,
}

impl Transfer {
    pub(super) fn stage(moved: &Move) -> io::Result<Self> {
        let original = open_data(&moved.source, false)?;
        if identity(&original)? != moved.id {
            return Err(changed_source());
        }
        if original.metadata()?.permissions().readonly() {
            return Err(io::Error::other(
                "読み取り専用ファイルは別ドライブへ移動できません",
            ));
        }
        let source_stamp = Stamp::read(&original)?;
        let (temporary, path) = stage_copy(&moved.source, &moved.destination)?;
        drop(original);

        let mut source = open_data(&moved.source, true)?;
        let mut destination = open_data(&path, true)?;
        if identity(&source)? != moved.id || Stamp::read(&source)? != source_stamp {
            return Err(changed_source());
        }
        let streams = verify_contents(&moved.source, &mut source, &path, &mut destination)?;
        let record = StagedCopy {
            path,
            source: source_stamp,
            destination: Stamp::read(&destination)?,
        };
        Ok(Self {
            _temporary: temporary,
            record,
            source,
            destination,
            _streams: streams,
        })
    }
}

pub(super) fn copy_verified(
    source: &Path,
    destination: &Path,
    expected: &Identity,
) -> io::Result<()> {
    let mut original = open_data(source, false)?;
    if &identity(&original)? != expected {
        return Err(changed_source());
    }
    let (_temporary, path) = stage_copy(source, destination)?;
    let mut copy = open_data(&path, true)?;
    let _streams = verify_contents(source, &mut original, &path, &mut copy)?;
    rename(&copy, destination)
}

fn stage_copy(source: &Path, destination: &Path) -> io::Result<(tempfile::TempDir, PathBuf)> {
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("移動先フォルダがありません"))?;
    let temporary = tempfile::Builder::new()
        .prefix(".xyview-transfer-")
        .tempdir_in(parent)?;
    let path = temporary.path().join("file");
    copy_file(source, &path)?;
    let permissions = fs::metadata(&path)?.permissions();
    if permissions.readonly() {
        let mut writable = permissions.clone();
        writable.set_readonly(false);
        fs::set_permissions(&path, writable)?;
    }
    OpenOptions::new().write(true).open(&path)?.sync_all()?;
    if permissions.readonly() {
        fs::set_permissions(&path, permissions)?;
    }
    Ok((temporary, path))
}
impl StagedCopy {
    pub(super) fn complete(&self, moved: &Move) -> io::Result<()> {
        let mut source = open_data(&moved.source, true)?;
        let mut destination = open_data(&moved.destination, true)?;
        if identity(&source)? != moved.id
            || !identity(&destination)?.same_file(moved.result_identity())
            || Stamp::read(&source)? != self.source
            || Stamp::read(&destination)? != self.destination
        {
            return Err(io::Error::other(
                "中断後にファイルが変わったため、移動元と移動先を保持しました",
            ));
        }
        let _streams = verify_contents(
            &moved.source,
            &mut source,
            &moved.destination,
            &mut destination,
        )?;
        unlink(&source)
    }

    pub(super) fn clean(&self, expected: &Identity) -> io::Result<()> {
        // Only remove the exact staging file from this operation and its empty temporary directory.
        if occupies(&self.path, expected)? {
            let file = open_data(&self.path, true)?;
            if &identity(&file)? != expected {
                return Err(changed_source());
            }
            unlink(&file)?;
        }
        if let Some(parent) = self.path.parent() {
            let _ = fs::remove_dir(parent);
        }
        Ok(())
    }
}

fn changed_source() -> io::Error {
    io::Error::other("移動元が変わったため、ファイルを移動できません")
}

fn open_data(path: &Path, mutate: bool) -> io::Result<File> {
    let access = GENERIC_READ.0 | if mutate { DELETE.0 } else { 0 };
    let file = OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    check_regular(&file)?;
    Ok(file)
}

fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe { CopyFileW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), true) }.map_err(win_error)
}

pub(super) fn unlink(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(win_error)
}

fn verify_contents(
    from: &Path,
    source: &mut File,
    to: &Path,
    destination: &mut File,
) -> io::Result<Vec<File>> {
    let source_streams = streams(source)?;
    let destination_streams = streams(destination)?;
    if source_streams != destination_streams {
        return Err(io::Error::other(
            "移動先でファイルの追加データを保持できません",
        ));
    }
    compare_stream(source, destination)?;
    let mut locks = Vec::new();
    for name in source_streams {
        let open = |path: &Path| {
            let mut name_path = path.as_os_str().to_owned();
            name_path.push(&name);
            OpenOptions::new()
                .read(true)
                .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
                .open(name_path)
        };
        let mut input = open(from)?;
        let mut output = open(to)?;
        compare_stream(&mut input, &mut output)?;
        locks.push(input);
        locks.push(output);
    }
    Ok(locks)
}

fn compare_stream(source: &mut File, destination: &mut File) -> io::Result<()> {
    source.seek(SeekFrom::Start(0))?;
    destination.seek(SeekFrom::Start(0))?;
    let mut left = vec![0u8; 256 * 1024];
    let mut right = vec![0u8; left.len()];
    loop {
        let read = source.read(&mut left)?;
        destination.read_exact(&mut right[..read])?;
        if left[..read] != right[..read] || read == 0 && destination.read(&mut right[..1])? != 0 {
            return Err(io::Error::other("移動先と移動元の内容が一致しません"));
        }
        if read == 0 {
            return Ok(());
        }
    }
}

fn streams(file: &File) -> io::Result<Vec<OsString>> {
    let mut capacity = 4096;
    loop {
        let mut buffer = vec![0u64; capacity / size_of::<u64>()];
        let result = unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                FileStreamInfo,
                buffer.as_mut_ptr().cast(),
                capacity as u32,
            )
        };
        match result.map_err(win_error) {
            Ok(()) => {
                let bytes =
                    unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), capacity) };
                return parse_streams(bytes);
            }
            // The volume may have no named streams.
            Err(error) if matches!(error.raw_os_error(), Some(1 | 38 | 50 | 87)) => {
                return Ok(Vec::new());
            }
            Err(error)
                if matches!(error.raw_os_error(), Some(122 | 234)) && capacity < 1024 * 1024 =>
            {
                capacity *= 2
            }
            Err(error) => return Err(error),
        }
    }
}

fn parse_streams(mut bytes: &[u8]) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    let offset = offset_of!(FILE_STREAM_INFO, StreamName);
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "追加データの一覧を読み込めません",
        )
    };
    loop {
        let field = |range: std::ops::Range<usize>| -> io::Result<usize> {
            let bytes: [u8; 4] = bytes
                .get(range)
                .ok_or_else(invalid)?
                .try_into()
                .map_err(|_| invalid())?;
            Ok(u32::from_le_bytes(bytes) as usize)
        };
        let next = field(0..4)?;
        let length = field(4..8)?;
        let end = offset.checked_add(length).ok_or_else(invalid)?;
        let name = bytes.get(offset..end).ok_or_else(invalid)?;
        if length % 2 != 0 || next != 0 && next < end {
            return Err(invalid());
        }
        let wide: Vec<_> = name
            .chunks_exact(2)
            .map(|ch| u16::from_le_bytes([ch[0], ch[1]]))
            .collect();
        let name = OsString::from_wide(&wide);
        if name != "::$DATA" && !name.is_empty() {
            names.push(name);
        }
        if next == 0 {
            names.sort_unstable();
            return Ok(names);
        }
        bytes = bytes.get(next..).ok_or_else(invalid)?;
    }
}
