use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyW,
    RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::{PCWSTR, w};

const ROOT: &str = r"Software\Classes";
const VERB: &str = r"shell\XYView.Open";
const OWNER: &str = "XYView";
const EXTENSIONS: &str = "jpg jpeg jfif png apng webp gif bmp tif tiff ico heic heif avif exr hdr rgbe pic pdf dng cr2 cr3 crw nef nrw arw srf sr2 raf orf rw2 rwl pef srw x3f erf 3fr fff iiq mos mrw kdc dcr r3d mp4 m4v mov mkv webm avi mpg mpeg mts m2ts wmv flv 3gp zip cbz";

#[derive(Clone, Copy)]
pub(crate) enum Target {
    Files,
    Folders,
}

impl Target {
    fn classes(self) -> Vec<(String, &'static str)> {
        match self {
            Self::Files => EXTENSIONS
                .split_whitespace()
                .map(|extension| (format!(r"SystemFileAssociations\.{extension}"), "%1"))
                .collect(),
            Self::Folders => [
                ("Directory", "%1\\."),
                ("Directory\\Background", "%V\\."),
                ("Drive", "%1\\."),
            ]
            .map(|(key, argument)| (key.into(), argument))
            .to_vec(),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Files => "画像・動画などをXYViewで開く",
            Self::Folders => "フォルダをXYViewで開く",
        }
    }

    fn caption(self) -> &'static str {
        match self {
            Self::Files => "XYViewで開く",
            Self::Folders => "XYViewでフォルダを開く",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Disabled,
    Installed,
    NeedsUpdate,
}

pub(crate) struct Integration {
    executable: OsString,
    arguments: Vec<OsString>,
}

impl Integration {
    pub(crate) fn current(
        state: Option<&Path>,
        profile: Option<&str>,
        portable: bool,
    ) -> io::Result<Self> {
        Ok(Self::new(
            &std::env::current_exe()?,
            state,
            profile,
            portable,
        ))
    }

    fn new(executable: &Path, state: Option<&Path>, profile: Option<&str>, portable: bool) -> Self {
        let mut arguments = Vec::new();
        if portable {
            arguments.push("--portable".into());
        } else if let Some(state) = state {
            let root = profile
                .and_then(|_| state.parent()?.parent())
                .unwrap_or(state);
            arguments.extend(["--data-dir".into(), root.as_os_str().to_owned()]);
        }
        if let Some(profile) = profile {
            arguments.extend(["--profile".into(), profile.into()]);
        }
        arguments.push("--".into());
        Self {
            executable: executable.as_os_str().to_owned(),
            arguments,
        }
    }

    fn command(&self, placeholder: &str) -> Vec<u16> {
        let mut command = quote(&self.executable);
        for argument in self
            .arguments
            .iter()
            .map(OsString::as_os_str)
            .chain([OsStr::new(placeholder)])
        {
            command.push(b' ' as u16);
            command.extend(quote(argument));
        }
        command
    }

    pub(crate) fn status(&self, target: Target) -> io::Result<Status> {
        self.status_at(ROOT, target)
    }

    fn status_at(&self, root: &str, target: Target) -> io::Result<Status> {
        let classes = target.classes();
        let mut owned = 0;
        let mut matching = 0;
        for (class, placeholder) in &classes {
            let key = format!(r"{root}\{class}\{VERB}");
            if owns(&key)? {
                owned += 1;
                let command = get_string(&format!(r"{key}\command"), PCWSTR::null())?;
                if command.as_deref() == Some(self.command(placeholder).as_slice()) {
                    matching += 1;
                }
            }
        }
        Ok(if owned == 0 {
            Status::Disabled
        } else if matching == classes.len() {
            Status::Installed
        } else {
            Status::NeedsUpdate
        })
    }

    pub(crate) fn set(&self, target: Target, enabled: bool) -> io::Result<()> {
        let result = self.set_at(ROOT, target, enabled);
        // Refresh Explorer's association cache, including after a partially completed operation.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
        result
    }

    fn set_at(&self, root: &str, target: Target, enabled: bool) -> io::Result<()> {
        for (class, placeholder) in target.classes() {
            let key = format!(r"{root}\{class}\{VERB}");
            let command = format!(r"{key}\command");
            if enabled {
                if !owns(&key)? && Key::exists(&key)? {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "同名のExplorerメニューが使用されています",
                    ));
                }
                let registration = Key::create(&key)?;
                registration.write(w!("XYViewOwner"), &OWNER.encode_utf16().collect::<Vec<_>>())?;
                registration.write(
                    w!("MUIVerb"),
                    &target.caption().encode_utf16().collect::<Vec<_>>(),
                )?;
                registration.write(w!("Icon"), &quote(&self.executable))?;
                registration.write(
                    w!("MultiSelectModel"),
                    &"Single".encode_utf16().collect::<Vec<_>>(),
                )?;
                Key::create(&command)?.write(PCWSTR::null(), &self.command(placeholder))?;
            } else if owns(&key)? {
                let wide = wide(&key);
                let result = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wide.as_ptr())) };
                if !absent(result) {
                    checked(result)?;
                }
            }
        }
        Ok(())
    }
}

fn quote(value: &OsStr) -> Vec<u16> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    let mut output = vec![QUOTE];
    let mut slashes = 0;
    for unit in value.encode_wide() {
        if unit == SLASH {
            slashes += 1;
        } else {
            output.extend(std::iter::repeat_n(SLASH, slashes));
            if unit == QUOTE {
                output.extend(std::iter::repeat_n(SLASH, slashes + 1));
            }
            output.push(unit);
            slashes = 0;
        }
    }
    output.extend(std::iter::repeat_n(SLASH, slashes * 2));
    output.push(QUOTE);
    output
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn owns(key: &str) -> io::Result<bool> {
    Ok(get_string(key, w!("XYViewOwner"))?
        .is_some_and(|value| value.into_iter().eq(OWNER.encode_utf16())))
}

fn absent(error: WIN32_ERROR) -> bool {
    matches!(error, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
}

fn checked(error: WIN32_ERROR) -> io::Result<()> {
    if error.0 == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error.0 as i32))
    }
}

fn get_string(key: &str, name: PCWSTR) -> io::Result<Option<Vec<u16>>> {
    let key_name = wide(key);
    let key = PCWSTR(key_name.as_ptr());
    let mut size = 0;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if absent(result) {
        return Ok(None);
    }
    checked(result)?;
    if size > 128 * 1024 {
        return Err(io::Error::other("Explorerメニューの登録値が長すぎます"));
    }
    let mut value = vec![0u16; (size as usize).div_ceil(2) + 1];
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if absent(result) {
        return Ok(None);
    }
    checked(result)?;
    value.truncate(
        value
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(value.len()),
    );
    Ok(Some(value))
}

struct Key(HKEY);

impl Key {
    fn exists(path: &str) -> io::Result<bool> {
        let path = wide(path);
        let mut handle = HKEY::default();
        let result = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                KEY_QUERY_VALUE,
                &mut handle,
            )
        };
        if absent(result) {
            return Ok(false);
        }
        checked(result)?;
        drop(Self(handle));
        Ok(true)
    }

    fn create(path: &str) -> io::Result<Self> {
        let path = wide(path);
        let mut key = HKEY::default();
        checked(unsafe { RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), &mut key) })?;
        Ok(Self(key))
    }

    fn write(&self, name: PCWSTR, value: &[u16]) -> io::Result<()> {
        let bytes: Vec<_> = value
            .iter()
            .copied()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        checked(unsafe { RegSetValueExW(self.0, name, None, REG_SZ, Some(&bytes)) })
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_commands_keep_the_profile_and_quote_windows_paths() {
        let executable = Path::new(r"C:\Program Files\XYView\xyview.exe");
        let state = Path::new(r"D:\写真の設定\profiles\仕事 A");
        let integration = Integration::new(executable, Some(state), Some("仕事 A"), false);
        assert_eq!(
            String::from_utf16(&integration.command("%1")).unwrap(),
            r#""C:\Program Files\XYView\xyview.exe" "--data-dir" "D:\写真の設定" "--profile" "仕事 A" "--" "%1""#
        );
        let drive = Integration::new(executable, Some(Path::new("D:\\")), None, false);
        assert_eq!(
            String::from_utf16(&drive.command("%V\\.")).unwrap(),
            r#""C:\Program Files\XYView\xyview.exe" "--data-dir" "D:\\" "--" "%V\.""#
        );
        let portable = Integration::new(executable, Some(state), Some("仕事 A"), true);
        assert_eq!(
            String::from_utf16(&portable.command("%1")).unwrap(),
            r#""C:\Program Files\XYView\xyview.exe" "--portable" "--profile" "仕事 A" "--" "%1""#
        );
    }

    #[test]
    fn registry_registration_updates_and_removes_only_the_xyview_verb() {
        if std::env::var_os("XYVIEW_TEST_EXPLORER_MENU").is_none() {
            return;
        }
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let key = wide(&self.0);
                unsafe {
                    let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
                }
            }
        }
        let temporary = tempfile::tempdir().unwrap();
        let id = temporary.path().file_name().unwrap().to_string_lossy();
        let root = Cleanup(format!(r"Software\XYView\ExplorerMenuTests\{id}"));
        let class = format!(r"{}\Directory\shell", root.0);
        let other = format!(r"{class}\Unrelated\command");
        Key::create(&other)
            .unwrap()
            .write(
                PCWSTR::null(),
                OWNER.encode_utf16().collect::<Vec<_>>().as_slice(),
            )
            .unwrap();
        let older = Integration::new(Path::new(r"C:\XYView Old\xyview.exe"), None, None, false);
        let current = Integration::new(Path::new(r"C:\XYView New\xyview.exe"), None, None, false);
        assert_eq!(
            older.status_at(&root.0, Target::Folders).unwrap(),
            Status::Disabled
        );
        older.set_at(&root.0, Target::Folders, true).unwrap();
        assert_eq!(
            older.status_at(&root.0, Target::Folders).unwrap(),
            Status::Installed
        );
        assert_eq!(
            current.status_at(&root.0, Target::Folders).unwrap(),
            Status::NeedsUpdate
        );
        current.set_at(&root.0, Target::Folders, true).unwrap();
        assert_eq!(
            current.status_at(&root.0, Target::Folders).unwrap(),
            Status::Installed
        );
        current.set_at(&root.0, Target::Folders, false).unwrap();
        current.set_at(&root.0, Target::Folders, false).unwrap();
        assert_eq!(
            current.status_at(&root.0, Target::Folders).unwrap(),
            Status::Disabled
        );
        assert!(get_string(&other, PCWSTR::null()).unwrap().is_some());
    }
}
