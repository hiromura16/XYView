use eframe::egui::Modifiers;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum WheelAction {
    None,
    Browse,
    BrowseReversed,
    Zoom,
}

impl WheelAction {
    pub const CHOICES: [Self; 4] = [Self::None, Self::Browse, Self::BrowseReversed, Self::Zoom];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "割り当てなし",
            Self::Browse => "上で前へ・下で次へ",
            Self::BrowseReversed => "上で次へ・下で前へ",
            Self::Zoom => "拡大・縮小（静止画）",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum ClickAction {
    None,
    Close,
    Previous,
    Next,
    Play,
    ToggleFit,
}

impl ClickAction {
    pub const CHOICES: [Self; 6] = [
        Self::None,
        Self::Close,
        Self::Previous,
        Self::Next,
        Self::Play,
        Self::ToggleFit,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "割り当てなし",
            Self::Close => "一覧へ戻る",
            Self::Previous => "前のファイルへ",
            Self::Next => "次のファイルへ",
            Self::Play => "再生・一時停止",
            Self::ToggleFit => "等倍とフィットを切り替え（静止画）",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Bindings {
    pub wheel: WheelAction,
    pub ctrl_wheel: WheelAction,
    pub shift_wheel: WheelAction,
    pub alt_wheel: WheelAction,
    pub double_click: ClickAction,
    pub middle: ClickAction,
    pub back_button: ClickAction,
    pub forward_button: ClickAction,
}

impl Default for Bindings {
    fn default() -> Self {
        Self {
            wheel: WheelAction::Browse,
            ctrl_wheel: WheelAction::Zoom,
            shift_wheel: WheelAction::None,
            alt_wheel: WheelAction::None,
            double_click: ClickAction::Close,
            middle: ClickAction::None,
            back_button: ClickAction::None,
            forward_button: ClickAction::None,
        }
    }
}

impl Bindings {
    pub fn wheel(self, modifier: Modifiers) -> WheelAction {
        if modifier.ctrl {
            return self.ctrl_wheel;
        }
        match (modifier.shift, modifier.alt) {
            (false, false) => self.wheel,
            (true, false) => self.shift_wheel,
            (false, true) => self.alt_wheel,
            (true, true) => WheelAction::None,
        }
    }
}
