use super::*;
use crate::shortcuts::Action;
use crate::viewer_mouse::{Bindings, ClickAction, WheelAction};

const VIEWER_BUTTONS: [egui::PointerButton; 4] = [
    egui::PointerButton::Primary,
    egui::PointerButton::Middle,
    egui::PointerButton::Extra1,
    egui::PointerButton::Extra2,
];

impl Browser {
    pub(super) fn fit_options(&self) -> bool {
        self.enabled(Feature::FitModes)
            || self.enabled(Feature::OriginalPixels)
            || self.enabled(Feature::FitConditional)
            || self.enabled(Feature::ResizeViewerWindow)
    }

    pub(super) fn fit_commands(&mut self, ui: &mut Ui) {
        let fitting = self.enabled(Feature::FitModes);
        let pdf = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| self.photos[viewer.sequence[viewer.position]].pdf);
        let originals = !pdf && self.enabled(Feature::OriginalPixels);
        let conditional = !pdf && self.enabled(Feature::FitConditional);
        let resize = self.enabled(Feature::ResizeViewerWindow);
        #[cfg(windows)]
        let page = self
            .viewer
            .as_ref()
            .and_then(|viewer| self.document_page(viewer.sequence[viewer.position]));
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        for (mode, available) in [
            (FitMode::Window, true),
            (FitMode::Width, fitting),
            (FitMode::Height, fitting),
            (FitMode::Pixels, originals),
            (FitMode::ShrinkOnly, conditional),
            (FitMode::EnlargeOnly, conditional),
        ] {
            if available
                && ui
                    .selectable_value(&mut viewer.fit, mode, mode.label())
                    .clicked()
            {
                viewer.zoom = 1.0;
                viewer.pan = Vec2::ZERO;
                ui.close();
            }
        }
        if resize && !viewer.slideshow_mode {
            let index = viewer.sequence[viewer.position];
            let texture = self
                .original_pixels
                .get(&index)
                .and_then(Option::as_ref)
                .or_else(|| self.full.get(&index).and_then(Option::as_ref));
            #[cfg(windows)]
            let texture = if let Some(page) = &page {
                page.native.as_ref().or(page.full.as_ref())
            } else {
                texture
            };
            if let Some(texture) = texture
                && ui.button("ウィンドウを合わせる").clicked()
            {
                let mut size = texture.size_vec2() / ui.ctx().pixels_per_point();
                if viewer.quarter_turns % 2 != 0 {
                    size = vec2(size.y, size.x);
                }
                let controls = if self.minimal_viewer {
                    Vec2::ZERO
                } else {
                    vec2(30.0, 106.0)
                };
                let limit = ui
                    .input(|input| input.viewport().monitor_size)
                    .unwrap_or(vec2(1600.0, 950.0))
                    - vec2(48.0, 90.0);
                let spare = (limit - controls).max(vec2(500.0, 380.0));
                let scale = (spare.x / size.x).min(spare.y / size.y).min(1.0);
                ui.ctx().send_viewport_cmd(ViewportCommand::InnerSize(
                    (size * scale + controls).max(vec2(500.0, 380.0)),
                ));
                ui.close();
            }
        }
    }

    pub(super) fn update_original_pixels(&mut self, ctx: &Context) {
        let current = self
            .viewer
            .as_ref()
            .filter(|viewer| viewer.fit.needs_original())
            .map(|viewer| viewer.sequence[viewer.position])
            .filter(|&index| self.photos[index].is_still() && !self.photos[index].pdf);
        #[cfg(windows)]
        let current = current.filter(|&index| self.document_page(index).is_none());
        let targets = if let Some(comparison) = self.comparison.as_ref().filter(|comparison| {
            comparison.original
                && self.enabled(Feature::ComparisonOriginalPixels)
                && comparison.ids.iter().all(|&index| !self.photos[index].pdf)
        }) {
            comparison.ids.map(Some)
        } else {
            [current, None]
        };
        if self.originals_decode.is_none() && targets.iter().any(Option::is_some) {
            let edge = ctx.input(|input| input.max_texture_side.min(32768)) as u32;
            self.originals_decode = Some(Pool::new(1, PoolKind::OriginalPixels(edge), None, ctx));
        }
        let Some(pool) = &self.originals_decode else {
            return;
        };
        self.original_pixels
            .retain(|index, _| targets.contains(&Some(*index)));
        while let Some(result) = pool.next() {
            if result.key.folder == self.folder_ticket && targets.contains(&Some(result.key.index))
            {
                load_texture(ctx, &mut self.original_pixels, "original-pixels", result);
                ctx.request_repaint();
            }
        }
        let request = targets
            .into_iter()
            .flatten()
            .filter(|index| !self.original_pixels.contains_key(index))
            .map(|index| self.job(index));
        pool.prioritize(request);
    }

    pub(super) fn zoom_step(&self) -> ZoomStep {
        if self.enabled(Feature::ZoomStep) {
            self.settings.zoom_step
        } else {
            ZoomStep::Proportional
        }
    }

    pub(super) fn viewer_backdrop(&mut self, ctx: &Context) -> studio::ViewerBackdrop {
        if !self.enabled(Feature::ViewerBackground) {
            return studio::ViewerBackdrop::Canvas;
        }
        match self.settings.viewer_background {
            ViewerBackground::Canvas => studio::ViewerBackdrop::Canvas,
            ViewerBackground::Color => {
                let [red, green, blue] = self.settings.viewer_background_color;
                studio::ViewerBackdrop::Color(Color32::from_rgb(red, green, blue))
            }
            ViewerBackground::Checkerboard => {
                studio::ViewerBackdrop::Checkerboard(self.transparency_texture(ctx).clone())
            }
        }
    }

    pub(super) fn transparency_texture(&mut self, ctx: &Context) -> &TextureHandle {
        self.checkerboard.get_or_insert_with(|| {
            let light = Color32::from_gray(196);
            let dark = Color32::from_gray(140);
            ctx.load_texture(
                "transparent-image-background",
                egui::ColorImage::new([2, 2], vec![light, dark, dark, light]),
                egui::TextureOptions::NEAREST_REPEAT,
            )
        })
    }

    pub(super) fn sort_open_viewer(&mut self) {
        if self.changes.is_some() || self.extension_order_pending() {
            return;
        }
        let raw = self.enabled(Feature::RawDisplay);
        let video_playback = self.enabled(Feature::VideoPlayback);
        let video_slides = self.slides_include_video();
        let order_pending = self.viewer.as_ref().is_some_and(|viewer| {
            viewer.follows_scan
                && viewer.slideshow_mode
                && matches!(
                    viewer.slideshow_order,
                    SlideshowOrder::Listed | SlideshowOrder::Reverse
                )
                && self.background_order_pending()
        });
        if order_pending {
            return;
        }
        let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.follows_scan) else {
            return;
        };
        viewer.follows_scan = false;
        if viewer.slideshow_mode
            && !matches!(
                viewer.slideshow_order,
                SlideshowOrder::Listed | SlideshowOrder::Reverse
            )
        {
            return;
        }
        let videos = if viewer.slideshow_mode {
            video_slides
        } else {
            video_playback
        };
        let mut sequence: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|&index| {
                let photo = &self.photos[index];
                photo.is_visual() && (raw || !photo.raw) && (videos || !photo.video)
            })
            .collect();
        if viewer.slideshow_mode {
            // Keep the photos already shown and use the finalized list for the remaining slides.
            let mut played = vec![false; self.photos.len()];
            viewer.sequence.truncate(viewer.position + 1);
            for &index in &viewer.sequence {
                played[index] = true;
            }
            sequence.retain(|&index| !played[index]);
            if viewer.slideshow_order == SlideshowOrder::Reverse {
                sequence.reverse();
            }
            viewer.sequence.extend(sequence);
        } else if let Some(position) = sequence
            .iter()
            .position(|&index| index == viewer.sequence[viewer.position])
        {
            viewer.sequence = sequence;
            viewer.position = position;
        }
        self.prioritize_view();
    }

    pub(super) fn viewer_wheel(&mut self, ui: &Ui, area: Rect, still: bool) {
        #[cfg(windows)]
        if self.viewer_delete_pending() {
            return;
        }
        let bindings = self.viewer_mouse_bindings();
        let (steps, zoom, pointer) = ui.input(|input| {
            let mut steps = 0.0;
            let mut zoom = 0.0;
            for event in &input.raw.events {
                let egui::Event::MouseWheel {
                    delta,
                    unit,
                    modifiers,
                    source,
                    ..
                } = event
                else {
                    continue;
                };
                if delta.y == 0.0 || matches!(source, egui::MouseWheelSource::Momentum) {
                    continue;
                }
                let units = match unit {
                    egui::MouseWheelUnit::Point => delta.y / 48.0,
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y.signum(),
                };
                match bindings.wheel(*modifiers) {
                    WheelAction::Zoom => zoom += units,
                    WheelAction::Browse => steps -= units,
                    WheelAction::BrowseReversed => steps += units,
                    WheelAction::None => {}
                }
            }
            (steps, zoom, input.pointer.hover_pos())
        });
        let zoom_enabled = self.enabled(Feature::Zoom) && self.enabled(Feature::WheelZoom);
        let browse_enabled = self.enabled(Feature::WheelBrowse);
        let zoom_step = self.zoom_step();
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if still && zoom_enabled && zoom != 0.0 {
            let next = zoom_step.apply(viewer.zoom, zoom, 1.2);
            let from_center = pointer.unwrap_or(area.center()) - area.center();
            viewer.pan = from_center + (viewer.pan - from_center) * (next / viewer.zoom);
            viewer.zoom = next;
        }
        if browse_enabled && steps != 0.0 {
            if viewer.wheel_remainder.signum() != steps.signum() {
                viewer.wheel_remainder = 0.0;
            }
            viewer.wheel_remainder += steps;
            let count = viewer.wheel_remainder.trunc();
            viewer.wheel_remainder -= count;
            let target = viewer
                .position
                .saturating_add_signed(count as isize)
                .min(viewer.sequence.len() - 1);
            let offset = target as isize - viewer.position as isize;
            if offset != 0 {
                self.step(offset, false);
                ui.ctx().request_repaint();
            }
        }
    }

    fn viewer_mouse_bindings(&self) -> Bindings {
        if self.enabled(Feature::ViewerMouseBindings) {
            self.settings.viewer_mouse
        } else {
            Bindings::default()
        }
    }

    pub(super) fn viewer_click_actions(&self, slideshow: bool) -> [ClickAction; 4] {
        let Bindings {
            mut double_click,
            middle,
            back_button,
            forward_button,
            ..
        } = self.viewer_mouse_bindings();
        if !self.enabled(Feature::ViewerDoubleClick)
            || double_click == ClickAction::Close && self.minimal_viewer && !slideshow
        {
            double_click = ClickAction::None;
        }
        [double_click, middle, back_button, forward_button]
    }

    pub(super) fn handle_viewer_click(
        &mut self,
        response: &egui::Response,
        actions: [ClickAction; 4],
        index: usize,
    ) -> bool {
        #[cfg(windows)]
        if self.viewer_delete_pending() {
            return false;
        }
        use ClickAction::*;
        let action = VIEWER_BUTTONS
            .into_iter()
            .zip(actions)
            .find_map(|(button, action)| {
                let clicked = if button == egui::PointerButton::Primary {
                    response.double_clicked()
                } else {
                    response.clicked_by(button)
                };
                (clicked && action != None).then_some(action)
            });
        match action {
            Some(Close) => {
                self.preview = Some(index);
                self.close_viewer(&response.ctx);
                self.prioritize_view();
                true
            }
            Some(Previous | Next) => {
                self.step(if action == Some(Previous) { -1 } else { 1 }, false);
                response.ctx.request_repaint();
                false
            }
            Some(Play) => {
                self.run_shortcut(Action::Play, &response.ctx);
                false
            }
            Some(ToggleFit) => {
                let pixels = self
                    .viewer
                    .as_ref()
                    .is_some_and(|viewer| viewer.fit == FitMode::Pixels);
                self.run_shortcut(
                    if pixels {
                        Action::Fit
                    } else {
                        Action::ActualPixels
                    },
                    &response.ctx,
                );
                self.prioritize_view();
                false
            }
            _ => false,
        }
    }

    pub(super) fn minimal_controls(&mut self, ctx: &Context) {
        egui::Area::new(egui::Id::unique("file-viewer-controls"))
            .anchor(Align2::RIGHT_TOP, vec2(-14.0, 14.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    self.animation_controls(ui);
                    self.viewer_help_button(ui);
                    if ui.button("ブラウザー").clicked() {
                        self.preview = self
                            .viewer
                            .as_ref()
                            .map(|viewer| viewer.sequence[viewer.position]);
                        self.close_viewer(ctx);
                        if self.enabled(Feature::Recursive) && self.settings.recursive {
                            self.refresh(ctx);
                        } else {
                            self.prioritize_view();
                        }
                    }
                });
            });
        if self.current_video_index().is_some()
            && ctx.input(|input| input.pointer.hover_pos().is_some())
        {
            egui::Area::new(egui::Id::unique("file-viewer-video"))
                .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -14.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(tile_fill())
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| self.video_controls(ui));
                });
        }
    }

    pub(super) fn animation_for(&self, index: usize) -> Option<&animation::Playback> {
        let key = photos::Key {
            folder: self.folder_ticket,
            index,
        };
        self.animation_player
            .as_ref()
            .filter(|(current, _)| *current == key)
            .map(|(_, player)| player)
    }

    pub(super) fn sync_animation(&mut self, ctx: &Context) {
        let Some(viewer) = self
            .viewer
            .as_ref()
            .filter(|_| self.enabled(Feature::AnimatedImages))
        else {
            self.animation_player = None;
            return;
        };
        let index = viewer.sequence[viewer.position];
        let path = &self.photos[index].path;
        if !animation::is_candidate(path) || self.comparison.is_some() {
            self.animation_player = None;
            return;
        }
        let suspended = viewer.slideshow_mode && !viewer.playing;
        #[cfg(windows)]
        let suspended = suspended || self.viewer_delete_pending();
        let key = photos::Key {
            folder: self.folder_ticket,
            index,
        };
        if self.animation_for(index).is_none() {
            let worker = self
                .animation_worker
                .get_or_insert_with(|| animation::Worker::new(ctx));
            self.animation_player = Some((key, worker.start(path.clone(), ctx)));
        }
        if let Some((_, player)) = &mut self.animation_player {
            #[cfg(feature = "qa")]
            let suspended = suspended
                || self
                    .probe
                    .as_ref()
                    .is_some_and(|probe| probe.hold_animation_frame(player.presented));
            player.update(ctx, suspended);
        }
    }

    pub(super) fn animation_controls(&mut self, ui: &mut Ui) {
        let Some(viewer) = &self.viewer else { return };
        if viewer.slideshow_mode && !viewer.playing {
            return;
        }
        let index = viewer.sequence[viewer.position];
        let key = photos::Key {
            folder: self.folder_ticket,
            index,
        };
        let Some((_, player)) = self
            .animation_player
            .as_mut()
            .filter(|(current, player)| *current == key && player.texture.is_some())
        else {
            return;
        };
        let label = if player.finished {
            "アニメを最初から再生"
        } else if player.paused {
            "アニメを再開"
        } else {
            "アニメを一時停止"
        };
        if ui.small_button(label).clicked() {
            if player.finished {
                self.animation_player = None;
                self.sync_animation(ui.ctx());
            } else {
                player.paused = !player.paused;
            }
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn zoom_carry_picker(&mut self, ui: &mut Ui) -> bool {
        if !self.enabled(Feature::ZoomCarry) {
            return false;
        }
        let initial = self.settings.zoom_carry;
        egui::ComboBox::from_label("前後移動時の倍率")
            .selected_text(initial.label())
            .show_ui(ui, |ui| {
                for mode in ZoomCarry::CHOICES {
                    ui.selectable_value(&mut self.settings.zoom_carry, mode, mode.label());
                }
            });
        initial != self.settings.zoom_carry
    }

    pub(super) fn extra_viewer_preferences(&mut self, ui: &mut Ui) -> bool {
        let mut changed = self.mouse_preferences(ui);
        if self.enabled(Feature::ViewerInformationOverlay) {
            ui.label("画像や動画に重ねる情報");
            let info = &mut self.settings.viewer_information;
            ui.horizontal_wrapped(|ui| {
                changed |= ui.checkbox(&mut info.filename, "ファイル名").changed();
                changed |= ui.checkbox(&mut info.capture, "撮影情報").changed();
                changed |= ui.checkbox(&mut info.rating, "星の評価").changed();
            });
        }
        if self.enabled(Feature::ZoomStep) {
            ui.label("拡大・縮小の刻み");
            ui.horizontal_wrapped(|ui| {
                changed |= ui
                    .selectable_value(
                        &mut self.settings.zoom_step,
                        ZoomStep::Proportional,
                        "倍率に比例",
                    )
                    .changed();
                changed |= ui
                    .selectable_value(&mut self.settings.zoom_step, ZoomStep::Fixed, "一定幅")
                    .changed();
            });
        }
        changed | self.viewer_background_preferences(ui)
    }

    pub(super) fn viewer_background_preferences(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        if self.enabled(Feature::ViewerBackground) {
            let initial = self.settings.viewer_background;
            egui::ComboBox::from_label("透明部分の背景")
                .selected_text(initial.label())
                .show_ui(ui, |ui| {
                    for style in [
                        ViewerBackground::Canvas,
                        ViewerBackground::Checkerboard,
                        ViewerBackground::Color,
                    ] {
                        ui.selectable_value(
                            &mut self.settings.viewer_background,
                            style,
                            style.label(),
                        );
                    }
                });
            changed |= initial != self.settings.viewer_background;
            if self.settings.viewer_background == ViewerBackground::Color {
                changed |= ui
                    .color_edit_button_srgb(&mut self.settings.viewer_background_color)
                    .changed();
            }
        }
        changed
    }

    fn mouse_preferences(&mut self, ui: &mut Ui) -> bool {
        if !self.enabled(Feature::ViewerMouseBindings) {
            return false;
        }
        let bindings = &mut self.settings.viewer_mouse;
        let initial = *bindings;
        egui::CollapsingHeader::new("マウス操作の割り当て").show(ui, |ui| {
            egui::Grid::new("viewer-mouse-settings")
                .spacing(vec2(12.0, 6.0))
                .show(ui, |ui| {
                    for (label, action) in [
                        ("ホイール", &mut bindings.wheel),
                        ("Ctrl＋ホイール", &mut bindings.ctrl_wheel),
                        ("Shift＋ホイール", &mut bindings.shift_wheel),
                        ("Alt＋ホイール", &mut bindings.alt_wheel),
                    ] {
                        ui.label(label);
                        egui::ComboBox::from_id_salt(label)
                            .selected_text(action.label())
                            .show_ui(ui, |ui| {
                                for choice in WheelAction::CHOICES {
                                    ui.selectable_value(action, choice, choice.label());
                                }
                            });
                        ui.end_row();
                    }
                    for (label, action) in [
                        ("左ダブルクリック", &mut bindings.double_click),
                        ("中ボタン", &mut bindings.middle),
                        ("側面ボタン（戻る）", &mut bindings.back_button),
                        ("側面ボタン（進む）", &mut bindings.forward_button),
                    ] {
                        ui.label(label);
                        egui::ComboBox::from_id_salt(label)
                            .selected_text(action.label())
                            .show_ui(ui, |ui| {
                                for choice in ClickAction::CHOICES {
                                    ui.selectable_value(action, choice, choice.label());
                                }
                            });
                        ui.end_row();
                    }
                });
            if ui.button("マウス操作を標準に戻す").clicked() {
                *bindings = Bindings::default();
            }
        });
        initial != *bindings
    }

    pub(super) fn viewer_information_overlay(&mut self, ui: &Ui, area: Rect, index: usize) {
        let info = &self.settings.viewer_information;
        if !(info.filename || info.capture || info.rating)
            || !self.enabled(Feature::ViewerInformationOverlay)
        {
            return;
        }
        let photo = &self.photos[index];
        let mut lines = Vec::with_capacity(5);
        if info.filename {
            lines.push(photo.name.clone());
        }
        if info.rating && self.enabled(Feature::Rating) {
            let stars = self
                .library
                .marks(&photo.path)
                .map_or(0, |marks| marks.stars);
            lines.push(if stars == 0 {
                "未評価".to_owned()
            } else {
                format!("星の評価 {stars} / 5")
            });
        }
        let capture = info.capture && self.enabled(Feature::ExifInfo) && !photo.video && !photo.pdf;
        if capture {
            lines.extend(
                self.viewer_capture_information(ui.ctx(), index)
                    .map(|value| value.chars().take(120).collect::<String>()),
            );
        }
        if lines.is_empty() {
            return;
        }
        #[cfg(feature = "qa")]
        if crate::qa::viewer_information()
            && lines.iter().any(|line| line == "ILCE-7M3")
            && lines.iter().any(|line| line == "星の評価 3 / 5")
            && lines.iter().any(|line| line == &self.photos[index].name)
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ui.ctx(), "viewer-information.png");
        }
        let painter = ui.painter().with_clip_rect(area);
        let galley = painter.layout(
            lines.join("\n"),
            FontId::proportional(14.0),
            Color32::WHITE,
            (area.width() * 0.45).max(40.0),
        );
        let origin = area.left_top() + vec2(16.0, 16.0);
        let background = Rect::from_min_size(origin, galley.size()).expand(7.0);
        painter.rect_filled(background, 5.0, Color32::from_black_alpha(175));
        painter.galley(origin, galley, Color32::WHITE);
    }
}
