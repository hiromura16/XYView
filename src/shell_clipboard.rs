use std::ffi::OsString;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::ptr::NonNull;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::{CFSTR_PREFERREDDROPEFFECT, DROPFILES, DragQueryFileW, HDROP};

const FILE_DROP: u32 = CF_HDROP.0 as u32;
const MAX_LIST_BYTES: usize = 64 * 1024 * 1024;

struct Open;

impl Open {
    fn new(window: Option<HWND>) -> io::Result<Self> {
        unsafe { OpenClipboard(window) }.map_err(io::Error::other)?;
        Ok(Self)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

struct Memory(HGLOBAL);

impl Memory {
    fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let memory =
            Self(unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(io::Error::other)?);
        let data =
            NonNull::new(unsafe { GlobalLock(memory.0) }).ok_or_else(io::Error::last_os_error)?;
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.as_ptr().cast(), bytes.len());
            let _ = GlobalUnlock(memory.0);
        }
        Ok(memory)
    }

    fn publish(self, format: u32) -> io::Result<()> {
        unsafe { SetClipboardData(format, Some(HANDLE(self.0.0))) }.map_err(io::Error::other)?;
        // Windows owns and frees the allocation after SetClipboardData succeeds.
        std::mem::forget(self);
        Ok(())
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

fn encode(paths: &[PathBuf]) -> io::Result<Vec<u8>> {
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "貼り付けるファイルがありません",
        ));
    }
    // DROPFILES contains a DWORD offset, a POINT, and two BOOLs.
    let mut bytes = Vec::new();
    for value in [size_of::<DROPFILES>() as u32, 0, 0, 0, 1] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain(Some(0)) {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        if bytes.len() > MAX_LIST_BYTES {
            return Err(io::Error::other(
                "クリップボードへ渡すファイル一覧が大きすぎます",
            ));
        }
    }
    bytes.extend_from_slice(&[0, 0]);
    Ok(bytes)
}

fn decode_drop(handle: HANDLE) -> Vec<PathBuf> {
    let bytes = unsafe { GlobalSize(HGLOBAL(handle.0)) };
    if !(size_of::<DROPFILES>()..=MAX_LIST_BYTES).contains(&bytes) {
        return Vec::new();
    }
    let drop = HDROP(handle.0);
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    let mut paths = Vec::new();
    for index in 0..count.min((MAX_LIST_BYTES / 12) as u32) {
        let length = unsafe { DragQueryFileW(drop, index, None) };
        if length == 0 || length > 32_767 {
            continue;
        }
        let mut wide = vec![0u16; (length + 1) as usize];
        if unsafe { DragQueryFileW(drop, index, Some(&mut wide)) } == length {
            wide.truncate(length as usize);
            let path = PathBuf::from(OsString::from_wide(&wide));
            if path.is_absolute() {
                paths.push(path);
            }
        }
    }
    paths
}

pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub fn has_files() -> bool {
    unsafe { IsClipboardFormatAvailable(FILE_DROP) }.is_ok()
}

pub(crate) fn drop_preference_format() -> io::Result<FORMATETC> {
    let format = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    if format == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(FORMATETC {
        cfFormat: format as u16,
        dwAspect: DVASPECT_CONTENT.0 as u32,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    })
}

pub(crate) fn set_drop_preference(data: &IDataObject, effect: DROPEFFECT) -> io::Result<()> {
    let format = drop_preference_format()?;
    let memory = Memory::from_bytes(&effect.0.to_le_bytes())?;
    let medium = STGMEDIUM {
        tymed: format.tymed,
        u: STGMEDIUM_0 { hGlobal: memory.0 },
        ..Default::default()
    };
    unsafe { data.SetData(&format, &medium, true)? };
    // The data object owns the HGLOBAL after a successful transfer.
    std::mem::forget(memory);
    Ok(())
}

pub fn write(window: HWND, paths: &[PathBuf], cut: bool) -> io::Result<u32> {
    write_files(window, paths, cut, None)
}

pub fn rewrite_cut(window: HWND, expected: u32, paths: &[PathBuf]) -> io::Result<u32> {
    write_files(window, paths, true, Some(expected))
}

fn write_files(
    window: HWND,
    paths: &[PathBuf],
    cut: bool,
    expected: Option<u32>,
) -> io::Result<u32> {
    let files = Memory::from_bytes(&encode(paths)?)?;
    let effect = if cut {
        DROPEFFECT_MOVE.0
    } else {
        DROPEFFECT_COPY.0
    };
    let effect = Memory::from_bytes(&effect.to_le_bytes())?;
    let preferred = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    if preferred == 0 {
        return Err(io::Error::last_os_error());
    }
    let clipboard = Open::new(Some(window))?;
    if expected.is_some_and(|expected| expected != sequence()) {
        return Err(io::Error::other("クリップボードが更新されました"));
    }
    unsafe { EmptyClipboard() }.map_err(io::Error::other)?;
    files.publish(FILE_DROP)?;
    effect.publish(preferred)?;
    drop(clipboard);
    Ok(sequence())
}

pub fn read() -> Option<(Vec<PathBuf>, bool)> {
    let _clipboard = Open::new(None).ok()?;
    let handle = unsafe { GetClipboardData(FILE_DROP) }.ok()?;
    let paths = decode_drop(handle);
    if paths.is_empty() {
        return None;
    }
    let preferred = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    let cut = if preferred == 0 {
        false
    } else {
        unsafe { GetClipboardData(preferred) }
            .ok()
            .is_some_and(|effect| {
                let effect = HGLOBAL(effect.0);
                if unsafe { GlobalSize(effect) } < size_of::<u32>() {
                    return false;
                }
                let Some(data) = NonNull::new(unsafe { GlobalLock(effect) }) else {
                    return false;
                };
                let value = unsafe { data.as_ptr().cast::<u32>().read_unaligned() };
                let _ = unsafe { GlobalUnlock(effect) };
                value & DROPEFFECT_MOVE.0 != 0 && value & DROPEFFECT_COPY.0 == 0
            })
    };
    Some((paths, cut))
}

pub fn clear_if_current(window: HWND, expected: u32) {
    if let Ok(_clipboard) = Open::new(Some(window)) {
        if sequence() == expected {
            let _ = unsafe { EmptyClipboard() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_file_drop_preserves_spaces_and_unicode() {
        let paths = [
            PathBuf::from(r"D:\写真\配布 用.jpg"),
            PathBuf::from(r"C:\撮影\昆虫画像.ARW"),
        ];
        let memory = Memory::from_bytes(&encode(&paths).unwrap()).unwrap();
        assert_eq!(decode_drop(HANDLE(memory.0.0)), paths);
    }
}
