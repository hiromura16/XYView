use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum ContextItem {
    PhotoSet,
    Marks,
    RefreshThumbnail,
    Rename,
    Move,
    Copy,
    Quarantine,
    Reveal,
    OpenDefault,
}

impl ContextItem {
    pub const ALL: [Self; 9] = [
        Self::PhotoSet,
        Self::Marks,
        Self::RefreshThumbnail,
        Self::Rename,
        Self::Move,
        Self::Copy,
        Self::Quarantine,
        Self::Reveal,
        Self::OpenDefault,
    ];

    pub const FILE_OPERATIONS: [Self; 4] = [Self::Rename, Self::Move, Self::Copy, Self::Quarantine];

    pub fn label(self) -> &'static str {
        match self {
            Self::PhotoSet => "写真の組…",
            Self::Marks => "星の評価・色ラベル",
            Self::RefreshThumbnail => "このサムネイルを再生成",
            Self::Rename => "名前を変更…",
            Self::Move => "移動先を選ぶ…",
            Self::Copy => "コピー先を選ぶ…",
            Self::Quarantine => "廃棄保管へ移動…",
            Self::Reveal => "エクスプローラーで表示",
            Self::OpenDefault => "既定のアプリで開く",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum ToolbarItem {
    Builtin(crate::shortcuts::Action),
    External(ExternalCommand),
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct ExternalCommand {
    pub name: String,
    pub executable: PathBuf,
    pub arguments: String,
}

impl ExternalCommand {
    pub fn command(
        &self,
        file: Option<&Path>,
        folder: Option<&Path>,
    ) -> Result<Command, &'static str> {
        if !self.executable.is_absolute()
            || cfg!(windows)
                && !self
                    .executable
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err("実行ファイルを選び直してください");
        }
        let mut command = Command::new(&self.executable);
        for argument in self.arguments.lines().filter(|line| !line.is_empty()) {
            command.arg(match argument {
                "{file}" => file.ok_or("一覧からファイルを選んでください")?.as_os_str(),
                "{folder}" => folder.ok_or("フォルダを開いてください")?.as_os_str(),
                literal => OsStr::new(literal),
            });
        }
        Ok(command)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Controls {
    pub toolbar: Vec<ToolbarItem>,
    pub context_order: Vec<ContextItem>,
    pub context_hidden: Vec<ContextItem>,
    pub format_presets: BTreeMap<String, BTreeSet<String>>,
    pub active_format: Option<String>,
}

impl Controls {
    pub fn context_order(&self) -> [ContextItem; 9] {
        let mut order = ContextItem::ALL;
        order.sort_by_key(|item| {
            self.context_order
                .iter()
                .position(|entry| entry == item)
                .unwrap_or(usize::MAX)
        });
        order
    }

    pub fn format(&self) -> Option<(&str, &BTreeSet<String>)> {
        let name = self.active_format.as_deref()?;
        self.format_presets
            .get(name)
            .filter(|exts| !exts.is_empty())
            .map(|exts| (name, exts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::Action;

    #[test]
    fn saved_controls_preserve_toolbar_and_context_order_and_default_new_entries() {
        let mut settings = crate::settings::Settings::default();
        for action in [Action::Play, Action::Grid, Action::Refresh] {
            settings.controls.toolbar.push(ToolbarItem::Builtin(action));
        }
        settings.controls.context_order = vec![ContextItem::OpenDefault, ContextItem::Reveal];
        settings.controls.context_hidden = vec![ContextItem::Move];
        let serialized = serde_json::to_string(&settings).unwrap();
        let reopened: crate::settings::Settings = serde_json::from_str(&serialized).unwrap();
        assert_eq!(reopened.controls.toolbar, settings.controls.toolbar);
        assert_eq!(reopened.controls.context_hidden, [ContextItem::Move]);
        let order = reopened.controls.context_order();
        assert_eq!(
            order[..3],
            [
                ContextItem::OpenDefault,
                ContextItem::Reveal,
                ContextItem::PhotoSet
            ]
        );
        assert_eq!(order.len(), ContextItem::ALL.len());
        let legacy: crate::settings::Settings = serde_json::from_str("{}").unwrap();
        assert!(legacy.controls.toolbar.is_empty());
        assert_eq!(legacy.controls.context_order(), ContextItem::ALL);
    }

    #[test]
    fn external_command_passes_paths_as_single_arguments_without_shell_interpretation() {
        let root = std::env::current_dir().unwrap();
        let file = root.join("日本語 & spaces.jpg");
        let external = ExternalCommand {
            name: "Edit".into(),
            executable: root.join("test.exe"),
            arguments: "{file}\r\n--literal=two words\r\n$(example) & %PATH%\r\n{folder}".into(),
        };
        let command = external.command(Some(&file), Some(&root)).unwrap();
        assert_eq!(command.get_program(), external.executable.as_os_str());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                file.as_os_str(),
                OsStr::new("--literal=two words"),
                OsStr::new("$(example) & %PATH%"),
                root.as_os_str()
            ]
        );
        assert!(external.command(None, Some(&root)).is_err());
        assert!(external.command(Some(&file), None).is_err());
        let relative = ExternalCommand {
            executable: "test.exe".into(),
            ..external
        };
        assert!(relative.command(Some(&file), Some(&root)).is_err());
    }
}
