use super::*;
use crate::export::{Format, Recipe, Transform};

pub(super) struct Comparison {
    pub ids: [usize; 2],
    zoom: [f32; 2],
    pan: [Vec2; 2],
    focus: usize,
    info_open: bool,
    wipe: bool,
    boundary: f32,
    generation: Option<generation_compare::Lookup>,
    pub(super) original: bool,
}

pub(super) enum ViewerBackdrop {
    Canvas,
    Checkerboard(TextureHandle),
    Color(Color32),
}

pub(super) struct ImageSizing {
    pub factor: f32,
    pub fit: FitMode,
}

impl Browser {
    pub(super) fn open_comparison(&mut self) {
        if !self.enabled(Feature::Compare) {
            return;
        }
        let mut chosen = self.order.iter().copied().filter(|index| {
            self.selected.contains(index)
                && self.photos[*index].is_still()
                && (!self.photos[*index].raw || self.enabled(Feature::RawDisplay))
        });
        let (Some(left), Some(right)) = (chosen.next(), chosen.next()) else {
            return;
        };
        self.open_comparison_pair([left, right]);
    }

    pub(super) fn open_comparison_pair(&mut self, ids: [usize; 2]) {
        if ids.iter().any(|&index| !self.photos[index].is_still()) {
            return;
        }
        self.comparison = Some(Comparison {
            ids,
            zoom: [1.0; 2],
            pan: [Vec2::ZERO; 2],
            focus: 0,
            info_open: false,
            wipe: false,
            boundary: 0.5,
            generation: None,
            original: false,
        });
        self.pause_photo_thumbnails();
        self.video_thumbs.prioritize([]);
        self.prioritize_view();
    }

    pub(super) fn close_comparison(&mut self, ctx: &Context) {
        #[cfg(windows)]
        if self.review.active && self.viewer.is_some() {
            self.comparison = None;
            self.prioritize_view();
            return;
        }
        self.close_viewer(ctx);
        self.prioritize_view();
    }

    pub(super) fn comparison_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let sync = self.enabled(Feature::SynchronizedZoom);
        let can_zoom = self.enabled(Feature::Zoom);
        let can_focus = self.enabled(Feature::ComparisonFocus);
        let can_info = can_focus && self.enabled(Feature::Info);
        let can_wipe = self.enabled(Feature::ComparisonWipe);
        let can_original = self.enabled(Feature::ComparisonOriginalPixels)
            && self.comparison.as_ref().is_some_and(|comparison| {
                comparison.ids.iter().all(|&index| !self.photos[index].pdf)
            });
        let compare_generation = self.enabled(Feature::GenerationCompare);
        let xmp = self.enabled(Feature::SidecarInfo);
        let json = self.enabled(Feature::GenerationSidecars);
        let zoom_step = self.zoom_step();
        let background = self.viewer_backdrop(&ctx);
        let mut close = false;
        let mut help = false;
        #[cfg(windows)]
        let close_label = if self.review.active {
            "レビューへ戻る"
        } else {
            "一覧に戻る"
        };
        #[cfg(not(windows))]
        let close_label = "一覧に戻る";
        let Some(comparison) = self.comparison.as_mut() else {
            return;
        };
        if !can_wipe {
            comparison.wipe = false;
        }
        if !can_original {
            comparison.original = false;
        }
        ui.horizontal_wrapped(|ui| {
            close = ui.button(close_label).clicked();
            if can_wipe {
                ui.selectable_value(&mut comparison.wipe, false, "横に並べる");
                ui.selectable_value(&mut comparison.wipe, true, "境界で比較");
            }
            if can_original
                && ui
                    .toggle_value(&mut comparison.original, "等倍（100%）")
                    .changed()
            {
                comparison.pan = [Vec2::ZERO; 2];
                comparison.zoom = [1.0; 2];
                ctx.request_repaint();
            }
            if (sync || comparison.wipe) && can_zoom && !comparison.original {
                zoom_buttons(
                    ui,
                    &mut comparison.zoom[0],
                    &mut comparison.pan[0],
                    zoom_step,
                );
                if sync {
                    comparison.zoom[1] = comparison.zoom[0];
                }
            }
            help = ui.small_button("ヘルプ").clicked();
            if compare_generation && ui.small_button("生成条件を比較").clicked() {
                let paths = comparison.ids.map(|id| Arc::clone(&self.photos[id].path));
                comparison.generation = Some(generation_compare::Lookup::start(
                    paths,
                    xmp,
                    json,
                    ctx.clone(),
                ));
            }
        });
        if close {
            self.close_comparison(&ctx);
            return;
        }
        if can_focus {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut comparison.focus, 0, "左の画像");
                ui.selectable_value(&mut comparison.focus, 1, "右の画像");
                if can_info {
                    ui.toggle_value(&mut comparison.info_open, "ファイル情報");
                }
                let label = &self.photos[comparison.ids[comparison.focus]].name;
                ui.add(egui::Label::new(label).truncate());
            });
        }
        if comparison.wipe {
            ui.add(
                egui::Slider::new(&mut comparison.boundary, 0.0..=1.0)
                    .fixed_decimals(2)
                    .show_value(false)
                    .text("比較の境界"),
            );
            let (area, motion) = ui.allocate_exact_size(
                vec2(
                    ui.available_width(),
                    (ui.available_height() - 43.0).max(60.0),
                ),
                Sense::click_and_drag(),
            );
            let boundary = area.left() + area.width() * comparison.boundary;
            if can_focus
                && motion.clicked()
                && let Some(point) = motion.interact_pointer_pos()
            {
                comparison.focus = usize::from(point.x > boundary);
            }
            if motion.dragged() && (comparison.original || comparison.zoom[0] > 1.0) {
                comparison.pan[0] += motion.drag_delta();
            }
            let clips = [
                Rect::from_min_max(area.min, pos2(boundary, area.bottom())),
                Rect::from_min_max(pos2(boundary, area.top()), area.max),
            ];
            let start_pan = comparison.pan[0];
            for (side, clip) in clips.into_iter().enumerate() {
                if clip.width() <= 0.0 {
                    continue;
                }
                let index = comparison.ids[side];
                let frame = comparison_frame(
                    index,
                    comparison.original,
                    &self.original_pixels,
                    &self.full,
                    &self.thumbs,
                );
                let mut pan = start_pan;
                ui.scope(|ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(clip));
                    comparison_surface(ui, area, frame, comparison.zoom[0], &mut pan, &background);
                });
                if side == comparison.focus {
                    comparison.pan[0] = pan;
                }
            }
            if sync {
                comparison.pan[1] = comparison.pan[0];
            }
            ui.painter()
                .vline(boundary, area.y_range(), Stroke::new(2.0, accent_color()));
        } else {
            let height = (ui.available_height() - 86.0).max(75.0);
            let titles = comparison.ids.map(|index| &self.photos[index].name);
            let mut shifted = None;
            ui.columns(2, |columns| {
                for (i, ui) in columns.iter_mut().enumerate() {
                    ui.add(egui::Label::new(titles[i]).truncate());
                    if !sync && can_zoom && !comparison.original {
                        zoom_buttons(
                            ui,
                            &mut comparison.zoom[i],
                            &mut comparison.pan[i],
                            zoom_step,
                        );
                    }
                    let sense = if can_focus {
                        Sense::click_and_drag()
                    } else {
                        Sense::drag()
                    };
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
                    if can_focus && response.clicked() {
                        comparison.focus = i;
                    }
                    if response.dragged() && (comparison.original || comparison.zoom[i] > 1.0) {
                        comparison.pan[i] += response.drag_delta();
                        shifted = Some(i);
                    }
                    let id = comparison.ids[i];
                    let frame = comparison_frame(
                        id,
                        comparison.original,
                        &self.original_pixels,
                        &self.full,
                        &self.thumbs,
                    );
                    comparison_surface(
                        ui,
                        rect,
                        frame,
                        comparison.zoom[i],
                        &mut comparison.pan[i],
                        &background,
                    );
                    if can_focus && i == comparison.focus {
                        ui.painter().rect_stroke(
                            rect,
                            2.0,
                            Stroke::new(1.0, accent_color()),
                            StrokeKind::Inside,
                        );
                    }
                }
            });
            if sync {
                if let Some(i) = shifted {
                    comparison.pan[1 - i] = comparison.pan[i];
                    ctx.request_repaint();
                }
            }
        }
        if let Some(generation) = &mut comparison.generation
            && !generation.ui(&ctx)
        {
            comparison.generation = None;
        }
        #[cfg(feature = "qa")]
        if crate::qa::generation_comparison()
            && comparison
                .generation
                .as_ref()
                .is_some_and(generation_compare::Lookup::differences_ready)
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(&ctx, "generation-diff.png");
        }
        let active = comparison.ids[comparison.focus];
        let info_open = can_info && comparison.info_open;
        #[cfg(feature = "qa")]
        let comparison_ready = comparison
            .ids
            .iter()
            .all(|index| self.full.get(index).is_some_and(Option::is_some));
        #[cfg(feature = "qa")]
        let original_sizes = comparison.ids.map(|index| {
            self.original_pixels
                .get(&index)
                .and_then(Option::as_ref)
                .map(|texture| texture.size())
        });
        #[cfg(feature = "qa")]
        let original_mode = comparison.original;
        if can_focus && self.enabled(Feature::Rating) {
            let path = Arc::clone(&self.photos[active].path);
            let mut marks = self.library.marks(&path).cloned().unwrap_or_default();
            let previous = marks.stars;
            self.rating_editor(ui, &mut marks.stars);
            if previous != marks.stars {
                self.library.update(&path, marks);
                self.marks_changed();
            }
        }
        if info_open {
            self.comparison_info(&ctx, active);
        }
        #[cfg(feature = "qa")]
        if crate::qa::comparison()
            && let Some(probe) = &mut self.probe
        {
            if crate::qa::original_comparison() {
                if original_mode && let [Some(left), Some(right)] = original_sizes {
                    probe.capture_original_comparison(&ctx, [left, right]);
                }
            } else if comparison_ready {
                probe.capture_surface(&ctx, "comparison.png");
            }
        }
        if help {
            self.open_help_topic("比較");
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_comparison(&mut self, ctx: &Context) {
        if !(crate::qa::comparison() || crate::qa::generation_comparison())
            || self.probe.is_none()
            || self.comparison.is_some()
            || self.changes.is_some()
            || self.order.len() < 2
        {
            return;
        }
        self.selected.extend(self.order.iter().take(2).copied());
        self.open_comparison();
        if let Some(comparison) = &mut self.comparison {
            comparison.wipe = true;
            comparison.focus = 1;
            if crate::qa::original_comparison() {
                comparison.original = true;
                comparison.wipe = false;
            }
            if crate::qa::generation_comparison() {
                let paths = comparison.ids.map(|id| Arc::clone(&self.photos[id].path));
                comparison.generation = Some(generation_compare::Lookup::start(
                    paths,
                    true,
                    true,
                    ctx.clone(),
                ));
            }
        }
    }

    fn comparison_info(&mut self, ctx: &Context, index: usize) {
        let mut open = true;
        let path = Arc::clone(&self.photos[index].path);
        egui::Window::new("比較中のファイル情報")
            .open(&mut open)
            .default_width(400.0)
            .show(ctx, |ui| {
                self.info_tabs(ui, false, false);
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        if self.metadata_panel.tab == info::Tab::Basic {
                            self.basic_file_info(ui, index);
                        } else {
                            self.show_metadata(ui, &path);
                        }
                    });
            });
        if !open && let Some(comparison) = &mut self.comparison {
            comparison.info_open = false;
        }
    }

    pub(super) fn zoom_controls(&mut self, ui: &mut Ui) {
        let zoom_step = self.zoom_step();
        let can_zoom = self.enabled(Feature::Zoom);
        let can_rotate = self.enabled(Feature::RotateView);
        let fit_modes = self.fit_options();
        ui.horizontal_wrapped(|ui| {
            if can_zoom && let Some(viewer) = &mut self.viewer {
                if zoom_buttons(ui, &mut viewer.zoom, &mut viewer.pan, zoom_step) {
                    viewer.fit = FitMode::Window;
                }
            }
            if can_zoom && self.zoom_carry_picker(ui) {
                self.persist();
            }
            if can_rotate {
                ui.menu_button("表示を回転", |ui| self.rotation_commands(ui));
            }
            if fit_modes {
                ui.menu_button("画像の収め方", |ui| self.fit_commands(ui));
            }
        });
    }

    pub(super) fn rotation_commands(&mut self, ui: &mut Ui) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let turns = if ui.button("左に90°").clicked() {
            (viewer.quarter_turns + 3) % 4
        } else if ui.button("右に90°").clicked() {
            (viewer.quarter_turns + 1) % 4
        } else if ui
            .add_enabled(viewer.quarter_turns != 0, egui::Button::new("向きを戻す"))
            .clicked()
        {
            0
        } else {
            return;
        };
        viewer.quarter_turns = turns;
        viewer.pan = Vec2::ZERO;
        ui.close();
    }

    fn effective_recipe(&self) -> Recipe {
        let mut recipe = self.export_recipe;
        if !self.enabled(Feature::ExportRotate) {
            recipe.transform = Transform::Unchanged;
        }
        if !self.enabled(Feature::ExportResize) {
            recipe.longest_edge = 0;
        }
        if !self.enabled(Feature::ExportTone) {
            recipe.brightness = 0;
            recipe.contrast = 0.0;
        }
        let compression = self.enabled(Feature::ExportQuality);
        if !compression {
            recipe.quality = Recipe::default().quality;
        }
        recipe.encoding = recipe.encoding.enabled_options(
            compression,
            self.enabled(Feature::ExportColorDepth),
            self.enabled(Feature::ExportAlpha),
        );
        recipe
    }

    pub(super) fn export_window(&mut self, ctx: &Context) {
        #[cfg(feature = "qa")]
        if crate::qa::export_preview()
            && !crate::qa::batch_metadata_preview()
            && !self.export_dialog
            && let Some(index) = self.order.iter().copied().find(|&index| {
                let photo = &self.photos[index];
                photo.is_still()
                    && !photo.raw
                    && (!crate::qa::palette_preview() || photo.name.starts_with("scene-"))
            })
        {
            self.export_dialog = true;
            self.selected.insert(index);
            if crate::qa::palette_preview() {
                self.export_recipe.format = Format::Png;
                self.export_recipe.encoding.depth = export::ColorDepth::Palette16;
            } else if crate::qa::bmp_preview() {
                self.export_recipe.format = Format::Bmp;
                self.export_recipe.encoding.depth = export::ColorDepth::Rgba8;
            } else {
                self.export_recipe.format = Format::Webp;
                self.export_recipe.encoding.webp_lossless = false;
                self.export_recipe.encoding.webp_quality = 28;
            }
            self.export_preview.verify();
        }
        if !self.export_dialog || !self.enabled(Feature::Export) {
            self.export_preview.invalidate();
            return;
        }
        let mut open = true;
        let mut start = false;
        let can_preview = self.enabled(Feature::ExportPreview);
        let bmp = self.enabled(Feature::ExportBmp);
        let can_set_depth = self.enabled(Feature::ExportColorDepth);
        let alpha = self.enabled(Feature::ExportAlpha);
        let checkerboard = self.transparency_texture(ctx).id();
        let options = [
            self.enabled(Feature::ExportRotate),
            self.enabled(Feature::ExportResize),
            self.enabled(Feature::ExportTone),
            self.enabled(Feature::ExportQuality),
        ];
        let selected = self.order.iter().copied().filter(|index| {
            self.selected.contains(index)
                && self.photos[*index].is_still()
                && !self.photos[*index].raw
        });
        let limit = if self.enabled(Feature::BatchExport) {
            usize::MAX
        } else {
            1
        };
        let photos: Vec<_> = selected
            .take(limit)
            .map(|index| self.photos[index].path.to_path_buf())
            .collect();
        egui::Window::new("書き出し")
            .open(&mut open)
            .default_width(360.0)
            .show(ctx, |ui| {
                ui.label(format!("{} 枚をコピーとして書き出す", photos.len()));
                egui::ComboBox::from_id_salt("export-format")
                    .selected_text(self.export_recipe.format.label())
                    .show_ui(ui, |ui| {
                        for format in Format::available(bmp) {
                            ui.selectable_value(
                                &mut self.export_recipe.format,
                                format,
                                format.label(),
                            );
                        }
                    });
                if options[0] {
                    egui::ComboBox::from_id_salt("export-rotation")
                        .selected_text(self.export_recipe.transform.label())
                        .show_ui(ui, |ui| {
                            for transform in Transform::ALL {
                                ui.selectable_value(
                                    &mut self.export_recipe.transform,
                                    transform,
                                    transform.label(),
                                );
                            }
                        });
                }
                if options[1] {
                    ui.horizontal(|ui| {
                        ui.label("長辺の上限");
                        ui.add(
                            egui::DragValue::new(&mut self.export_recipe.longest_edge)
                                .range(0..=32768)
                                .suffix(" px"),
                        );
                        if self.export_recipe.longest_edge == 0 {
                            ui.label("元のサイズ");
                        }
                    });
                }
                if options[2] {
                    ui.add(
                        egui::Slider::new(&mut self.export_recipe.brightness, -100..=100)
                            .text("明るさ"),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.export_recipe.contrast, -50.0..=50.0)
                            .text("コントラスト"),
                    );
                }
                if options[3] {
                    super::export_preview::encoding_controls(
                        ui,
                        self.export_recipe.format,
                        &mut self.export_recipe.quality,
                        &mut self.export_recipe.encoding,
                    );
                }
                if can_set_depth {
                    super::export_preview::color_depth_controls(
                        ui,
                        self.export_recipe.format,
                        &mut self.export_recipe.encoding,
                        alpha,
                    );
                }
                if alpha {
                    super::export_preview::alpha_controls(
                        ui,
                        Some(self.export_recipe.format),
                        &mut self.export_recipe.encoding,
                    );
                }
                let format_enabled = self.export_recipe.format.enabled(bmp);
                if !format_enabled {
                    ui.label("BMP書き出しは機能設定でオフです。出力形式を選んでください。");
                }
                if can_preview && format_enabled {
                    let recipe = self.effective_recipe();
                    let source = photos
                        .first()
                        .cloned()
                        .map(super::export_preview::ImageSource::File);
                    self.export_preview.ui(ui, source, recipe, checkerboard);
                } else {
                    self.export_preview.invalidate();
                }
                ui.separator();
                if let Some(progress) = &self.export_progress {
                    ui.label(format!(
                        "書き出し {} / {} 件 · 失敗 {} 件",
                        progress.written, progress.total, progress.failed
                    ));
                    for failure in &progress.failures {
                        ui.add(egui::Label::new(failure).truncate())
                            .on_hover_text(failure);
                    }
                }
                if ui
                    .add_enabled(
                        self.export_job.is_none() && !photos.is_empty() && format_enabled,
                        egui::Button::new("出力先を選んで実行"),
                    )
                    .clicked()
                {
                    start = true;
                }
            });
        self.export_dialog = open;
        #[cfg(feature = "qa")]
        if crate::qa::export_preview()
            && let Some(bytes) = self.export_preview.verified_size()
            && let Some(probe) = self.probe.as_mut()
        {
            probe.capture_export_preview(ctx, bytes);
        }
        if start {
            if let Some(directory) = rfd::FileDialog::new().set_title("書き出し先").pick_folder()
            {
                let recipe = self.effective_recipe();
                self.export_progress = Some(export::Progress {
                    total: photos.len(),
                    ..Default::default()
                });
                self.export_job = Some(export::start(photos, directory, recipe, ctx.clone()));
            }
        }
    }

    pub(super) fn export_updates(&mut self) {
        if let Some(receive) = &self.export_job {
            loop {
                match receive.try_recv() {
                    Ok(progress) => self.export_progress = Some(progress),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.export_job = None;
                        break;
                    }
                }
            }
        }
    }

    pub(super) fn duplicates_update(&mut self) {
        if let Some(search) = &self.duplicate_job {
            match search.result() {
                Ok(report) => {
                    self.duplicate_report = Some(report);
                    self.duplicate_job = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.duplicate_job = None,
            }
        }
    }

    pub(super) fn duplicates_window(&mut self, ctx: &Context) {
        if !self.enabled(Feature::Duplicates) {
            self.duplicate_job = None;
            self.duplicate_dialog = false;
            return;
        }
        if !self.duplicate_dialog {
            return;
        }
        let mut open = true;
        let mut start = false;
        let mut chosen = None;
        let mut explain = None;
        egui::Window::new("内容が同じファイル")
            .open(&mut open)
            .default_width(480.0)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("現在の一覧の {} 件を照合", self.order.len()));
                    if ui
                        .add_enabled(
                            self.duplicate_job.is_none() && self.order.len() > 1,
                            egui::Button::new("検索"),
                        )
                        .clicked()
                    {
                        start = true;
                    }
                    if self.duplicate_job.is_some() && ui.button("中止").clicked() {
                        self.duplicate_job = None;
                    }
                });
                if let Some(report) = &self.duplicate_report {
                    ui.label(format!(
                        "一致 {} 組 · 未確認 {} 件",
                        report.groups.len(),
                        report.skipped
                    ));
                    egui::ScrollArea::vertical().max_height(320.0).show_rows(
                        ui,
                        30.0,
                        report.groups.len(),
                        |ui, rows| {
                            for row in rows {
                                let group = &report.groups[row];
                                let names =
                                    format!("{} 件 · {}", group.len(), self.photos[group[0]].name);
                                ui.horizontal(|ui| {
                                    if self.enabled(Feature::Selection)
                                        && ui.button("一覧で選択").clicked()
                                    {
                                        chosen = Some(group.clone());
                                    }
                                    if self.enabled(Feature::DuplicateReview)
                                        && ui.small_button("根拠を表示").clicked()
                                    {
                                        explain = Some(group.clone());
                                    }
                                    ui.add(egui::Label::new(names).truncate());
                                });
                            }
                        },
                    );
                } else if self.duplicate_job.is_some() {
                    ui.spinner();
                }
            });
        self.duplicate_dialog = open;
        if let Some(group) = explain {
            self.duplicate_dialog = false;
            self.open_duplicate_details(group, 8, ctx);
        }
        if start {
            let photos = self
                .order
                .iter()
                .map(|&index| (index, self.photos[index].path.to_path_buf()))
                .collect();
            self.duplicate_report = None;
            self.duplicate_job = Some(duplicates::Search::start(photos, ctx.clone()));
        }
        if let Some(ids) = chosen {
            self.selected = ids.into_iter().collect();
            self.preview = self.selected.first().copied();
            self.duplicate_dialog = false;
            self.prioritize_view();
        }
    }
}

struct ComparisonFrame<'a> {
    texture: Option<&'a TextureHandle>,
    attempted: bool,
    fit: FitMode,
    note: Option<&'static str>,
}

fn comparison_frame<'a>(
    index: usize,
    original: bool,
    originals: &'a Images,
    full: &'a Images,
    thumbs: &'a Images,
) -> ComparisonFrame<'a> {
    let preview = full
        .get(&index)
        .and_then(Option::as_ref)
        .or_else(|| thumbs.get(&index).and_then(Option::as_ref));
    let mut frame = ComparisonFrame {
        texture: preview,
        attempted: full.contains_key(&index),
        fit: FitMode::Window,
        note: None,
    };
    if original {
        match originals.get(&index) {
            Some(Some(texture)) => {
                frame.texture = Some(texture);
                frame.fit = FitMode::Pixels;
            }
            Some(None) => frame.note = Some("等倍表示に対応していません"),
            None => frame.note = Some("元画像を読み込み中…"),
        }
    }
    frame
}

fn comparison_surface(
    ui: &Ui,
    area: Rect,
    frame: ComparisonFrame<'_>,
    zoom: f32,
    pan: &mut Vec2,
    background: &ViewerBackdrop,
) {
    ui.painter().rect_filled(area, 4.0, surface_fill());
    if let Some(texture) = frame.texture {
        draw_zoomed(
            ui,
            area,
            texture,
            ImageSizing {
                factor: zoom,
                fit: frame.fit,
            },
            pan,
            background,
            0,
        );
    } else {
        let status = if frame.attempted {
            "表示できません"
        } else {
            "読み込み中…"
        };
        ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            status,
            FontId::proportional(14.0),
            muted_text(),
        );
    }
    if let Some(note) = frame.note {
        let painter = ui.painter().with_clip_rect(area);
        let text = painter.layout_no_wrap(note.to_owned(), FontId::proportional(12.0), text_ink());
        let title = Rect::from_min_size(area.left_top() + vec2(10.0, 10.0), text.size());
        painter.rect_filled(title.expand(4.0), 3.0, surface_fill());
        painter.galley(title.min, text, text_ink());
    }
}

fn zoom_buttons(ui: &mut Ui, zoom: &mut f32, pan: &mut Vec2, step: ZoomStep) -> bool {
    if ui.button("縮小").clicked() {
        *zoom = step.apply(*zoom, -1.0, 1.35);
    }
    let fit = ui.button("フィット").clicked();
    if fit {
        *zoom = 1.0;
        *pan = Vec2::ZERO;
    }
    if ui.button("拡大").clicked() {
        *zoom = step.apply(*zoom, 1.0, 1.35);
    }
    ui.label(format!("{:.0}%", *zoom * 100.0));
    fit
}

pub(super) fn draw_zoomed(
    ui: &Ui,
    area: Rect,
    texture: &TextureHandle,
    sizing: ImageSizing,
    pan: &mut Vec2,
    background: &ViewerBackdrop,
    turns: u8,
) -> Rect {
    let mut image = texture.size_vec2();
    if turns % 2 != 0 {
        image = vec2(image.y, image.x);
    }
    let horizontal = area.width() / image.x;
    let vertical = area.height() / image.y;
    let natural = 1.0 / ui.ctx().pixels_per_point();
    let base = match sizing.fit {
        FitMode::Window => horizontal.min(vertical),
        FitMode::Width => horizontal,
        FitMode::Height => vertical,
        FitMode::Pixels => natural,
        FitMode::ShrinkOnly => horizontal.min(vertical).min(natural),
        FitMode::EnlargeOnly => horizontal.min(vertical).max(natural),
    };
    let scale = base * sizing.factor;
    let size = image * scale;
    let limit = ((size - area.size()) / 2.0).max(Vec2::ZERO);
    *pan = pan.clamp(-limit, limit);
    let rect = Rect::from_center_size(area.center() + *pan, size);
    let painter = ui.painter().with_clip_rect(area);
    match background {
        ViewerBackdrop::Canvas => {}
        ViewerBackdrop::Color(color) => {
            painter.rect_filled(rect, 0.0, *color);
        }
        ViewerBackdrop::Checkerboard(checker) => {
            let visible = rect.intersect(area);
            let uv = Rect::from_min_max(
                ((visible.min - rect.min) / 18.0).to_pos2(),
                ((visible.max - rect.min) / 18.0).to_pos2(),
            );
            painter.image(checker.id(), visible, uv, Color32::WHITE);
        }
    }
    if turns == 0 {
        painter.image(
            texture.id(),
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        let corners = [
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ];
        let uv = [
            pos2(0.0, 0.0),
            pos2(1.0, 0.0),
            pos2(1.0, 1.0),
            pos2(0.0, 1.0),
        ];
        let mut mesh = egui::Mesh::with_texture(texture.id());
        for (i, point) in corners.into_iter().enumerate() {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: point,
                uv: uv[(i + 4 - turns as usize) % 4],
                color: Color32::WHITE,
            });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
    }
    rect
}
