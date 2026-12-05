use super::*;
use crate::edits::{
    AlphaMode, ColorMode, Crop, CropSize, DrawPoint, DrawShape, Drawing, EdgeMode, Edit,
    FrameStyle, Geometry, NoiseMode, Resample, ResizeMode, ShapeKind, ShapeStyle,
};
use crate::export::{Format, Recipe};
use egui::Pos2;
use image::{DynamicImage, RgbaImage};
use std::collections::BTreeMap;
use std::sync::mpsc;

type Result<T> = std::result::Result<T, String>;

struct Surface {
    pixels: Arc<RgbaImage>,
    texture: TextureHandle,
}

struct CpuSurface {
    pixels: RgbaImage,
    preview: egui::ColorImage,
}

#[cfg(windows)]
enum ClipboardResult {
    Copied,
    Pasted(RgbaImage),
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    source: Option<PathBuf>,
    load: Option<Receiver<Result<CpuSurface>>>,
    original: Option<Surface>,
    edited: Option<Surface>,
    edits: Vec<Edit>,
    past: Vec<Vec<Edit>>,
    future: Vec<Vec<Edit>>,
    selected: usize,
    show_original: bool,
    mark_region: bool,
    mark_drawing: bool,
    mark_selection: bool,
    selection: Option<Crop>,
    crop_preset: String,
    effect_preset: String,
    drag_origin: Option<egui::Pos2>,
    drag_end: Option<egui::Pos2>,
    revision: u64,
    rerender: Option<Instant>,
    rendering: Option<(u64, Receiver<Result<CpuSurface>>)>,
    active_edits: Vec<Edit>,
    save: Option<Receiver<Result<PathBuf>>>,
    message: Option<Result<PathBuf>>,
    format: Option<Format>,
    quality: Option<u8>,
    encoding: export::Encoding,
    export_preview: super::export_preview::Panel,
    preview_region: bool,
    #[cfg(windows)]
    clipboard: Option<Receiver<Result<ClipboardResult>>>,
    #[cfg(windows)]
    clipboard_message: bool,
}

pub(super) fn details(edit: &Edit) -> Feature {
    match edit {
        Edit::Orientation { .. } => Feature::EditOrientation,
        Edit::Crop(_) => Feature::EditCrop,
        Edit::FixedCrop(_) => Feature::EditFixedCrop,
        Edit::Trim { .. } => Feature::EditTrim,
        Edit::Resize { .. } => Feature::EditResize,
        Edit::Canvas { .. } => Feature::EditCanvas,
        Edit::Tone { .. } => Feature::EditTone,
        Edit::Color { .. } => Feature::EditColor,
        Edit::Levels { .. } => Feature::EditLevels,
        Edit::Curves { .. } => Feature::EditCurves,
        Edit::AutoContrast { .. } => Feature::EditAutoContrast,
        Edit::WhiteBalance { .. } => Feature::EditWhiteBalance,
        Edit::ShadowsHighlights { .. } => Feature::EditShadowsHighlights,
        Edit::ColorMode { .. } => Feature::EditColorMode,
        Edit::Detail { .. } => Feature::EditDetail,
        Edit::Denoise { .. } => Feature::EditNoise,
        Edit::Edges { .. } => Feature::EditEdges,
        Edit::Border { .. } => Feature::EditBorder,
        Edit::Frame(_) => Feature::EditFrame,
        Edit::Background { .. } => Feature::EditBackground,
        Edit::Alpha { .. } => Feature::EditAlpha,
        Edit::RedEye { .. } => Feature::EditRedEye,
        Edit::Paste { .. } => Feature::EditClipboard,
        Edit::Watermark(_) => Feature::EditWatermark,
        Edit::Draw(_) => Feature::EditDrawing,
    }
}

#[derive(Clone, Copy)]
enum PresetKind {
    Crop,
    Effect,
}

impl PresetKind {
    fn label(self) -> &'static str {
        match self {
            Self::Crop => "切り抜きプリセット",
            Self::Effect => "効果プリセット",
        }
    }

    fn accepts(self, edit: &Edit) -> bool {
        match self {
            Self::Crop => matches!(edit, Edit::Crop(_) | Edit::FixedCrop(_)),
            Self::Effect => !matches!(
                edit,
                Edit::Orientation { .. }
                    | Edit::Crop(_)
                    | Edit::FixedCrop(_)
                    | Edit::Trim { .. }
                    | Edit::Resize { .. }
                    | Edit::Canvas { .. }
                    | Edit::RedEye { .. }
                    | Edit::Paste { .. }
            ),
        }
    }
}

struct PresetChange {
    kind: PresetKind,
    name: String,
    value: Option<Edit>,
}

fn preset_controls(
    ui: &mut Ui,
    kind: PresetKind,
    edit: &mut Edit,
    name: &mut String,
    presets: &BTreeMap<String, Edit>,
    enabled: impl Fn(&Edit) -> bool,
) -> (bool, Option<PresetChange>) {
    let mut typing = false;
    let mut update = None;
    ui.collapsing(kind.label(), |ui| {
        ui.menu_button("読み込む", |ui| {
            for (saved_name, preset) in presets {
                if kind.accepts(preset) && enabled(preset) && ui.button(saved_name).clicked() {
                    *edit = preset.clone();
                    name.clone_from(saved_name);
                    ui.close();
                }
            }
        });
        let input = ui.add(
            egui::TextEdit::singleline(name)
                .hint_text("プリセット名")
                .char_limit(64),
        );
        typing = input.has_focus();
        let name = name.trim();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!name.is_empty(), egui::Button::new("保存"))
                .clicked()
            {
                update = Some(PresetChange {
                    kind,
                    name: name.to_owned(),
                    value: Some(edit.clone()),
                });
            }
            if ui
                .add_enabled(presets.contains_key(name), egui::Button::new("削除"))
                .clicked()
            {
                update = Some(PresetChange {
                    kind,
                    name: name.to_owned(),
                    value: None,
                });
            }
        });
    });
    (typing, update)
}

impl Browser {
    #[cfg(windows)]
    pub(super) fn new_from_image_clipboard(&mut self, ctx: &Context) {
        if self.editor.open || self.editor.save.is_some() {
            return;
        }
        self.editor = Panel {
            open: true,
            load: Some(worker(ctx.clone(), || {
                crate::image_clipboard::receive().map(CpuSurface::new)
            })),
            ..Panel::default()
        };
    }

    #[cfg(windows)]
    pub(super) fn copy_editor_image(&mut self, ctx: &Context) {
        let panel = &mut self.editor;
        if panel.clipboard.is_some() || !panel.output_ready() {
            return;
        }
        let Some(surface) = panel.visible_surface() else {
            return;
        };
        let pixels = Arc::clone(&surface.pixels);
        let selection = panel.selection.clone();
        panel.message = None;
        panel.clipboard_message = false;
        panel.clipboard = Some(worker(ctx.clone(), move || {
            if let Some(selection) = selection {
                let [x, y, w, h] = selection.bounds(pixels.width(), pixels.height());
                let part = image::imageops::crop_imm(&*pixels, x, y, w, h).to_image();
                crate::image_clipboard::send(&part)?;
            } else {
                crate::image_clipboard::send(&pixels)?;
            }
            Ok(ClipboardResult::Copied)
        }));
    }

    #[cfg(windows)]
    pub(super) fn paste_editor_image(&mut self, ctx: &Context) {
        let panel = &mut self.editor;
        if panel.clipboard.is_some() || !panel.output_ready() {
            return;
        }
        panel.message = None;
        panel.clipboard_message = false;
        panel.clipboard = Some(worker(ctx.clone(), || {
            crate::image_clipboard::receive().map(ClipboardResult::Pasted)
        }));
    }

    pub(super) fn editor_command(&mut self, ui: &mut Ui, index: Option<usize>) {
        if !self.enabled(Feature::ImageEditor) {
            return;
        }
        let selected = index.or_else(|| {
            (self.selected.len() == 1)
                .then(|| self.selected.iter().next().copied())
                .flatten()
        });
        let target = selected.filter(|&index| self.can_edit_photo(index));
        if ui
            .add_enabled(
                target.is_some() && self.editor.save.is_none(),
                egui::Button::new("画像編集…"),
            )
            .clicked()
            && let Some(index) = target
        {
            self.open_photo_editor(index, ui.ctx());
            ui.close();
        }
    }

    fn can_edit_photo(&self, index: usize) -> bool {
        #[cfg(windows)]
        if self.viewer.is_some() && self.document_page(index).is_some() {
            return false;
        }
        self.photos.get(index).is_some_and(|photo| {
            photo.is_still() && !photo.pdf && (!photo.raw || self.enabled(Feature::RawDisplay))
        })
    }

    pub(super) fn open_photo_editor(&mut self, index: usize, ctx: &Context) {
        if !self.enabled(Feature::ImageEditor)
            || !self.can_edit_photo(index)
            || self.editor.save.is_some()
        {
            return;
        }
        let target = &self.photos[index].path;
        if self.editor.source.as_deref() != Some(target.as_ref()) || self.editor.original.is_none()
        {
            let path = target.to_path_buf();
            let reading = path.clone();
            self.editor = editor_for(
                path,
                worker(ctx.clone(), move || {
                    crate::edits::read(&reading).map(CpuSurface::new)
                }),
            );
        } else {
            self.editor.open = true;
        }
    }

    pub(super) fn editing_photo(&self) -> bool {
        self.editor.open && self.enabled(Feature::ImageEditor)
    }

    pub(super) fn close_photo_editor(&mut self) {
        self.editor.open = false;
    }

    pub(super) fn editor_ui(&mut self, ctx: &Context) {
        #[cfg(feature = "qa")]
        if (crate::qa::photo_effects() || crate::qa::photo_drawing())
            && !self.editor.open
            && let Some(index) = self
                .order
                .iter()
                .copied()
                .find(|&index| self.photos[index].name.starts_with("scene-"))
        {
            self.open_photo_editor(index, ctx);
            self.editor.edits = if crate::qa::photo_drawing() {
                vec![Edit::Draw(Drawing {
                    shapes: vec![
                        DrawShape {
                            start: [0.53, 0.13],
                            end: [0.91, 0.38],
                            style: ShapeStyle {
                                kind: ShapeKind::Speech,
                                filled: true,
                                text: "山の稜線\n確認箇所".into(),
                                font_size: 34,
                                ..ShapeStyle::default()
                            },
                        },
                        DrawShape {
                            start: [0.61, 0.40],
                            end: [0.35, 0.49],
                            style: ShapeStyle {
                                kind: ShapeKind::Arrow,
                                width: 9,
                                ..ShapeStyle::default()
                            },
                        },
                    ],
                    ..Drawing::default()
                })]
            } else {
                vec![
                    Edit::Denoise {
                        mode: NoiseMode::Smooth,
                        radius: 2,
                        sensitivity: 35,
                        strength: 75,
                    },
                    Edit::Edges {
                        mode: EdgeMode::Overlay,
                        threshold: 8,
                        color: [220, 165, 50],
                        strength: 70,
                    },
                    Edit::Frame(crate::edits::PictureFrame {
                        rim: 32,
                        inset: 60,
                        ..Default::default()
                    }),
                ]
            };
            self.editor.selected = self.editor.edits.len() - 1;
        }
        let enabled = self.enabled(Feature::ImageEditor);
        let history = self.enabled(Feature::EditHistory);
        let crop_presets = self.enabled(Feature::EditCropPresets);
        let effect_presets = self.enabled(Feature::EditEffectPresets);
        let save_region = self.enabled(Feature::EditSaveRegion);
        let encoding_enabled = self.enabled(Feature::ExportQuality);
        let bmp = self.enabled(Feature::ExportBmp);
        let color_depth = self.enabled(Feature::ExportColorDepth);
        let alpha = self.enabled(Feature::ExportAlpha);
        let preview_enabled = self.enabled(Feature::ExportPreview);
        #[cfg(windows)]
        let clipboard_enabled = self.enabled(Feature::EditClipboard);
        #[cfg(not(windows))]
        let clipboard_enabled = false;
        if !self.editor.open || !enabled {
            self.editor.export_preview.invalidate();
            return;
        }
        let checkerboard = self.transparency_texture(ctx).id();
        let panel = &mut self.editor;
        if panel.load.is_some()
            && let Some(result) = panel.load.as_ref().and_then(take_result)
        {
            panel.load = None;
            match result {
                Ok(image) => {
                    panel.original = Some(Surface::new(ctx, "edit-source", image));
                    panel.message = None;
                }
                Err(error) => panel.message = Some(Err(error)),
            }
        }
        if let Some((revision, receiving)) = &panel.rendering
            && let Some(result) = take_result(receiving)
        {
            if *revision == panel.revision {
                match result {
                    Ok(image) => {
                        panel.edited = Some(Surface::new(ctx, "edit-result", image));
                        panel.message = None;
                    }
                    Err(error) => {
                        panel.edited = None;
                        panel.message = Some(Err(error));
                    }
                }
            }
            panel.rendering = None;
        }
        if let Some(result) = panel.save.as_ref().and_then(take_result) {
            panel.save = None;
            panel.message = Some(result);
        }
        let is_enabled = |edit: &Edit| self.settings.enabled(details(edit));
        panel.request_update(ctx, is_enabled);
        if let Some(when) = panel.rerender
            && panel.rendering.is_none()
        {
            if let Some(remaining) = when.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(remaining);
            } else if let Some(source) = &panel.original {
                panel.rerender = None;
                let original = Arc::clone(&source.pixels);
                let edits = panel.active_edits.clone();
                if edits.is_empty() {
                    panel.edited = None;
                    panel.message = None;
                } else {
                    panel.rendering = Some((
                        panel.revision,
                        worker(ctx.clone(), move || {
                            edits
                                .iter()
                                .try_fold((*original).clone(), |image, edit| {
                                    edit.apply(image).map_err(|error| error.to_string())
                                })
                                .map(CpuSurface::new)
                        }),
                    ));
                }
            }
        }
        let mut open = true;
        let mut saving = None;
        #[cfg(windows)]
        let mut copy_image = false;
        #[cfg(windows)]
        let mut paste_image = false;
        let mut help = None;
        let mut update_preset = None;
        let before = panel.edits.clone();
        #[cfg(windows)]
        if let Some(result) = panel.clipboard.as_ref().and_then(take_result) {
            panel.clipboard = None;
            match result {
                Ok(ClipboardResult::Copied) => panel.clipboard_message = true,
                Ok(ClipboardResult::Pasted(pixels)) if clipboard_enabled => {
                    let (left, top) = panel
                        .selection
                        .as_ref()
                        .map_or((0.0, 0.0), |region| (region.left, region.top));
                    panel.edits.push(Edit::Paste {
                        pixels: crate::edits::PastedPixels(Arc::new(pixels)),
                        left,
                        top,
                    });
                    panel.selected = panel.edits.len() - 1;
                    panel.show_original = false;
                }
                Ok(ClipboardResult::Pasted(_)) => {}
                Err(error) => panel.message = Some(Err(error)),
            }
        }
        let mut history_jump = false;
        egui::Window::new("画像編集")
            .default_width(900.0)
            .default_height(580.0)
            .open(&mut open)
            .show(ctx, |ui| {
                if let Some(path) = &panel.source {
                    ui.add(
                        egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy())
                            .truncate(),
                    )
                    .on_hover_text(path.display().to_string());
                } else {
                    ui.label("クリップボードの画像");
                }
                if panel.load.is_some() {
                    ui.spinner();
                }
                ui.horizontal(|ui| {
                    if let Some(original) = &panel.original {
                        let current = if panel.show_original {
                            original
                        } else {
                            panel.edited.as_ref().unwrap_or(original)
                        };
                        let (width, height) = current.pixels.dimensions();
                        ui.label(format!("{width} × {height} px"));
                    }
                    if panel.rerender.is_some() || panel.rendering.is_some() || panel.save.is_some()
                    {
                        ui.spinner();
                    }
                    ui.toggle_value(&mut panel.show_original, "元の写真を表示");
                    if history {
                        if ui
                            .add_enabled(!panel.past.is_empty(), egui::Button::new("取り消す"))
                            .clicked()
                            && let Some(previous) = panel.past.pop()
                        {
                            panel
                                .future
                                .push(std::mem::replace(&mut panel.edits, previous));
                            history_jump = true;
                        }
                        if ui
                            .add_enabled(!panel.future.is_empty(), egui::Button::new("やり直す"))
                            .clicked()
                            && let Some(next) = panel.future.pop()
                        {
                            panel.past.push(std::mem::replace(&mut panel.edits, next));
                            history_jump = true;
                        }
                    }
                    if ui.small_button("ヘルプ").clicked() {
                        help = Some(Feature::ImageEditor);
                    }
                });
                ui.separator();
                ui.horizontal_top(|ui| {
                    let width = (ui.available_width() - 260.0).max(150.0);
                    let height = (ctx.content_rect().height() - 225.0).clamp(220.0, 550.0);
                    panel.preview(ui, vec2(width, height), checkerboard, is_enabled);
                    ui.vertical(|ui| {
                        ui.set_width(250.0);
                        ui.menu_button("処理を追加", |ui| {
                            for edit in Edit::available().into_iter().filter(is_enabled) {
                                if ui.button(edit.label()).clicked() {
                                    panel.edits.push(edit);
                                    panel.selected = panel.edits.len() - 1;
                                    ui.close();
                                }
                            }
                        });
                        egui::ScrollArea::vertical()
                            .max_height(145.0)
                            .show(ui, |ui| {
                                for (index, edit) in panel.edits.iter().enumerate() {
                                    if ui
                                        .selectable_label(panel.selected == index, edit.label())
                                        .clicked()
                                    {
                                        panel.selected = index;
                                    }
                                }
                            });
                        let r = panel.selected.min(panel.edits.len().saturating_sub(1));
                        if r < panel.edits.len() {
                            panel.selected = r;
                            ui.horizontal_wrapped(|ui| {
                                if ui.add_enabled(r > 0, egui::Button::new("上へ")).clicked() {
                                    panel.edits.swap(r, r - 1);
                                    panel.selected -= 1;
                                }
                                if ui
                                    .add_enabled(
                                        r + 1 < panel.edits.len(),
                                        egui::Button::new("下へ"),
                                    )
                                    .clicked()
                                {
                                    panel.edits.swap(r, r + 1);
                                    panel.selected += 1;
                                }
                                if ui.button("取り除く").clicked() {
                                    panel.edits.remove(panel.selected);
                                }
                            });
                        }
                        let last = panel.edits.len().saturating_sub(1);
                        if let Some(edit) = panel.edits.get_mut(panel.selected) {
                            ui.separator();
                            if is_enabled(edit) {
                                self.keyboard_editing |= edit_controls(ui, edit);
                                if panel.selected == 0 {
                                    let prompt = match edit {
                                        Edit::Crop(_) | Edit::FixedCrop(_) => {
                                            Some("プレビューで範囲を指定")
                                        }
                                        Edit::RedEye { .. } => Some("プレビューで目の範囲を指定"),
                                        _ => None,
                                    };
                                    if let Some(prompt) = prompt {
                                        ui.toggle_value(&mut panel.mark_region, prompt);
                                        if panel.mark_region {
                                            panel.mark_selection = false;
                                            panel.mark_drawing = false;
                                        }
                                    }
                                }
                                if matches!(edit, Edit::Draw(_)) {
                                    if panel.selected == last {
                                        if ui
                                            .toggle_value(
                                                &mut panel.mark_drawing,
                                                "プレビュー上で描く",
                                            )
                                            .changed()
                                            && panel.mark_drawing
                                        {
                                            panel.mark_region = false;
                                            panel.mark_selection = false;
                                            panel.show_original = false;
                                        }
                                    } else {
                                        ui.weak("処理の最後に置くと、写真の上でドラッグできます。");
                                    }
                                }
                                let presets = if crop_presets && PresetKind::Crop.accepts(edit) {
                                    Some((
                                        PresetKind::Crop,
                                        &mut panel.crop_preset,
                                        &self.settings.crop_presets,
                                    ))
                                } else if effect_presets && PresetKind::Effect.accepts(edit) {
                                    Some((
                                        PresetKind::Effect,
                                        &mut panel.effect_preset,
                                        &self.settings.effect_presets,
                                    ))
                                } else {
                                    None
                                };
                                if let Some((kind, name, presets)) = presets {
                                    let (typing, change) =
                                        preset_controls(ui, kind, edit, name, presets, is_enabled);
                                    self.keyboard_editing |= typing;
                                    update_preset = change;
                                }
                                if ui.small_button("この処理のヘルプ").clicked() {
                                    help = Some(details(edit));
                                }
                            } else {
                                ui.label("この処理は機能設定でオフになっています");
                            }
                        }
                    });
                });
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    let format = panel.format.get_or_insert(Format::Png);
                    egui::ComboBox::from_id_salt("editor-format")
                        .selected_text(format.label())
                        .show_ui(ui, |ui| {
                            for choice in Format::available(bmp) {
                                ui.selectable_value(format, choice, choice.label());
                            }
                        });
                    if encoding_enabled {
                        super::export_preview::encoding_controls(
                            ui,
                            *format,
                            panel.quality.get_or_insert(90),
                            &mut panel.encoding,
                        );
                    }
                    if alpha {
                        super::export_preview::alpha_controls(
                            ui,
                            Some(*format),
                            &mut panel.encoding,
                        );
                    }
                    if color_depth {
                        super::export_preview::color_depth_controls(
                            ui,
                            *format,
                            &mut panel.encoding,
                            alpha,
                        );
                    }
                    let format_enabled = format.enabled(bmp);
                    if !format_enabled {
                        ui.label("BMP書き出しは機能設定でオフです。出力形式を選んでください。");
                    }
                    let ready = panel.output_ready();
                    if ui
                        .add_enabled(
                            ready && format_enabled,
                            egui::Button::new("別ファイルに保存…"),
                        )
                        .clicked()
                    {
                        saving = Some(false);
                    }
                    if save_region || clipboard_enabled {
                        if ui
                            .toggle_value(&mut panel.mark_selection, "選択範囲を指定")
                            .changed()
                            && panel.mark_selection
                        {
                            panel.mark_region = false;
                            panel.mark_drawing = false;
                        }
                        if panel.selection.is_some() && ui.small_button("選択を解除").clicked()
                        {
                            panel.selection = None;
                        }
                    }
                    if save_region
                        && ui
                            .add_enabled(
                                ready && format_enabled && panel.selection.is_some(),
                                egui::Button::new("選択範囲を保存…"),
                            )
                            .clicked()
                    {
                        saving = Some(true);
                    }
                    #[cfg(windows)]
                    if clipboard_enabled {
                        let can_copy = ready && panel.clipboard.is_none();
                        copy_image = ui
                            .add_enabled(can_copy, egui::Button::new("画像をコピー"))
                            .clicked();
                        paste_image = ui
                            .add_enabled(can_copy, egui::Button::new("画像を貼り付け"))
                            .clicked();
                        if panel.clipboard_message {
                            ui.label("画像をコピーしました");
                        }
                    }
                });
                if preview_enabled {
                    let can_select = save_region && panel.selection.is_some();
                    if can_select {
                        ui.checkbox(&mut panel.preview_region, "選択範囲をプレビュー");
                    }
                    let recipe = panel.output_recipe(encoding_enabled, color_depth, alpha);
                    let region = can_select && panel.preview_region;
                    let source = if panel.output_ready() && recipe.format.enabled(bmp) {
                        panel.output_surface(region).map(|surface| {
                            super::export_preview::ImageSource::Editor {
                                pixels: Arc::clone(&surface.pixels),
                                region: if region {
                                    panel.selection.clone()
                                } else {
                                    None
                                },
                            }
                        })
                    } else {
                        None
                    };
                    panel.export_preview.ui(ui, source, recipe, checkerboard);
                } else {
                    panel.export_preview.invalidate();
                }
                if let Some(result) = &panel.message {
                    match result {
                        Ok(path) => {
                            ui.label(format!("保存しました  {}", path.display()));
                        }
                        Err(error) => {
                            ui.colored_label(accent_color(), error);
                        }
                    }
                }
            });
        panel.open = open;
        if before != panel.edits {
            if history && !history_jump {
                if panel.past.len() == 48 {
                    panel.past.remove(0);
                }
                panel.past.push(before);
                panel.future.clear();
            }
            panel.request_update(ctx, is_enabled);
            saving = None;
        }
        if let Some(region) = saving {
            panel.save_copy(ctx, region, encoding_enabled, color_depth, alpha);
        }
        #[cfg(windows)]
        if copy_image {
            self.copy_editor_image(ctx);
        }
        #[cfg(windows)]
        if paste_image {
            self.paste_editor_image(ctx);
        }
        if let Some(change) = update_preset {
            let presets = match change.kind {
                PresetKind::Crop => &mut self.settings.crop_presets,
                PresetKind::Effect => &mut self.settings.effect_presets,
            };
            if let Some(edit) = change.value {
                presets.insert(change.name, edit);
            } else {
                presets.remove(&change.name);
            }
            self.persist();
        }
        if let Some(feature) = help {
            self.open_help_topic(feature.label());
        }
        #[cfg(feature = "qa")]
        if (crate::qa::photo_effects() || crate::qa::photo_drawing())
            && self.editor.edited.is_some()
            && self.editor.rendering.is_none()
            && self.editor.rerender.is_none()
            && let Some(probe) = self.probe.as_mut()
        {
            let screenshot = if crate::qa::photo_drawing() {
                "photo-drawing.png"
            } else {
                "photo-effects.png"
            };
            probe.capture_stable_surface(ctx, screenshot);
        }
    }
}

fn editor_for(path: PathBuf, load: Receiver<Result<CpuSurface>>) -> Panel {
    Panel {
        open: true,
        source: Some(path),
        load: Some(load),
        ..Panel::default()
    }
}

impl Surface {
    fn new(ctx: &Context, label: &str, image: CpuSurface) -> Self {
        Self {
            pixels: Arc::new(image.pixels),
            texture: ctx.load_texture(label, image.preview, egui::TextureOptions::LINEAR),
        }
    }
}

impl CpuSurface {
    fn new(image: RgbaImage) -> Self {
        let (width, height) = image.dimensions();
        let max = width.max(height);
        let preview = if max > 1600 {
            let scale = 1600.0 / f64::from(max);
            Some(image::imageops::thumbnail(
                &image,
                (f64::from(width) * scale).round().max(1.0) as u32,
                (f64::from(height) * scale).round().max(1.0) as u32,
            ))
        } else {
            None
        };
        let bytes = preview.as_ref().unwrap_or(&image);
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [bytes.width() as usize, bytes.height() as usize],
            bytes.as_raw(),
        );
        Self {
            pixels: image,
            preview: color,
        }
    }
}

impl Panel {
    fn request_update(&mut self, ctx: &Context, enabled: impl Fn(&Edit) -> bool) {
        let active = self
            .edits
            .iter()
            .filter(|edit| enabled(edit))
            .filter_map(|edit| match edit {
                Edit::Draw(drawing) if drawing.shapes.is_empty() => None,
                Edit::Draw(drawing) => Some(Edit::Draw(Drawing {
                    shapes: drawing.shapes.clone(),
                    ..Drawing::default()
                })),
                _ => Some(edit.clone()),
            })
            .collect::<Vec<_>>();
        if active != self.active_edits {
            self.active_edits = active;
            self.revision = self.revision.wrapping_add(1);
            self.rerender = Some(Instant::now() + Duration::from_millis(120));
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    fn preview(
        &mut self,
        ui: &mut Ui,
        size: egui::Vec2,
        checkerboard: egui::TextureId,
        enabled: impl Fn(&Edit) -> bool,
    ) {
        let marking_edit = self.mark_region
            && self.selected == 0
            && self.edits.first().is_some_and(|edit| {
                matches!(
                    edit,
                    Edit::Crop(_) | Edit::FixedCrop(_) | Edit::RedEye { .. }
                ) && enabled(edit)
            });
        let drawing_selected = !self.show_original
            && self.selected + 1 == self.edits.len()
            && self
                .edits
                .last()
                .is_some_and(|edit| matches!(edit, Edit::Draw(_)) && enabled(edit));
        let drawing_on_preview = drawing_selected && self.mark_drawing;
        let (area, response) = ui.allocate_exact_size(
            size,
            if marking_edit || self.mark_selection || drawing_on_preview {
                Sense::drag()
            } else {
                Sense::hover()
            },
        );
        ui.painter().rect_filled(area, 3.0, surface_fill());
        let chosen = if marking_edit || self.show_original {
            self.original.as_ref()
        } else {
            self.edited.as_ref().or(self.original.as_ref())
        };
        let Some(surface) = chosen else { return };
        let texture = &surface.texture;
        let scale =
            (area.width() / texture.size_vec2().x).min(area.height() / texture.size_vec2().y);
        let picture = Rect::from_center_size(area.center(), texture.size_vec2() * scale);
        ui.painter().image(
            checkerboard,
            picture,
            Rect::from_min_size(pos2(0.0, 0.0), picture.size() / 18.0),
            Color32::WHITE,
        );
        ui.painter().image(
            texture.id(),
            picture,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        if drawing_selected && let Some(Edit::Draw(drawing)) = self.edits.last_mut() {
            let painter = ui.painter().with_clip_rect(picture);
            if drawing.grid {
                let divisions = drawing.divisions.clamp(2, 32);
                for step in 1..divisions {
                    let t = f32::from(step) / f32::from(divisions);
                    let x = egui::lerp(picture.left()..=picture.right(), t);
                    let y = egui::lerp(picture.top()..=picture.bottom(), t);
                    let line = Stroke::new(1.0, Color32::from_white_alpha(75));
                    painter.line_segment([pos2(x, picture.top()), pos2(x, picture.bottom())], line);
                    painter.line_segment([pos2(picture.left(), y), pos2(picture.right(), y)], line);
                }
            }
            if drawing_on_preview {
                read_preview_drag(
                    ui,
                    &response,
                    picture,
                    &mut self.drag_origin,
                    &mut self.drag_end,
                );
                if let Some((from, to)) = self.drag_origin.zip(self.drag_end) {
                    let point = |cursor: Pos2| {
                        [
                            (cursor.x - picture.left()) / picture.width(),
                            (cursor.y - picture.top()) / picture.height(),
                        ]
                    };
                    let shape = drawing.shape(point(from), point(to));
                    let one_dimension =
                        matches!(shape.style.kind, ShapeKind::Line | ShapeKind::Arrow);
                    let valid = if one_dimension {
                        from.distance(to) >= 2.0 && shape.start != shape.end
                    } else {
                        (from.x - to.x).abs() >= 2.0
                            && (from.y - to.y).abs() >= 2.0
                            && shape.start[0] != shape.end[0]
                            && shape.start[1] != shape.end[1]
                    };
                    if valid {
                        preview_shape(&painter, picture, surface.pixels.dimensions(), &shape);
                        if response.drag_stopped() {
                            drawing.shapes.push(shape);
                        }
                    }
                }
                if response.drag_stopped() {
                    self.drag_origin = None;
                    self.drag_end = None;
                }
                return;
            }
        }
        if marking_edit || self.mark_selection || self.selection.is_some() {
            read_preview_drag(
                ui,
                &response,
                picture,
                &mut self.drag_origin,
                &mut self.drag_end,
            );
            let drawn = self
                .drag_origin
                .zip(self.drag_end)
                .map(|(start, end)| Rect::from_two_pos(start, end));
            let region = drawn.map(|drawn| Crop {
                left: (drawn.left() - picture.left()) / picture.width(),
                top: (drawn.top() - picture.top()) / picture.height(),
                right: (drawn.right() - picture.left()) / picture.width(),
                bottom: (drawn.bottom() - picture.top()) / picture.height(),
            });
            let (width, height) = surface.pixels.dimensions();
            let outline = |[x, y, w, h]: [u32; 4], ellipse: bool| {
                let top = picture.top() + picture.height() * y as f32 / height as f32;
                let left = picture.left() + picture.width() * x as f32 / width as f32;
                let size = vec2(
                    picture.width() * w as f32 / width as f32,
                    picture.height() * h as f32 / height as f32,
                );
                let bounds = Rect::from_min_size(pos2(left, top), size);
                if ellipse {
                    ui.painter().add(egui::Shape::ellipse_stroke(
                        bounds.center(),
                        bounds.size() / 2.0,
                        Stroke::new(2.0, accent_color()),
                    ));
                } else {
                    ui.painter().rect_stroke(
                        bounds,
                        0.0,
                        Stroke::new(2.0, accent_color()),
                        egui::StrokeKind::Inside,
                    );
                }
            };
            if !marking_edit {
                if let Some(region) = region.as_ref().or(self.selection.as_ref()) {
                    outline(region.bounds(width, height), false);
                }
            } else if let Some(edit) = self.edits.first() {
                match edit {
                    Edit::Crop(crop) => {
                        outline(region.as_ref().unwrap_or(crop).bounds(width, height), false)
                    }
                    Edit::FixedCrop(fixed) => {
                        let mut candidate = fixed.clone();
                        if let Some(region) = &region {
                            candidate.region = region.clone();
                        }
                        if let Ok(bounds) = candidate.bounds(width, height) {
                            outline(bounds, false);
                        }
                    }
                    Edit::RedEye { regions, .. } => {
                        for region in regions.iter().chain(region.iter()) {
                            outline(region.bounds(width, height), true);
                        }
                    }
                    _ => {}
                }
            }
            if response.drag_stopped() {
                if drawn.is_some_and(|rect| rect.width() > 2.0 && rect.height() > 2.0)
                    && let Some(region) = region
                {
                    if self.mark_selection {
                        self.selection = Some(region);
                        self.mark_selection = false;
                    } else if let Some(edit) = self.edits.first_mut() {
                        match edit {
                            Edit::Crop(crop) => *crop = region,
                            Edit::FixedCrop(fixed) => fixed.region = region,
                            Edit::RedEye { regions, .. } => regions.push(region),
                            _ => {}
                        }
                        self.mark_region = matches!(edit, Edit::RedEye { .. });
                    }
                }
                self.drag_origin = None;
                self.drag_end = None;
            }
        }
    }

    fn output_ready(&self) -> bool {
        self.original.is_some()
            && self.rerender.is_none()
            && self.rendering.is_none()
            && self.save.is_none()
            && (self.active_edits.is_empty() || self.edited.is_some())
    }

    fn visible_surface(&self) -> Option<&Surface> {
        if self.show_original || (self.mark_region && self.selected == 0) {
            self.original.as_ref()
        } else {
            self.edited.as_ref().or(self.original.as_ref())
        }
    }

    fn output_surface(&self, save_region: bool) -> Option<&Surface> {
        if save_region {
            self.visible_surface()
        } else {
            self.edited.as_ref().or(self.original.as_ref())
        }
    }

    fn output_recipe(&self, encoding_enabled: bool, color_depth: bool, alpha: bool) -> Recipe {
        let mut recipe = Recipe {
            format: self.format.unwrap_or(Format::Png),
            ..Recipe::default()
        };
        if encoding_enabled {
            recipe.quality = self.quality.unwrap_or(90);
        }
        recipe.encoding = self
            .encoding
            .enabled_options(encoding_enabled, color_depth, alpha);
        recipe
    }

    fn save_copy(
        &mut self,
        ctx: &Context,
        save_region: bool,
        encoding_enabled: bool,
        color_depth: bool,
        alpha: bool,
    ) {
        let Some(surface) = self.output_surface(save_region) else {
            return;
        };
        let selection = if save_region {
            let Some(selection) = &self.selection else {
                return;
            };
            Some(selection.clone())
        } else {
            None
        };
        let recipe = self.output_recipe(encoding_enabled, color_depth, alpha);
        let format = recipe.format;
        let extension = format.extension();
        let stem = self
            .source
            .as_deref()
            .and_then(Path::file_stem)
            .unwrap_or(std::ffi::OsStr::new("クリップボード"))
            .to_string_lossy();
        let mut picker = rfd::FileDialog::new()
            .add_filter(format.label(), &[extension])
            .set_file_name(format!("{stem}-編集.{extension}"));
        if let Some(parent) = self.source.as_deref().and_then(Path::parent) {
            picker = picker.set_directory(parent);
        }
        let Some(path) = picker.save_file() else {
            return;
        };
        let path = path.with_extension(extension);
        let pixels = Arc::clone(&surface.pixels);
        self.message = None;
        self.save = Some(worker(ctx.clone(), move || {
            let folder = path.parent().ok_or("保存先フォルダを指定してください")?;
            let mut pending =
                tempfile::NamedTempFile::new_in(folder).map_err(|error| error.to_string())?;
            let image = if let Some(selection) = selection {
                let [x, y, w, h] = selection.bounds(pixels.width(), pixels.height());
                image::imageops::crop_imm(&*pixels, x, y, w, h).to_image()
            } else {
                (*pixels).clone()
            };
            export::write_image(&DynamicImage::ImageRgba8(image), &mut pending, recipe)
                .map_err(|error| error.to_string())?;
            pending.persist_noclobber(&path).map_err(|failure| {
                format!("新しいファイルとして保存できません ({})", failure.error)
            })?;
            Ok(path)
        }));
    }
}

fn read_preview_drag(
    ui: &Ui,
    response: &egui::Response,
    picture: Rect,
    start: &mut Option<Pos2>,
    end: &mut Option<Pos2>,
) {
    if response.drag_started() {
        *start = ui
            .input(|input| input.pointer.press_origin())
            .filter(|point| picture.contains(*point));
        *end = None;
    }
    if (response.dragged() || response.drag_stopped())
        && start.is_some()
        && let Some(cursor) = response.interact_pointer_pos()
    {
        *end = Some(picture.clamp(cursor));
    }
}

fn preview_shape(
    painter: &egui::Painter,
    picture: Rect,
    dimensions: (u32, u32),
    shape: &DrawShape,
) {
    let (width, height) = (dimensions.0 as f32, dimensions.1 as f32);
    let view_scale = vec2(picture.width() / width, picture.height() / height);
    let point = |[x, y]: DrawPoint| picture.min + vec2(x * view_scale.x, y * view_scale.y);
    let rgba = |[r, g, b, a]: [u8; 4]| Color32::from_rgba_unmultiplied(r, g, b, a);
    let pen = Stroke::new(
        (shape.style.width as f32 * view_scale.x).max(0.7),
        rgba(shape.style.stroke),
    );
    let fill = rgba(shape.style.fill);
    match shape.geometry(width, height) {
        Geometry::Lines(segments) => {
            for segment in segments {
                painter.line_segment(segment.map(point), pen);
            }
        }
        Geometry::Polygon(vertices) => {
            let points: Vec<_> = vertices.into_iter().map(point).collect();
            if shape.style.filled {
                if shape.style.kind == ShapeKind::Speech {
                    painter.rect_filled(Rect::from_min_max(points[0], points[2]), 0.0, fill);
                    painter.add(egui::Shape::convex_polygon(
                        points[4..=6].to_vec(),
                        fill,
                        Stroke::NONE,
                    ));
                } else {
                    painter.add(egui::Shape::convex_polygon(
                        points.clone(),
                        fill,
                        Stroke::NONE,
                    ));
                }
            }
            painter.add(egui::Shape::closed_line(points, pen));
        }
        Geometry::Ellipse { center, radius } => {
            let center = point(center);
            let radius = vec2(radius[0] * view_scale.x, radius[1] * view_scale.y);
            if shape.style.filled {
                painter.add(egui::Shape::ellipse_filled(center, radius, fill));
            }
            painter.add(egui::Shape::ellipse_stroke(center, radius, pen));
        }
        Geometry::Text => {}
    }
    let Some([left, top, right, bottom]) = shape.text_box(width, height) else {
        return;
    };
    if !shape.style.text.trim().is_empty() {
        let bounds = Rect::from_min_max(point([left, top]), point([right, bottom]));
        let [r, g, b] = shape.style.text_color;
        let color = Color32::from_rgb(r, g, b);
        let text = painter.layout(
            shape.style.text.clone(),
            FontId::proportional((shape.style.font_size as f32 * view_scale.y).max(1.0)),
            color,
            bounds.width().max(1.0),
        );
        painter
            .with_clip_rect(bounds.intersect(picture))
            .galley(bounds.min, text, color);
    }
}

#[cfg(test)]
mod drawing_tests {
    use super::*;

    #[test]
    fn preview_drag_adds_a_horizontal_line_using_grid_coordinates() {
        let ctx = Context::default();
        let mut panel = Panel {
            original: Some(Surface::new(
                &ctx,
                "annotation-fixture",
                CpuSurface::new(RgbaImage::from_pixel(
                    320,
                    240,
                    image::Rgba([20, 20, 20, 255]),
                )),
            )),
            edits: vec![Edit::Draw(Drawing {
                snap: true,
                tool: ShapeStyle {
                    kind: ShapeKind::Line,
                    ..Default::default()
                },
                ..Default::default()
            })],
            mark_drawing: true,
            ..Panel::default()
        };
        let checker = ctx.load_texture(
            "checker-fixture",
            egui::ColorImage::filled([2, 2], Color32::BLACK),
            egui::TextureOptions::NEAREST_REPEAT,
        );
        let start = pos2(70.0, 90.0);
        let end = pos2(250.0, 90.0);
        for events in [
            vec![egui::Event::PointerMoved(start)],
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerMoved(end)],
            vec![egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480.0, 350.0))),
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                panel.preview(ui, vec2(320.0, 240.0), checker.id(), |_| true);
            });
        }
        let Edit::Draw(drawing) = &panel.edits[0] else {
            unreachable!()
        };
        assert_eq!(drawing.shapes.len(), 1);
        let shape = &drawing.shapes[0];
        assert_eq!(shape.start[1], shape.end[1]);
        assert!(shape.start[0] < shape.end[0]);
        assert!((shape.start[0] * 8.0).fract() == 0.0);
    }
}

pub(super) fn worker<T: Send + 'static>(
    ctx: Context,
    run: impl FnOnce() -> Result<T> + Send + 'static,
) -> Receiver<Result<T>> {
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = send.send(run());
        ctx.request_repaint();
    });
    receive
}

pub(super) fn take_result<T>(pending: &Receiver<Result<T>>) -> Option<Result<T>> {
    match pending.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("画像の処理が終了しました".into())),
    }
}

fn curve_controls(ui: &mut Ui, values: &mut [u8; 5]) {
    let inputs = crate::edits::CURVE_POINTS;
    let size = vec2(ui.available_width().clamp(115.0, 245.0), 128.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let chart = rect.shrink(8.0);
    let point = |input: u8, output: u8| {
        pos2(
            egui::lerp(chart.left()..=chart.right(), f32::from(input) / 255.0),
            egui::lerp(chart.bottom()..=chart.top(), f32::from(output) / 255.0),
        )
    };
    if let Some(cursor) = response.interact_pointer_pos() {
        let drag = response.id.with("held curve control point");
        if response.drag_started() || response.clicked() {
            let nearest = inputs
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    (point(**a, 0).x - cursor.x)
                        .abs()
                        .total_cmp(&(point(**b, 0).x - cursor.x).abs())
                })
                .map(|(index, _)| index);
            if let Some(nearest) = nearest {
                ui.data_mut(|data| data.insert_temp(drag, nearest));
            }
        }
        if (response.dragged() || response.clicked())
            && let Some(index) = ui.data(|data| data.get_temp::<usize>(drag))
        {
            values[index] = (((chart.bottom() - cursor.y) / chart.height()) * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    let painter = ui.painter();
    painter.rect_filled(rect, 4, ui.visuals().extreme_bg_color);
    let grid = ui.visuals().widgets.noninteractive.bg_stroke;
    for value in [0, 64, 128, 192, 255] {
        painter.line_segment([point(value, 0), point(value, 255)], grid);
        painter.line_segment([point(0, value), point(255, value)], grid);
    }
    let nodes: Vec<_> = inputs
        .into_iter()
        .zip(*values)
        .map(|(input, output)| point(input, output))
        .collect();
    let color = ui.visuals().selection.stroke.color;
    painter.add(egui::Shape::line(nodes.clone(), Stroke::new(2.0, color)));
    for node in nodes {
        painter.circle_filled(node, 4.0, color);
    }
    if ui
        .add_enabled(*values != inputs, egui::Button::new("リセット"))
        .clicked()
    {
        *values = inputs;
    }
}

fn region_controls(ui: &mut Ui, crop: &mut Crop) {
    for (label, boundary) in [
        ("左", &mut crop.left),
        ("上", &mut crop.top),
        ("右", &mut crop.right),
        ("下", &mut crop.bottom),
    ] {
        ui.add(
            egui::Slider::new(boundary, 0.0..=1.0)
                .text(label)
                .max_decimals(3),
        );
    }
    crop.left = crop.left.min((crop.right - 0.001).max(0.0));
    crop.top = crop.top.min((crop.bottom - 0.001).max(0.0));
    crop.right = crop.right.max(crop.left + 0.001);
    crop.bottom = crop.bottom.max(crop.top + 0.001);
}

fn shape_style_controls(ui: &mut Ui, style: &mut ShapeStyle) -> bool {
    let old = style.kind;
    egui::ComboBox::from_label("図形")
        .selected_text(style.kind.label())
        .show_ui(ui, |ui| {
            for kind in ShapeKind::ALL {
                ui.selectable_value(&mut style.kind, kind, kind.label());
            }
        });
    if style.kind == ShapeKind::Speech && old != style.kind {
        style.filled = true;
    }
    if style.kind != ShapeKind::Text {
        ui.horizontal(|ui| {
            ui.label("線の色");
            ui.color_edit_button_srgba_unmultiplied(&mut style.stroke);
            ui.add(
                egui::DragValue::new(&mut style.width)
                    .range(1..=500)
                    .suffix(" px"),
            );
        });
    }
    if style.kind.is_filled_shape() {
        ui.horizontal(|ui| {
            ui.checkbox(&mut style.filled, "塗りつぶす");
            if style.filled {
                ui.color_edit_button_srgba_unmultiplied(&mut style.fill);
            }
        });
    }
    if style.kind.has_text() {
        ui.horizontal(|ui| {
            ui.label("文字色");
            ui.color_edit_button_srgb(&mut style.text_color);
            ui.add(
                egui::DragValue::new(&mut style.font_size)
                    .range(6..=500)
                    .suffix(" px"),
            );
        });
        ui.add(
            egui::TextEdit::multiline(&mut style.text)
                .hint_text("文字")
                .desired_rows(2)
                .char_limit(512),
        )
        .has_focus()
    } else {
        false
    }
}

fn drawing_controls(ui: &mut Ui, drawing: &mut Drawing) -> bool {
    let mut typing = ui
        .push_id("new-shape", |ui| {
            shape_style_controls(ui, &mut drawing.tool)
        })
        .inner;
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut drawing.grid, "グリッド");
        ui.checkbox(&mut drawing.snap, "グリッドに吸着");
        if drawing.grid || drawing.snap {
            ui.add(
                egui::DragValue::new(&mut drawing.divisions)
                    .range(2..=32)
                    .suffix(" 分割"),
            );
        }
    });
    if ui.small_button("座標で図形を追加").clicked() {
        drawing
            .shapes
            .push(drawing.shape([0.25, 0.25], [0.75, 0.70]));
    }
    let mut remove = None;
    egui::ScrollArea::vertical()
        .id_salt("drawn-shapes")
        .max_height(220.0)
        .show(ui, |ui| {
            for (index, shape) in drawing.shapes.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.collapsing(
                        format!("{} {}", index + 1, shape.style.kind.label()),
                        |ui| {
                            typing |= shape_style_controls(ui, &mut shape.style);
                            for (label, point) in [
                                ("始点 X・Y", &mut shape.start),
                                ("終点 X・Y", &mut shape.end),
                            ] {
                                ui.horizontal(|ui| {
                                    ui.label(label);
                                    for value in point {
                                        ui.add(
                                            egui::DragValue::new(value)
                                                .range(0.0..=1.0)
                                                .speed(0.003)
                                                .max_decimals(3),
                                        );
                                    }
                                });
                            }
                            if ui.small_button("この図形を削除").clicked() {
                                remove = Some(index);
                            }
                        },
                    );
                });
            }
        });
    if let Some(index) = remove {
        drawing.shapes.remove(index);
    }
    typing
}

pub(super) fn edit_controls(ui: &mut Ui, edit: &mut Edit) -> bool {
    let mut typing = false;
    match edit {
        Edit::Orientation {
            degrees,
            flip_x,
            flip_y,
        } => {
            ui.add(egui::Slider::new(degrees, -180.0..=180.0).text("角度"));
            ui.horizontal(|ui| {
                if ui.small_button("左90°").clicked() {
                    *degrees = (*degrees - 90.0 + 180.0).rem_euclid(360.0) - 180.0;
                }
                if ui.small_button("右90°").clicked() {
                    *degrees = (*degrees + 90.0 + 180.0).rem_euclid(360.0) - 180.0;
                }
            });
            ui.checkbox(flip_x, "左右を反転");
            ui.checkbox(flip_y, "上下を反転");
        }
        Edit::Crop(crop) => region_controls(ui, crop),
        Edit::FixedCrop(crop) => {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut crop.size, CropSize::Ratio, "固定比率");
                ui.selectable_value(&mut crop.size, CropSize::Pixels, "固定寸法");
            });
            if crop.size == CropSize::Ratio {
                ui.horizontal_wrapped(|ui| {
                    for (label, ratio) in [
                        ("1:1", [1, 1]),
                        ("4:3", [4, 3]),
                        ("3:2", [3, 2]),
                        ("16:9", [16, 9]),
                        ("4:5", [4, 5]),
                    ] {
                        ui.selectable_value(&mut crop.ratio, ratio, label);
                    }
                });
            }
            ui.horizontal(|ui| {
                let dimensions = match crop.size {
                    CropSize::Ratio => &mut crop.ratio,
                    CropSize::Pixels => &mut crop.pixels,
                };
                dimension(ui, &mut dimensions[0], "幅");
                dimension(ui, &mut dimensions[1], "高さ");
            });
            region_controls(ui, &mut crop.region);
        }
        Edit::Trim { tolerance } => {
            ui.add(egui::Slider::new(tolerance, 0..=100).text("許容差"));
        }
        Edit::Resize {
            width,
            height,
            mode,
            filter,
            shrink_only,
            enlarge_only,
        } => {
            egui::ComboBox::from_id_salt("edit-size-mode")
                .selected_text(mode.label())
                .show_ui(ui, |ui| {
                    for choice in ResizeMode::ALL {
                        ui.selectable_value(mode, choice, choice.label());
                    }
                });
            ui.horizontal(|ui| {
                let label = match mode {
                    ResizeMode::LongEdge => "長辺",
                    ResizeMode::ShortEdge => "短辺",
                    _ => "幅",
                };
                dimension(ui, width, label);
                if !matches!(mode, ResizeMode::LongEdge | ResizeMode::ShortEdge) {
                    dimension(ui, height, "高さ");
                }
            });
            egui::ComboBox::from_id_salt("edit-size-resample")
                .selected_text(filter.label())
                .show_ui(ui, |ui| {
                    for choice in Resample::ALL {
                        ui.selectable_value(filter, choice, choice.label());
                    }
                });
            if ui.checkbox(shrink_only, "縮小だけ").changed() && *shrink_only {
                *enlarge_only = false;
            }
            if ui.checkbox(enlarge_only, "拡大だけ").changed() && *enlarge_only {
                *shrink_only = false;
            }
        }
        Edit::Canvas {
            width,
            height,
            placement,
            background,
        } => {
            ui.horizontal(|ui| {
                dimension(ui, width, "幅");
                dimension(ui, height, "高さ");
            });
            for (axis, label) in ["横位置", "縦位置"].into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(label);
                    for place in 0..3 {
                        let label =
                            [["左", "中央", "右"], ["上", "中央", "下"]][axis][place as usize];
                        ui.selectable_value(&mut placement[axis], place, label);
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label("背景色");
                ui.color_edit_button_srgba_unmultiplied(background);
            });
        }
        Edit::Tone {
            brightness,
            contrast,
            gamma,
        } => {
            ui.add(egui::Slider::new(brightness, -100..=100).text("明るさ"));
            ui.add(egui::Slider::new(contrast, -100.0..=100.0).text("コントラスト"));
            ui.add(egui::Slider::new(gamma, 0.1..=5.0).text("ガンマ"));
        }
        Edit::Color {
            hue,
            saturation,
            balance,
        } => {
            ui.add(egui::Slider::new(hue, -180..=180).text("色相"));
            ui.add(egui::Slider::new(saturation, 0.0..=3.0).text("彩度"));
            for (label, value) in ["赤", "緑", "青"].into_iter().zip(balance.iter_mut()) {
                ui.add(egui::Slider::new(value, -100..=100).text(label));
            }
        }
        Edit::Levels {
            black,
            white,
            automatic,
        } => {
            ui.checkbox(automatic, "自動で調整");
            if !*automatic {
                ui.add(egui::Slider::new(black, 0..=white.saturating_sub(1)).text("黒点"));
                ui.add(egui::Slider::new(white, black.saturating_add(1)..=255).text("白点"));
            }
        }
        Edit::Curves { values } => curve_controls(ui, values),
        Edit::AutoContrast { clip } => {
            ui.add(
                egui::Slider::new(clip, 0.0..=5.0)
                    .text("両端の除外率")
                    .suffix(" %"),
            );
        }
        Edit::WhiteBalance { warmth, tint } => {
            ui.add(egui::Slider::new(warmth, -100.0..=100.0).text("色温度"));
            ui.add(egui::Slider::new(tint, -100.0..=100.0).text("色かぶり"));
        }
        Edit::ShadowsHighlights {
            shadows,
            highlights,
        } => {
            ui.add(egui::Slider::new(shadows, -100.0..=100.0).text("シャドウ"));
            ui.add(egui::Slider::new(highlights, -100.0..=100.0).text("ハイライト"));
        }
        Edit::ColorMode { mode, threshold } => {
            egui::ComboBox::from_id_salt("edit-color-mode")
                .selected_text(mode.label())
                .show_ui(ui, |ui| {
                    for choice in ColorMode::ALL {
                        ui.selectable_value(mode, choice, choice.label());
                    }
                });
            if *mode == ColorMode::BlackWhite {
                ui.add(egui::Slider::new(threshold, 0..=255).text("境界"));
            }
        }
        Edit::Detail { blur, sharpen } => {
            ui.add(egui::Slider::new(blur, 0.0..=12.0).text("ぼかし"));
            ui.add(egui::Slider::new(sharpen, 0.0..=8.0).text("シャープ"));
        }
        Edit::Denoise {
            mode,
            radius,
            sensitivity,
            strength,
        } => {
            ui.selectable_value(mode, NoiseMode::Smooth, "輪郭を保って平滑化");
            ui.selectable_value(mode, NoiseMode::Speckles, "点状ノイズを除く");
            if *mode == NoiseMode::Smooth {
                ui.add(egui::Slider::new(radius, 1..=5).text("半径").suffix(" px"));
                ui.add(egui::Slider::new(sensitivity, 4..=100).text("明るさの許容差"));
            }
            ui.add(egui::Slider::new(strength, 0..=100).text("強さ"));
        }
        Edit::Edges {
            mode,
            threshold,
            color,
            strength,
        } => {
            ui.selectable_value(mode, EdgeMode::Monochrome, "白黒の輪郭");
            ui.selectable_value(mode, EdgeMode::Overlay, "色付きで重ねる");
            ui.add(egui::Slider::new(threshold, 0..=254).text("しきい値"));
            ui.add(egui::Slider::new(strength, 0..=100).text("強さ"));
            if *mode == EdgeMode::Overlay {
                ui.horizontal(|ui| {
                    ui.label("輪郭の色");
                    ui.color_edit_button_srgb(color);
                });
            }
        }
        Edit::Border { pixels, color } => {
            ui.horizontal(|ui| {
                dimension(ui, pixels, "幅");
                ui.color_edit_button_srgba_unmultiplied(color);
            });
        }
        Edit::Frame(frame) => {
            ui.horizontal_wrapped(|ui| {
                for (style, label) in [
                    (FrameStyle::Matte, "額縁"),
                    (FrameStyle::Double, "二重線"),
                    (FrameStyle::Shadow, "ドロップシャドウ"),
                ] {
                    ui.selectable_value(&mut frame.style, style, label);
                }
            });
            ui.horizontal_wrapped(|ui| {
                dimension(ui, &mut frame.rim, "外側の幅");
                dimension(ui, &mut frame.inset, "内側の幅");
            });
            ui.horizontal(|ui| {
                ui.label("フレーム色");
                ui.color_edit_button_srgba_unmultiplied(&mut frame.outer);
            });
            ui.horizontal(|ui| {
                ui.label(if frame.style == FrameStyle::Shadow {
                    "影の色"
                } else {
                    "内側の色"
                });
                ui.color_edit_button_srgba_unmultiplied(&mut frame.inner);
            });
        }
        Edit::Background { color } => {
            ui.horizontal(|ui| {
                ui.label("背景色");
                ui.color_edit_button_srgb(color);
            });
        }
        Edit::Alpha {
            mode,
            color,
            tolerance,
            feather,
        } => {
            let choices = [
                (AlphaMode::ColorKey, "指定色を透明に"),
                (AlphaMode::Opaque, "不透明にする"),
                (AlphaMode::Luminance, "明るさを透明度に"),
                (AlphaMode::Invert, "透明度を反転"),
            ];
            let label = choices
                .iter()
                .find(|(value, _)| value == mode)
                .map_or("", |(_, label)| *label);
            egui::ComboBox::from_id_salt("edit-alpha-mode")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for (value, label) in choices {
                        ui.selectable_value(mode, value, label);
                    }
                });
            if *mode == AlphaMode::ColorKey {
                ui.horizontal(|ui| {
                    ui.label("透明にする色");
                    ui.color_edit_button_srgb(color);
                });
                ui.add(egui::Slider::new(tolerance, 0..=150).text("許容差"));
                ui.add(egui::Slider::new(feather, 0..=100).text("境界のぼかし"));
            }
        }
        Edit::RedEye { regions, strength } => {
            ui.add(egui::Slider::new(strength, 0..=100).text("強さ"));
            let mut remove = None;
            egui::ScrollArea::vertical()
                .max_height(170.0)
                .show(ui, |ui| {
                    for (index, region) in regions.iter_mut().enumerate() {
                        ui.push_id(index, |ui| {
                            ui.collapsing(format!("範囲 {}", index + 1), |ui| {
                                region_controls(ui, region);
                                if ui.button("この範囲を削除").clicked() {
                                    remove = Some(index);
                                }
                            });
                        });
                    }
                });
            if let Some(index) = remove {
                regions.remove(index);
            }
            if ui.button("数値で範囲を追加").clicked() {
                regions.push(Crop {
                    left: 0.45,
                    right: 0.55,
                    top: 0.45,
                    bottom: 0.55,
                });
            }
        }
        Edit::Paste { left, top, .. } => {
            ui.add(
                egui::Slider::new(left, 0.0..=1.0)
                    .text("左から")
                    .max_decimals(3),
            );
            ui.add(
                egui::Slider::new(top, 0.0..=1.0)
                    .text("上から")
                    .max_decimals(3),
            );
        }
        Edit::Watermark(stamp) => {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut stamp.use_logo, false, "文字");
                ui.selectable_value(&mut stamp.use_logo, true, "画像");
            });
            if stamp.use_logo {
                if ui.button("透かし画像を選ぶ…").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("画像", &["png", "jpg", "jpeg", "webp", "tiff", "bmp"])
                        .pick_file()
                {
                    stamp.logo = Some(path);
                }
                if let Some(path) = &stamp.logo {
                    ui.add(
                        egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy())
                            .truncate(),
                    )
                    .on_hover_text(path.display().to_string());
                }
            } else {
                typing = ui
                    .add(
                        egui::TextEdit::singleline(&mut stamp.text)
                            .hint_text("透かしの文字")
                            .char_limit(200),
                    )
                    .has_focus();
                ui.horizontal(|ui| {
                    ui.label("文字の色");
                    ui.color_edit_button_srgb(&mut stamp.color);
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(if stamp.use_logo {
                    "画像の長辺"
                } else {
                    "文字サイズ"
                });
                ui.add(
                    egui::DragValue::new(&mut stamp.size)
                        .range(8..=if stamp.use_logo { 2048 } else { 512 })
                        .suffix(" px"),
                );
                ui.label("余白");
                ui.add(
                    egui::DragValue::new(&mut stamp.margin)
                        .range(0..=512)
                        .suffix(" px"),
                );
            });
            ui.add(
                egui::Slider::new(&mut stamp.opacity, 0..=100)
                    .suffix(" %")
                    .text("不透明度"),
            );
            for (index, choices) in [["左", "中央", "右"], ["上", "中央", "下"]]
                .into_iter()
                .enumerate()
            {
                ui.horizontal(|ui| {
                    ui.label(if index == 0 { "横位置" } else { "縦位置" });
                    for (value, label) in choices.into_iter().enumerate() {
                        ui.selectable_value(&mut stamp.position[index], value as u8, label);
                    }
                });
            }
        }
        Edit::Draw(drawing) => typing = drawing_controls(ui, drawing),
    }
    typing
}

fn dimension(ui: &mut Ui, value: &mut u32, label: &str) {
    ui.label(label);
    ui.add(
        egui::DragValue::new(value)
            .range(1..=crate::edits::MAX_EDGE)
            .suffix(" px"),
    );
}
