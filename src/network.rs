use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf, Prefix};
use windows::Win32::NetworkManagement::NetManagement::NetApiBufferFree;
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, NetShareEnum, SHARE_INFO_1, STYPE_DISKTREE, STYPE_MASK, STYPE_SPECIAL,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_NetworkFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
    SHCreateItemFromParsingName, SHGetKnownFolderItem, SIGDN_DESKTOPABSOLUTEPARSING,
};
use windows::core::PCWSTR;

pub const ROOT: &str = "::XYView.Network";
const DRIVE_REMOTE: u32 = 4;

pub fn unc_path(value: &str) -> Option<PathBuf> {
    let value = value.trim().replace('/', "\\");
    let value = if let Some(tail) = value.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{tail}")
    } else {
        value
    };
    let rest = value.strip_prefix("\\\\")?.trim_end_matches('\\');
    if rest.is_empty()
        || rest.split('\\').any(|part| {
            part.is_empty()
                || part == "."
                || part == ".."
                || part
                    .chars()
                    .any(|ch| ch.is_control() || "<>:\"|?*".contains(ch))
        })
    {
        return None;
    }
    Some(PathBuf::from(format!("\\\\{rest}")))
}

pub fn is_server(path: &Path) -> bool {
    path.to_str()
        .and_then(|name| name.strip_prefix("\\\\"))
        .is_some_and(|name| {
            let host = name.trim_end_matches('\\');
            !host.is_empty() && host != "." && host != ".." && !host.contains(['\\', '/', '?'])
        })
}

pub fn is_unc(path: &Path) -> bool {
    is_server(path)
        || matches!(path.components().next(), Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
}

pub fn display_name(path: &Path) -> std::borrow::Cow<'_, str> {
    if let Some(name) = path.file_name() {
        return name.to_string_lossy();
    }
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next()
        && let Prefix::UNC(_, share) | Prefix::VerbatimUNC(_, share) = prefix.kind()
    {
        return share.to_string_lossy();
    }
    path.as_os_str().to_string_lossy()
}

pub fn discover(drives: &[PathBuf]) -> Vec<PathBuf> {
    let mut paths = drives
        .iter()
        .filter(|drive| {
            let name = wide(drive);
            (unsafe { GetDriveTypeW(PCWSTR(name.as_ptr())) }) == DRIVE_REMOTE
        })
        .cloned()
        .collect::<Vec<_>>();
    if let Some(discovered) = shell_children(None) {
        paths.extend(discovered);
    }
    sort_unique(&mut paths);
    paths
}

pub fn server_shares(path: &Path) -> Option<Vec<PathBuf>> {
    let mut children = smb_shares(path).or_else(|| shell_children(Some(path)))?;
    children.retain(|child| !is_server(child));
    sort_unique(&mut children);
    Some(children)
}

struct ShareBuffer(*mut u8);

impl Drop for ShareBuffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { NetApiBufferFree(Some(self.0.cast())) };
        }
    }
}

fn smb_shares(server: &Path) -> Option<Vec<PathBuf>> {
    let server_name = wide(server);
    let mut entries = 0;
    let mut total = 0;
    let mut buffer = ShareBuffer(std::ptr::null_mut());
    let status = unsafe {
        NetShareEnum(
            PCWSTR(server_name.as_ptr()),
            1,
            &mut buffer.0,
            u32::MAX,
            &mut entries,
            &mut total,
            None,
        )
    };
    if status != 0 {
        return None;
    }
    if entries == 0 || buffer.0.is_null() {
        return Some(Vec::new());
    }
    // Windows allocates an array of SHARE_INFO_1 records for level 1. The guard owns it.
    let shares =
        unsafe { std::slice::from_raw_parts(buffer.0.cast::<SHARE_INFO_1>(), entries as usize) };
    Some(
        shares
            .iter()
            .filter_map(|share| {
                let kind = share.shi1_type.0;
                if kind & STYPE_MASK.0 != STYPE_DISKTREE.0
                    || kind & STYPE_SPECIAL.0 != 0
                    || share.shi1_netname.is_null()
                {
                    return None;
                }
                let name = unsafe { share.shi1_netname.as_wide() };
                if name.last() == Some(&(b'$' as u16)) {
                    return None;
                }
                Some(server.join(OsString::from_wide(name)))
            })
            .collect(),
    )
}

pub fn sort_unique(paths: &mut Vec<PathBuf>) {
    paths.sort_by_cached_key(|path| path.to_string_lossy().to_lowercase());
    paths.dedup_by(|left, right| {
        left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
    });
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn shell_children(server: Option<&Path>) -> Option<Vec<PathBuf>> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let _apartment = Apartment;
        let parent: IShellItem = if let Some(server) = server {
            let value = wide(server);
            SHCreateItemFromParsingName(PCWSTR(value.as_ptr()), None::<&IBindCtx>).ok()?
        } else {
            SHGetKnownFolderItem(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None).ok()?
        };
        let list: IEnumShellItems = parent
            .BindToHandler(None::<&IBindCtx>, &BHID_EnumItems)
            .ok()?;
        let mut paths = Vec::new();
        loop {
            let mut items = [None];
            let mut fetched = 0;
            if list.Next(&mut items, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let [Some(item)] = items else { break };
            if let Ok(name) = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) {
                if !name.is_null() {
                    let path = PathBuf::from(OsString::from_wide(name.as_wide()));
                    CoTaskMemFree(Some(name.0.cast()));
                    if is_unc(&path) {
                        paths.push(path);
                    }
                }
            }
        }
        Some(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_servers_shares_and_extended_unc_paths() {
        assert!(is_server(&unc_path("//Studio/").unwrap()));
        let share = unc_path(r"\\?\UNC\Studio\写真\春").unwrap();
        assert_eq!(share, PathBuf::from(r"\\Studio\写真\春"));
        assert!(is_unc(&share) && !is_server(&share));
        assert!(unc_path(r"\\.\C:").is_none());
        assert!(unc_path(r"C:\写真").is_none());
        assert!(unc_path(r"\\Studio\\写真").is_none());
    }

    #[test]
    fn lists_a_windows_server_share() {
        let Ok(expected) = std::env::var("XYVIEW_TEST_SHARE_NAME") else {
            return;
        };
        let server = Path::new(r"\\localhost");
        let shares = server_shares(server).expect("Windows share listing was not available");
        assert!(
            shares
                .iter()
                .any(|path| display_name(path).eq_ignore_ascii_case(&expected)),
            "expected a visible shared directory among {} results",
            shares.len()
        );
    }
}
