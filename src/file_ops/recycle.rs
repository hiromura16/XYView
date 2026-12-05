use super::*;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IBindCtx,
};
use windows::Win32::UI::Shell::{
    BHID_Transfer, FOLDERID_RecycleBinFolder, IShellItem, ITransferSource, KF_FLAG_DEFAULT,
    SHCreateItemFromParsingName, SHGetKnownFolderItem, TSF_NORMAL,
};
use windows::core::PCWSTR;

pub(super) fn recycle(sources: Vec<PathBuf>, report: &mut Report) -> io::Result<()> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }.map_err(win_error)?;
    let _apartment = Apartment;
    let bin: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None) }
            .map_err(win_error)?;
    let mut first_error = None;
    let mut failures = 0;
    for source in sources {
        match recycle_file(&source, &bin) {
            Ok(()) => report.recycled.push(source),
            Err(error) => {
                failures += 1;
                first_error.get_or_insert_with(|| format!("{} · {error}", source.display()));
            }
        }
    }
    if let Some(error) = first_error {
        return Err(io::Error::other(format!(
            "{failures} 件を移動できませんでした。{error}"
        )));
    }
    Ok(())
}

fn recycle_file(source: &Path, bin: &IShellItem) -> io::Result<()> {
    let absolute = std::path::absolute(source)?;
    if crate::network::is_unc(&absolute) {
        return Err(network_error());
    }
    if !fs::symlink_metadata(source)?.file_type().is_file() {
        return Err(io::Error::other("通常のファイルを選んでください"));
    }
    let wide: Vec<_> = absolute.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut volume = [0u16; 260];
    unsafe { GetVolumePathNameW(PCWSTR(wide.as_ptr()), &mut volume) }.map_err(win_error)?;
    const DRIVE_REMOTE: u32 = 4;
    if unsafe { GetDriveTypeW(PCWSTR(volume.as_ptr())) } == DRIVE_REMOTE {
        return Err(network_error());
    }
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>) }
            .map_err(win_error)?;
    let parent = unsafe { item.GetParent() }.map_err(win_error)?;
    let transfer: ITransferSource =
        unsafe { parent.BindToHandler(None::<&IBindCtx>, &BHID_Transfer) }.map_err(win_error)?;
    // RecycleItem is the Shell's recycle-only operation.
    unsafe { transfer.RecycleItem(&item, bin, TSF_NORMAL.0 as u32) }.map_err(win_error)?;
    match fs::symlink_metadata(source) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(io::Error::other("ファイルは元の場所にあります")),
    }
}

fn network_error() -> io::Error {
    io::Error::other(
        "ネットワーク共有にはWindowsのごみ箱を使えません。「廃棄保管へ移動」を選んでください",
    )
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_recycles_a_local_file_and_reports_failed_items_separately() {
        let Some(root) = std::env::var_os("XYVIEW_TEST_RECYCLE").map(PathBuf::from) else {
            return;
        };
        let dir = tempfile::tempdir_in(&root).unwrap();
        let source = dir
            .path()
            .join(format!("XYView-ごみ箱-{:016x}.jpg", fastrand::u64(..)));
        fs::write(&source, b"XYView recycle test").unwrap();
        let mut report = Report::default();
        let error = recycle(
            vec![dir.path().join("missing.jpg"), source.clone()],
            &mut report,
        )
        .unwrap_err();
        assert_eq!(report.recycled, [source.clone()], "{error}");
        assert!(!source.exists());
    }

    #[test]
    fn network_share_file_stays_in_place_when_recycle_is_unavailable() {
        let Some(root) = std::env::var_os("XYVIEW_TEST_QUARANTINE_SHARE").map(PathBuf::from) else {
            return;
        };
        let temp = tempfile::NamedTempFile::new_in(root).unwrap();
        fs::write(temp.path(), b"XYView network recycle test").unwrap();
        let mut report = Report::default();
        let error = recycle(vec![temp.path().to_path_buf()], &mut report).unwrap_err();
        assert!(error.to_string().contains("ネットワーク共有"), "{error}");
        assert!(report.recycled.is_empty());
        assert_eq!(
            fs::read(temp.path()).unwrap(),
            b"XYView network recycle test"
        );
    }
}
