use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) const PORTABLE_MARKER: &str = "xyview.portable";
const PORTABLE_DATA: &str = "XYView-data";

pub(crate) const HELP: &str = "xyview.exe [--portable | --data-dir フォルダ] [--profile 名前] [画像またはフォルダ]\n\n--portable は実行ファイル横のXYView-dataを使います。\n--data-dir はデータの保存先を指定します。\n--profile はその保存先の中に設定とカタログを分けます。\n-- の後はファイル名として扱います。";

#[derive(Default)]
pub(crate) struct Arguments {
    pub target: Option<PathBuf>,
    directory: Option<PathBuf>,
    profile: Option<String>,
    portable: bool,
    pub help: bool,
}

pub(crate) struct Launch {
    pub target: Option<PathBuf>,
    pub state: Option<PathBuf>,
    pub profile: Option<String>,
    pub portable: bool,
    pub portable_marker: Option<PathBuf>,
}

impl Arguments {
    pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> io::Result<Self> {
        let mut options = Self::default();
        let mut positional_only = false;
        let mut arguments = args.into_iter();
        while let Some(value) = arguments.next() {
            if positional_only {
                options.target.get_or_insert_with(|| value.into());
                continue;
            }
            match value.to_str() {
                Some("--") => positional_only = true,
                Some("--help" | "-h") => options.help = true,
                Some("--portable") => options.portable = true,
                Some("--data-dir") => {
                    let path = arguments
                        .next()
                        .filter(|arg| !arg.is_empty() && !arg.to_string_lossy().starts_with("--"))
                        .ok_or_else(|| io::Error::other("--data-dir の保存先を指定してください"))?;
                    options.directory = Some(std::path::absolute(path)?);
                }
                Some("--profile") => {
                    let name = arguments
                        .next()
                        .and_then(|name| name.into_string().ok())
                        .filter(|name| valid_profile(name))
                        .ok_or_else(|| {
                            io::Error::other(
                                "--profile にフォルダ名として使える名前を指定してください",
                            )
                        })?;
                    options.profile = Some(name);
                }
                Some(flag) if flag.starts_with("--") => {
                    return Err(io::Error::other(format!(
                        "不明な起動オプションです ({flag})"
                    )));
                }
                _ => {
                    options.target.get_or_insert_with(|| value.into());
                }
            }
        }
        if options.portable && options.directory.is_some() {
            return Err(io::Error::other(
                "--portable と --data-dir は個別に指定してください",
            ));
        }
        Ok(options)
    }

    pub(crate) fn resolve(
        self,
        executable: Option<&Path>,
        override_dir: Option<PathBuf>,
        local_app_data: Option<PathBuf>,
    ) -> io::Result<Launch> {
        let install = executable.and_then(Path::parent);
        let override_dir = override_dir.filter(|directory| !directory.as_os_str().is_empty());
        let portable_marker = install.map(|folder| folder.join(PORTABLE_MARKER));
        let portable = self.portable
            || self.directory.is_none()
                && override_dir.is_none()
                && portable_marker
                    .as_ref()
                    .is_some_and(|marker| marker.is_file());
        let mut state = if portable {
            Some(
                install
                    .ok_or_else(|| io::Error::other("実行ファイルの場所を取得できません"))?
                    .join(PORTABLE_DATA),
            )
        } else {
            self.directory
                .or(override_dir)
                .or_else(|| local_app_data.map(|dir| dir.join("XYView")))
        };
        if let Some(profile) = &self.profile {
            let root = state
                .as_mut()
                .ok_or_else(|| io::Error::other("プロファイルの保存先を取得できません"))?;
            root.push("profiles");
            root.push(profile);
        }
        Ok(Launch {
            target: self.target,
            state,
            profile: self.profile,
            portable,
            portable_marker,
        })
    }
}

fn valid_profile(name: &str) -> bool {
    let normal = !name.starts_with('-')
        && name.trim() == name
        && !name.is_empty()
        && name.encode_utf16().count() <= 64
        && name
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | ' '));
    #[cfg(windows)]
    return normal && crate::file_ops::valid_filename(name);
    #[cfg(not(windows))]
    normal
}

pub(crate) fn resolve_location(configured: Option<&Path>, state: Option<&Path>) -> Option<PathBuf> {
    match configured {
        Some(path) if path.is_absolute() => Some(path.to_owned()),
        Some(path)
            if path
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_))) =>
        {
            state.map(|root| root.join(path))
        }
        _ => state.map(Path::to_owned),
    }
}

pub(crate) fn store_location(path: &Path, state: Option<&Path>) -> PathBuf {
    state
        .and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> io::Result<Arguments> {
        Arguments::parse(args.iter().map(|arg| OsString::from(*arg)))
    }

    #[test]
    fn startup_profiles_isolate_settings_and_allow_japanese_file_paths() {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("xyview.exe");
        let cache = root.path().join("ローカル");
        let file = root.path().join("写真 入稿.jpg");
        let args = parse(&["--profile", "納品 用", file.to_str().unwrap()]).unwrap();
        let running = args.resolve(Some(&exe), None, Some(cache.clone())).unwrap();
        assert_eq!(running.target, Some(file));
        assert_eq!(
            running.state,
            Some(cache.join("XYView").join("profiles").join("納品 用"))
        );
        assert_eq!(running.profile.as_deref(), Some("納品 用"));
        assert!(!running.portable);
        let literal = parse(&["--", "--profile"]).unwrap().target.unwrap();
        assert_eq!(literal, PathBuf::from("--profile"));
        for name in ["../two", "a/b", "a\\b", "x:", " padded ", "名前."] {
            assert!(parse(&["--profile", name]).is_err(), "{name}");
        }
        assert!(parse(&["--profile"]).is_err());
        assert!(parse(&["--data-dir", "--portable"]).is_err());
        assert!(parse(&["--portable", "--data-dir", root.path().to_str().unwrap()]).is_err());
    }

    #[test]
    fn portable_marker_and_explicit_paths_have_stable_precedence() {
        let folder = tempfile::tempdir().unwrap();
        let exe = folder.path().join("xyview.exe");
        std::fs::write(folder.path().join(PORTABLE_MARKER), b"").unwrap();
        let custom = folder.path().join("別の保存先");
        let args = parse(&[])
            .unwrap()
            .resolve(Some(&exe), Some(custom.clone()), None)
            .unwrap();
        assert_eq!(args.state.as_deref(), Some(custom.as_path()));
        let marker = parse(&[])
            .unwrap()
            .resolve(Some(&exe), None, Some(custom.clone()))
            .unwrap();
        assert!(marker.portable);
        assert_eq!(marker.state, Some(folder.path().join(PORTABLE_DATA)));
        let flag = parse(&["--portable", "--profile", "QA"])
            .unwrap()
            .resolve(Some(&exe), Some(custom.clone()), None)
            .unwrap();
        assert_eq!(
            flag.state,
            Some(
                folder
                    .path()
                    .join(PORTABLE_DATA)
                    .join("profiles")
                    .join("QA")
            )
        );
        let explicit = parse(&["--data-dir", custom.to_str().unwrap()])
            .unwrap()
            .resolve(Some(&exe), None, None)
            .unwrap();
        assert!(!explicit.portable);
        assert_eq!(explicit.state, Some(custom));
    }
}
