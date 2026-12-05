use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::NonNull;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{IBindCtx, IDataObject};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, IDropSource, OleInitialize, OleUninitialize,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, IDataObjectAsyncCapability, ILCreateFromPathW, ILFree,
    SHCreateShellItemArrayFromIDLists, SHDoDragDrop,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, GetWindowRect, PostMessageW, SM_SWAPBUTTON, WM_LBUTTONUP,
    WM_RBUTTONUP,
};
use windows::core::{Interface, PCWSTR};

pub(crate) enum Pointer {
    Released,
    Inside,
    Outside,
}

pub(crate) fn client_cursor(hwnd: HWND) -> Option<POINT> {
    let mut cursor = POINT::default();
    unsafe {
        GetCursorPos(&mut cursor).ok()?;
        ScreenToClient(hwnd, &mut cursor)
            .as_bool()
            .then_some(cursor)
    }
}

pub(crate) fn pointer(hwnd: HWND) -> io::Result<Pointer> {
    let button = if primary_button_swapped() {
        VK_RBUTTON
    } else {
        VK_LBUTTON
    };
    if unsafe { GetAsyncKeyState(i32::from(button.0)) } >= 0 {
        return Ok(Pointer::Released);
    }
    let mut point = POINT::default();
    let mut window = RECT::default();
    unsafe {
        GetCursorPos(&mut point)?;
        GetWindowRect(hwnd, &mut window)?;
    }
    if point.x >= window.left
        && point.x < window.right
        && point.y >= window.top
        && point.y < window.bottom
    {
        Ok(Pointer::Inside)
    } else {
        Ok(Pointer::Outside)
    }
}

fn primary_button_swapped() -> bool {
    unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 }
}

struct Ole;

impl Ole {
    fn initialize() -> io::Result<Self> {
        unsafe { OleInitialize(None)? };
        Ok(Self)
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        unsafe { OleUninitialize() };
    }
}

struct ShellId(NonNull<ITEMIDLIST>);

impl Drop for ShellId {
    fn drop(&mut self) {
        unsafe { ILFree(Some(self.0.as_ptr())) };
    }
}

fn file_data(paths: &[PathBuf]) -> io::Result<IDataObject> {
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ファイルが選択されていません",
        ));
    }
    let ids = paths
        .iter()
        .map(|path| {
            let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            NonNull::new(unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) })
                .map(ShellId)
                .ok_or_else(|| io::Error::other("Windowsに渡せないファイルがあります"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let pointers: Vec<_> = ids.iter().map(|id| id.0.as_ptr().cast_const()).collect();
    let items = unsafe { SHCreateShellItemArrayFromIDLists(&pointers)? };
    Ok(unsafe { items.BindToHandler(None::<&IBindCtx>, &BHID_DataObject)? })
}

pub(crate) struct DropResult {
    operation: Option<IDataObjectAsyncCapability>,
    _ole: Ole,
}

impl DropResult {
    pub(crate) fn in_progress(&self) -> bool {
        self.operation
            .as_ref()
            .and_then(|operation| unsafe { operation.InOperation() }.ok())
            .is_some_and(|active| active.as_bool())
    }
}

pub(crate) fn drag(hwnd: HWND, paths: &[PathBuf], allowed: DROPEFFECT) -> io::Result<DropResult> {
    let ole = Ole::initialize()?;
    let data = file_data(paths)?;
    set_preferred_effect(&data, allowed)?;
    let result = unsafe { SHDoDragDrop(Some(hwnd), &data, None::<&IDropSource>, allowed) };
    // The native drag loop consumes the release before winit can clear its pressed button.
    let released = if primary_button_swapped() {
        WM_RBUTTONUP
    } else {
        WM_LBUTTONUP
    };
    let _ = unsafe { PostMessageW(Some(hwnd), released, WPARAM(0), LPARAM(0)) };
    result?;
    Ok(DropResult {
        operation: data.cast().ok(),
        _ole: ole,
    })
}

fn set_preferred_effect(data: &IDataObject, allowed: DROPEFFECT) -> io::Result<()> {
    let preferred = if allowed.0 & DROPEFFECT_COPY.0 != 0 {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_MOVE
    };
    crate::shell_clipboard::set_drop_preference(data, preferred)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{CF_HDROP, ReleaseStgMedium};
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

    #[test]
    fn file_drop_exports_real_paths_from_multiple_folders() {
        let temp = tempfile::tempdir().unwrap();
        let other = temp.path().join("撮影");
        std::fs::create_dir(&other).unwrap();
        let paths = [temp.path().join("first.png"), other.join("二枚目.jpg")];
        for path in &paths {
            std::fs::write(path, b"fixture").unwrap();
        }
        let _ole = Ole::initialize().unwrap();
        let data = file_data(&paths).unwrap();
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            dwAspect: DVASPECT_CONTENT.0 as u32,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
            ..Default::default()
        };
        let mut medium = unsafe { data.GetData(&format) }.expect("CF_HDROP supported");
        let handle = unsafe { HDROP(medium.u.hGlobal.0) };
        let count = unsafe { DragQueryFileW(handle, u32::MAX, None) };
        let mut dropped = Vec::new();
        for index in 0..count {
            let length = unsafe { DragQueryFileW(handle, index, None) };
            let mut buffer = vec![0; length as usize + 1];
            unsafe { DragQueryFileW(handle, index, Some(&mut buffer)) };
            dropped.push(String::from_utf16_lossy(&buffer[..length as usize]));
        }
        unsafe { ReleaseStgMedium(&mut medium) };
        assert_eq!(dropped.len(), paths.len());
        for path in &paths {
            assert!(
                dropped.iter().any(|entry| {
                    std::fs::canonicalize(entry).ok() == std::fs::canonicalize(path).ok()
                }),
                "missing {} from {dropped:?}",
                path.display(),
            );
        }
    }

    #[test]
    fn explorer_receives_copy_as_the_preferred_drop_effect() {
        let temp = tempfile::tempdir().unwrap();
        let photo = temp.path().join("fixture.png");
        std::fs::write(&photo, b"fixture").unwrap();
        let _ole = Ole::initialize().unwrap();
        let data = file_data(&[photo]).unwrap();
        let format = crate::shell_clipboard::drop_preference_format().unwrap();
        for (allowed, expected) in [
            (DROPEFFECT_COPY | DROPEFFECT_MOVE, DROPEFFECT_COPY),
            (DROPEFFECT_MOVE, DROPEFFECT_MOVE),
        ] {
            set_preferred_effect(&data, allowed).unwrap();
            let mut medium = unsafe { data.GetData(&format) }.unwrap();
            let handle = unsafe { medium.u.hGlobal };
            let bytes = NonNull::new(unsafe { GlobalLock(handle) }).unwrap();
            let actual = unsafe { bytes.as_ptr().cast::<u32>().read_unaligned() };
            let _ = unsafe { GlobalUnlock(handle) };
            unsafe { ReleaseStgMedium(&mut medium) };
            assert_eq!(actual, expected.0);
        }
    }
}
