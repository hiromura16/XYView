use eframe::egui::{Event, Key, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const CTRL: u8 = 1;
const SHIFT: u8 = 2;
const ALT: u8 = 4;
const META: u8 = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    modifiers: u8,
    #[serde(with = "key")]
    key: Key,
}

impl Binding {
    const fn new(modifiers: u8, key: Key) -> Self {
        Self { modifiers, key }
    }

    pub fn event(event: &Event) -> Option<(Self, bool)> {
        let Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
            ..
        } = event
        else {
            return None;
        };
        let Modifiers {
            alt,
            ctrl,
            shift,
            mac_cmd,
            ..
        } = *modifiers;
        let flags = u8::from(ctrl) * CTRL
            | u8::from(shift) * SHIFT
            | u8::from(alt) * ALT
            | u8::from(mac_cmd) * META;
        Some((Self::new(flags, *key), *repeat))
    }

    pub fn label(self) -> String {
        let mut labels = Vec::new();
        for (flag, name) in [
            (CTRL, "Ctrl"),
            (ALT, "Alt"),
            (SHIFT, "Shift"),
            (META, "Cmd"),
        ] {
            if self.modifiers & flag != 0 {
                labels.push(name.to_owned());
            }
        }
        labels.push(match self.key {
            Key::Escape => "Esc".into(),
            Key::ArrowLeft => "←".into(),
            Key::ArrowRight => "→".into(),
            Key::ArrowUp => "↑".into(),
            Key::ArrowDown => "↓".into(),
            Key::Equals => "=".into(),
            Key::Minus => "-".into(),
            Key::Comma => ",".into(),
            Key::Num0 => "0".into(),
            Key::Num1 => "1".into(),
            Key::Num2 => "2".into(),
            Key::Num3 => "3".into(),
            Key::Num4 => "4".into(),
            Key::Num5 => "5".into(),
            Key::Num6 => "6".into(),
            Key::Num7 => "7".into(),
            Key::Num8 => "8".into(),
            Key::Num9 => "9".into(),
            key => format!("{key:?}"),
        });
        labels.join("＋")
    }
}

mod key {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(value: &Key, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{value:?}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Key, D::Error> {
        let name = String::deserialize(deserializer)?;
        Key::ALL
            .iter()
            .copied()
            .find(|key| format!("{key:?}") == name)
            .ok_or_else(|| D::Error::custom("Unknown shortcut key"))
    }
}

macro_rules! shortcuts {
    ($( $group:literal => [$( $action:ident => ($label:literal, $flags:expr, $key:ident) ),* $(,)?] ),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        pub enum Action { $($( $action ),*),+ }

        pub const GROUPS: &[(&str, &[Action])] = &[$(($group, &[$(Action::$action),*])),+];

        impl Action {
            pub fn label(self) -> &'static str { match self { $($(Self::$action => $label),*),+ } }
            pub const fn default_binding(self) -> Binding { match self { $($(Self::$action => Binding::new($flags, Key::$key)),*),+ } }
        }
    };
}

shortcuts! {
    "全般" => [
        Help => ("ヘルプを開く・閉じる", 0, F1), Preferences => ("機能設定を開く・閉じる", CTRL, Comma),
        Close => ("閉じる・一覧へ戻る・選択解除", 0, Escape),
        OpenFolder => ("フォルダを開く", CTRL, O), Address => ("アドレス欄に移動", CTRL, L),
        SaveViewSession => ("閲覧セッションを保存", CTRL | SHIFT, S), OpenViewSession => ("保存した閲覧セッションを開く", CTRL | ALT, O),
        Refresh => ("現在のフォルダを更新", 0, F5),
        RefreshThumbnails => ("サムネイルを再生成", SHIFT, F5),
        Back => ("前に開いた場所へ戻る", ALT, ArrowLeft), Forward => ("次に開いた場所へ進む", ALT, ArrowRight),
        Parent => ("親フォルダへ移動", ALT, ArrowUp), Favorite => ("お気に入りを登録・解除", CTRL, D),
    ],
    "一覧と写真整理" => [
        OpenPreview => ("選択画像を開く", 0, Enter), All => ("すべて選択", CTRL, A), Invert => ("選択を反転", CTRL | SHIFT, A),
        Grid => ("サムネイル一覧に切り替える", CTRL, Num1), Filmstrip => ("フィルムストリップに切り替える", CTRL, Num2),
        Details => ("詳細リストに切り替える", CTRL, Num3), Squares => ("正方形の写真グリッド", CTRL, Num4),
        Tight => ("隙間なしの写真グリッド", CTRL, Num5),
        ThumbnailDetails => ("サムネイル付き詳細リストに切り替える", CTRL, Num6),
        PreviewPane => ("プレビューを表示・非表示", CTRL | ALT, P), InfoPane => ("ファイル情報を表示・非表示", CTRL | ALT, I),
        FolderTree => ("フォルダツリーを表示・非表示", CTRL | ALT, T), Compare => ("選択画像を比較", CTRL, K),
        QuickFilter => ("ファイル名の絞り込み欄に移動", CTRL, F),
        PhotoSet => ("RAW・JPEG・XMPの写真の組を開く", CTRL | ALT, G),
        Advanced => ("高度検索を開く", CTRL | SHIFT, F), Ocr => ("画像の文字検索を開く", CTRL | ALT, F),
        Unrated => ("星の評価を消す", 0, Num0), Star1 => ("星1を付ける", 0, Num1), Star2 => ("星2を付ける", 0, Num2),
        Star3 => ("星3を付ける", 0, Num3), Star4 => ("星4を付ける", 0, Num4), Star5 => ("星5を付ける", 0, Num5),
        Check => ("チェックを付ける・外す", 0, B),
    ],
    "閲覧と再生" => [
        NextPage => ("次の文書ページ", 0, PageDown), PreviousPage => ("前の文書ページ", 0, PageUp),
        Play => ("スライドショー開始・再生と一時停止", 0, Space), Next => ("次の写真・動画", 0, ArrowRight),
        Previous => ("前の写真・動画", 0, ArrowLeft), First => ("先頭の写真・動画", 0, Home), Last => ("末尾の写真・動画", 0, End),
        Enlarge => ("拡大・サムネイルを大きく", CTRL, Equals), Shrink => ("縮小・サムネイルを小さく", CTRL, Minus),
        Fit => ("画面に画像全体を収める", 0, F), ActualPixels => ("元のピクセルで等倍表示", 0, Z),
        RotateLeft => ("表示の向きを左に回転", 0, L), RotateRight => ("表示の向きを右に回転", 0, R),
    ],
    "レビューで仕分け" => [
        ReviewStart => ("レビューで仕分けを始める", CTRL | SHIFT, R),
        ReviewProjects => ("保存したレビューを開く", CTRL | ALT, R),
        ReviewSaveProject => ("レビューを案件として保存", CTRL | ALT, S),
        ReviewKeep => ("レビューで残す", 0, K),
        ReviewHold => ("レビューで保留にする", 0, H),
        ReviewMove => ("レビューで登録先に移動", 0, M),
        ReviewReserveMove => ("レビューで登録先への移動を予約", SHIFT, M),
        ReviewReservedMoves => ("移動予約の確認画面を開く", CTRL | ALT, M),
    ],
    "ファイル操作と作成" => [
        Cut => ("ファイルを切り取る", CTRL, X), Copy => ("ファイルをコピー", CTRL, C), Paste => ("ファイルを貼り付ける", CTRL, V),
        Rename => ("選択ファイルを改名", 0, F2), BatchRename => ("選択ファイルを一括改名", SHIFT, F2),
        UndoFiles => ("直前のファイル操作を取り消す", CTRL, Z), History => ("ファイル操作履歴を開く", CTRL, H),
        Quarantine => ("ファイルを削除", 0, Delete), OpenList => ("ファイル一覧を開く", CTRL | SHIFT, O),
        Edit => ("選択画像を編集", 0, F4), Export => ("選択画像を書き出す", CTRL, E),
        LosslessJpeg => ("JPEGのロスレス編集を開く", CTRL | SHIFT, J),
        EmbeddedPreview => ("埋め込みサムネイルを開く", CTRL | SHIFT, U),
        BatchConvert => ("一括変換", CTRL | SHIFT, E), Print => ("選択・閲覧中の写真を印刷", CTRL, P),
        MediaImport => ("写真の取り込みを開く", CTRL | SHIFT, I),
        FileTimestamps => ("選択ファイルの更新日時を変更", CTRL | SHIFT, T),
        OpenZip => ("ZIP内のファイルを確認", CTRL | ALT, Z),
        CopyImage => ("画像編集で選択範囲をコピー", CTRL | ALT, C),
        PasteImage => ("画像編集に画像を貼り付け", CTRL | ALT, V),
        NewFromClipboard => ("クリップボードから画像を作る", CTRL | SHIFT, V),
    ],
}

impl Action {
    pub fn binding(self, overrides: &BTreeMap<Self, Option<Binding>>) -> Option<Binding> {
        overrides
            .get(&self)
            .copied()
            .unwrap_or_else(|| Some(self.default_binding()))
    }

    pub fn actions() -> impl Iterator<Item = Action> {
        GROUPS
            .iter()
            .flat_map(|(_, actions)| actions.iter().copied())
    }

    pub fn repeats(self) -> bool {
        matches!(
            self,
            Self::Previous
                | Self::Next
                | Self::PreviousPage
                | Self::NextPage
                | Self::Enlarge
                | Self::Shrink
        )
    }

    pub fn rating(self) -> Option<u8> {
        match self {
            Self::Unrated => Some(0),
            Self::Star1 => Some(1),
            Self::Star2 => Some(2),
            Self::Star3 => Some(3),
            Self::Star4 => Some(4),
            Self::Star5 => Some(5),
            _ => None,
        }
    }
}

pub fn replace(
    overrides: &mut BTreeMap<Action, Option<Binding>>,
    action: Action,
    binding: Option<Binding>,
) {
    if let Some(binding) = binding {
        for other in Action::actions().filter(|&other| other != action) {
            if other.binding(overrides) == Some(binding) {
                overrides.insert(other, None);
            }
        }
        if binding == action.default_binding() {
            overrides.remove(&action);
            return;
        }
    }
    overrides.insert(action, binding);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn remapping_round_trips_and_does_not_leave_conflicting_bindings() {
        let mut configured = BTreeMap::new();
        let key = Action::Refresh.default_binding();
        replace(&mut configured, Action::Help, Some(key));
        assert_eq!(Action::Help.binding(&configured), Some(key));
        assert_eq!(Action::Refresh.binding(&configured), None);
        let bytes = serde_json::to_vec(&configured).unwrap();
        assert_eq!(
            serde_json::from_slice::<BTreeMap<Action, Option<Binding>>>(&bytes).unwrap(),
            configured
        );
        let defaults: BTreeSet<_> = Action::actions()
            .map(|action| action.default_binding().label())
            .collect();
        assert_eq!(defaults.len(), Action::actions().count());
    }
}
