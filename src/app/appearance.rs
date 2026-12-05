use std::cell::Cell;

use super::*;
use crate::settings::{AppearanceSettings, ThemeMode};

#[derive(Clone, Copy)]
struct Palette {
    surface: Color32,
    tile: Color32,
    border: Color32,
    muted: Color32,
    ink: Color32,
    accent: Color32,
    chrome: Color32,
    rail: Color32,
    divider: Color32,
}

const DARK: Palette = Palette {
    surface: Color32::from_rgb(22, 24, 28),
    tile: Color32::from_rgb(31, 34, 40),
    border: Color32::from_rgb(59, 64, 73),
    muted: Color32::from_rgb(165, 173, 185),
    ink: Color32::from_rgb(239, 240, 243),
    accent: Color32::from_rgb(247, 194, 99),
    chrome: Color32::from_rgb(21, 24, 30),
    rail: Color32::from_rgb(17, 20, 26),
    divider: Color32::from_rgb(48, 55, 68),
};

const LIGHT: Palette = Palette {
    surface: Color32::from_rgb(247, 248, 251),
    tile: Color32::from_rgb(255, 255, 255),
    border: Color32::from_rgb(176, 185, 198),
    muted: Color32::from_rgb(75, 87, 103),
    ink: Color32::from_rgb(25, 34, 47),
    accent: Color32::from_rgb(140, 80, 13),
    chrome: Color32::from_rgb(237, 241, 247),
    rail: Color32::from_rgb(224, 232, 242),
    divider: Color32::from_rgb(194, 203, 217),
};

// Only UI drawing uses this palette. Keep it aligned with egui's resolved theme on the UI thread.
thread_local! { static CURRENT: Cell<Palette> = const { Cell::new(DARK) }; }

macro_rules! colors {
    ($($name:ident => $field:ident),* $(,)?) => {
        $(pub(crate) fn $name() -> Color32 { CURRENT.get().$field })*
    };
}

colors! {
    surface_fill => surface,
    tile_fill => tile,
    panel_border => border,
    muted_text => muted,
    text_ink => ink,
    accent_color => accent,
    chrome_fill => chrome,
    rail_fill => rail,
    divider_color => divider,
}

pub(super) fn sync(ctx: &Context) {
    CURRENT.set(if ctx.theme() == egui::Theme::Light {
        LIGHT
    } else {
        DARK
    });
}

pub(super) fn apply(ctx: &Context, settings: AppearanceSettings) {
    for (theme, palette) in [(egui::Theme::Dark, DARK), (egui::Theme::Light, LIGHT)] {
        let mut visuals = match theme {
            egui::Theme::Dark => egui::Visuals::dark(),
            egui::Theme::Light => egui::Visuals::light(),
        };
        visuals.panel_fill = palette.surface;
        visuals.window_fill = palette.tile;
        visuals.faint_bg_color = palette.tile;
        visuals.override_text_color = Some(palette.ink);
        let [inactive, hover, active, selection] = if theme == egui::Theme::Dark {
            [[53, 57, 65], [73, 78, 88], [89, 94, 104], [108, 77, 41]]
        } else {
            [
                [225, 231, 239],
                [212, 223, 237],
                [196, 212, 232],
                [249, 222, 169],
            ]
        };
        let color = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
        visuals.widgets.inactive.weak_bg_fill = color(inactive);
        visuals.widgets.hovered.weak_bg_fill = color(hover);
        visuals.widgets.active.weak_bg_fill = color(active);
        visuals.selection.bg_fill = color(selection);
        visuals.selection.stroke.color = palette.accent;
        ctx.set_visuals_of(theme, visuals);
        ctx.style_mut_of(theme, |style| style.spacing.interact_size.y = 28.0);
    }
    ctx.set_theme(match settings.theme {
        ThemeMode::Dark => egui::ThemePreference::Dark,
        ThemeMode::Light => egui::ThemePreference::Light,
        ThemeMode::System => egui::ThemePreference::System,
    });
    ctx.set_zoom_factor(f32::from(settings.scale.clamp(80, 150)) / 100.0);
    sync(ctx);
}

impl Browser {
    pub(super) fn active_appearance(&self) -> AppearanceSettings {
        if self.enabled(Feature::AppearanceOptions) {
            self.settings.appearance
        } else {
            AppearanceSettings::default()
        }
    }

    pub(super) fn appearance_preferences(&mut self, ui: &mut Ui) {
        if !self.enabled(Feature::AppearanceOptions) {
            return;
        }
        let initial = self.settings.appearance;
        let settings = &mut self.settings.appearance;
        ui.horizontal_wrapped(|ui| {
            ui.label("テーマ");
            for (mode, label) in [
                (ThemeMode::Dark, "ダーク"),
                (ThemeMode::Light, "ライト"),
                (ThemeMode::System, "システムに合わせる"),
            ] {
                ui.selectable_value(&mut settings.theme, mode, label);
            }
        });
        ui.add(
            egui::Slider::new(&mut settings.scale, 80..=150)
                .step_by(5.0)
                .suffix("%")
                .text("文字と操作部品の大きさ"),
        );
        ui.horizontal(|ui| {
            let mut custom = settings.gallery_background.is_some();
            if ui.checkbox(&mut custom, "一覧の背景色を変更").changed() {
                let [r, g, b, _] = surface_fill().to_array();
                settings.gallery_background = custom.then_some([r, g, b]);
            }
            if let Some(color) = &mut settings.gallery_background {
                ui.color_edit_button_srgb(color);
            }
        });
        if ui.small_button("外観を標準に戻す").clicked() {
            self.settings.appearance = AppearanceSettings::default();
        }
        if initial != self.settings.appearance {
            apply(ui.ctx(), self.settings.appearance);
            self.persist();
        }
        ui.separator();
        if self.viewer_background_preferences(ui) {
            self.persist();
        }
        ui.separator();
    }
}
