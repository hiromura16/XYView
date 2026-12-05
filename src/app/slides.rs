use super::*;

const CONTROLS_IDLE: Duration = Duration::from_secs(2);

pub(super) fn sort_by_name(photos: &[Photo], sequence: &mut [usize], order: SlideshowOrder) {
    sequence.sort_by(|&a, &b| {
        let names = sorting::natural_order(
            photos[a].search_name.as_bytes(),
            photos[b].search_name.as_bytes(),
        );
        let by_name = names.then_with(|| photos[a].path.cmp(&photos[b].path));
        if order == SlideshowOrder::NameDescending {
            by_name.reverse()
        } else {
            by_name
        }
    });
}

#[derive(Clone, Copy)]
pub(super) enum StartMode {
    Current,
    Windowed,
    Fullscreen,
}

#[derive(Clone, Copy)]
pub(super) struct StartRequest {
    pub mode: StartMode,
    pub all: bool,
}

#[derive(Default)]
pub(super) struct SlideshowWindow {
    #[cfg(windows)]
    hwnd: Option<windows::Win32::Foundation::HWND>,
    placement: Option<Placement>,
    restoring: bool,
    initial_fullscreen: Option<bool>,
    requested_fullscreen: Option<bool>,
    pointer: Option<egui::Pos2>,
    controls_until: Option<Instant>,
}

struct Placement {
    position: Option<egui::Pos2>,
    size: Option<Vec2>,
    maximized: bool,
    #[cfg(windows)]
    native: Option<windows::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT>,
}

impl SlideshowWindow {
    #[cfg(windows)]
    pub fn hwnd(&self) -> Option<windows::Win32::Foundation::HWND> {
        self.hwnd
    }

    pub fn update(&mut self, ctx: &Context, frame: &eframe::Frame) {
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            use windows::Win32::Foundation::HWND;
            self.hwnd = frame.window_handle().ok().and_then(|handle| {
                let RawWindowHandle::Win32(handle) = handle.as_raw() else {
                    return None;
                };
                Some(HWND(handle.hwnd.get() as *mut _))
            });
        }
        #[cfg(not(windows))]
        let _ = frame;

        let actual = ctx.input(|input| input.viewport().fullscreen);
        if self.requested_fullscreen == actual {
            self.requested_fullscreen = None;
        }
        if !self.restoring {
            return;
        }
        if actual == Some(true) {
            ctx.request_repaint_after(Duration::from_millis(25));
            return;
        }
        self.restoring = false;
        let Some(placement) = self.placement.take() else {
            return;
        };
        #[cfg(windows)]
        if let (Some(hwnd), Some(native)) = (self.hwnd, placement.native) {
            use windows::Win32::UI::WindowsAndMessaging::SetWindowPlacement;
            // Restore the native placement after winit exits fullscreen, in the original DPI and monitor space.
            if unsafe { SetWindowPlacement(hwnd, &native) }.is_ok() {
                return;
            }
        }
        if let Some(position) = placement.position {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(position));
        }
        if placement.maximized {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        } else if let Some(size) = placement.size {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        }
    }

    fn fullscreen(&self, ctx: &Context) -> bool {
        self.requested_fullscreen
            .or_else(|| ctx.input(|input| input.viewport().fullscreen))
            .unwrap_or(false)
    }

    fn enter(&mut self, ctx: &Context, mode: StartMode) {
        self.pointer = ctx.input(|input| input.pointer.hover_pos());
        self.controls_until = None;
        self.initial_fullscreen = Some(self.fullscreen(ctx));
        match mode {
            StartMode::Current => {}
            StartMode::Windowed => self.set_fullscreen(ctx, false),
            StartMode::Fullscreen => self.set_fullscreen(ctx, true),
        }
    }

    fn set_fullscreen(&mut self, ctx: &Context, fullscreen: bool) {
        if self.fullscreen(ctx) == fullscreen {
            return;
        }
        self.requested_fullscreen = Some(fullscreen);
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(fullscreen));
        if !fullscreen {
            self.restoring = self.placement.is_some();
            ctx.request_repaint();
            return;
        }
        if self.restoring {
            self.restoring = false;
        } else if self.initial_fullscreen == Some(false) {
            let viewport = ctx.input(|input| input.viewport().clone());
            self.placement = Some(Placement {
                position: viewport.outer_rect.map(|rect| rect.min),
                size: viewport.inner_rect.map(|rect| rect.size()),
                maximized: viewport.maximized == Some(true),
                #[cfg(windows)]
                native: self.hwnd.and_then(|hwnd| {
                    use windows::Win32::UI::WindowsAndMessaging::{
                        GetWindowPlacement, WINDOWPLACEMENT,
                    };
                    let mut placement = WINDOWPLACEMENT {
                        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                        ..Default::default()
                    };
                    unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
                    Some(placement)
                }),
            });
        }
    }

    pub fn leave(&mut self, ctx: &Context) {
        if let Some(fullscreen) = self.initial_fullscreen {
            self.set_fullscreen(ctx, fullscreen);
            self.initial_fullscreen = None;
        }
    }

    fn controls_visible(&mut self, ctx: &Context, auto_hide: bool) -> bool {
        if !auto_hide {
            return true;
        }
        let now = Instant::now();
        let (pointer, interacting) =
            ctx.input(|input| (input.pointer.hover_pos(), input.pointer.any_down()));
        if egui::Popup::is_any_open(ctx)
            || pointer.is_some() && (pointer != self.pointer || interacting)
        {
            self.controls_until = Some(now + CONTROLS_IDLE);
        }
        self.pointer = pointer;
        if let Some(remaining) = self
            .controls_until
            .and_then(|until| until.checked_duration_since(now))
        {
            ctx.request_repaint_after(remaining);
            true
        } else {
            false
        }
    }
}

impl Browser {
    pub(super) fn configured_slideshow_order(&self) -> SlideshowOrder {
        if self.enabled(Feature::SlideshowOrder) {
            self.settings.slideshow_order
        } else {
            SlideshowOrder::Listed
        }
    }

    pub(super) fn apply_slideshow_order(&mut self, order: SlideshowOrder) {
        let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.slideshow_mode) else {
            return;
        };
        let current = viewer.sequence[viewer.position];
        match order {
            SlideshowOrder::Listed | SlideshowOrder::Reverse => {
                let mut ranks = vec![usize::MAX; self.photos.len()];
                for (rank, &index) in self.order.iter().enumerate() {
                    ranks[index] = rank;
                }
                viewer.sequence.sort_by_key(|&index| {
                    let rank = ranks[index];
                    (
                        rank == usize::MAX,
                        if order == SlideshowOrder::Reverse {
                            usize::MAX - rank
                        } else {
                            rank
                        },
                    )
                });
            }
            SlideshowOrder::NameAscending | SlideshowOrder::NameDescending => {
                sort_by_name(&self.photos, &mut viewer.sequence, order);
            }
            SlideshowOrder::Random => fastrand::shuffle(&mut viewer.sequence),
        }
        let at = viewer
            .sequence
            .iter()
            .position(|&index| index == current)
            .expect("current item remains");
        viewer.sequence.rotate_left(at);
        viewer.position = 0;
        viewer.slideshow_order = order;
        viewer.finished = false;
        self.prioritize_view();
    }

    fn slideshow_order_picker(&mut self, ui: &mut Ui) -> bool {
        if !self.enabled(Feature::SlideshowOrder) {
            return false;
        }
        let previous = self.settings.slideshow_order;
        egui::ComboBox::from_id_salt("slideshow-order")
            .selected_text(previous.label())
            .show_ui(ui, |ui| {
                for order in SlideshowOrder::ALL {
                    ui.selectable_value(&mut self.settings.slideshow_order, order, order.label());
                }
            });
        if previous == self.settings.slideshow_order {
            return false;
        }
        self.apply_slideshow_order(self.settings.slideshow_order);
        true
    }

    pub(super) fn slideshow_interval_slider(&mut self, ui: &mut Ui) -> bool {
        if !self.enabled(Feature::SlideshowInterval) {
            return false;
        }
        let response = ui
            .add(
                egui::Slider::new(&mut self.settings.interval, 1..=30)
                    .suffix(" 秒")
                    .text("切り替え時間"),
            )
            .on_hover_text("写真の切り替え時間");
        self.keyboard_editing |= response.has_focus() && ui.ctx().egui_wants_keyboard_input();
        if response.changed() {
            self.restart_slide_timer();
            ui.ctx().request_repaint();
        }
        response.drag_stopped() || response.changed() && !response.dragged()
    }

    pub(super) fn restart_slide_timer(&mut self) {
        if let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.slideshow_mode) {
            viewer.deadline = None;
        }
    }

    pub(super) fn slideshow_canvas(&self, slideshow: bool) -> Color32 {
        if slideshow && self.enabled(Feature::SlideshowBackground) {
            let [red, green, blue] = self.settings.slideshow_background;
            Color32::from_rgb(red, green, blue)
        } else {
            Color32::from_rgb(12, 13, 15)
        }
    }

    pub(super) fn slideshow_caption(&self, ui: &Ui, index: usize, area: Rect) {
        if !self.enabled(Feature::SlideshowCaption) || !self.settings.slideshow_caption {
            return;
        }
        let photo = &self.photos[index];
        let mut text = photo.name.clone();
        if let Some(note) = self
            .library
            .marks(&photo.path)
            .map(|marks| marks.note.trim())
            .filter(|note| !note.is_empty())
        {
            text.push('\n');
            text.extend(note.chars().take(180));
        }
        let painter = ui.painter().with_clip_rect(area);
        let galley = painter.layout(
            text,
            FontId::proportional(14.0),
            Color32::WHITE,
            (area.width() * 0.43).max(40.0),
        );
        let anchor = area.left_bottom() + vec2(16.0, -16.0);
        let box_rect =
            Rect::from_min_size(anchor - vec2(0.0, galley.size().y), galley.size()).expand(7.0);
        painter.rect_filled(box_rect, 5.0, Color32::from_black_alpha(175));
        painter.galley(box_rect.min + vec2(7.0, 7.0), galley, Color32::WHITE);
    }

    pub(super) fn slideshow_preferences(&mut self, ui: &mut Ui) -> bool {
        let mut changed = self.slideshow_order_picker(ui);
        if self.enabled(Feature::SlideshowTransition) {
            changed |= ui
                .checkbox(&mut self.settings.slideshow_fade, "フェードイン")
                .changed();
        }
        if self.enabled(Feature::SlideshowCaption) {
            changed |= ui
                .checkbox(
                    &mut self.settings.slideshow_caption,
                    "ファイル名とメモを表示",
                )
                .changed();
        }
        if self.enabled(Feature::SlideshowBackground) {
            changed |= ui
                .horizontal(|ui| {
                    ui.label("背景色");
                    ui.color_edit_button_srgb(&mut self.settings.slideshow_background)
                        .changed()
                })
                .inner;
        }
        if self.enabled(Feature::SlideshowMusic) {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("BGMを選ぶ…").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title("スライドショーのBGMを選ぶ")
                        .add_filter("音声", &["wav", "mp3", "m4a", "flac", "ogg", "opus", "aac"])
                        .pick_file()
                {
                    self.settings.slideshow_music = Some(path);
                    changed = true;
                }
                if let Some(path) = &self.settings.slideshow_music {
                    ui.add(
                        egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy())
                            .truncate(),
                    )
                    .on_hover_text(path.display().to_string());
                    if ui.small_button("BGMを外す").clicked() {
                        self.settings.slideshow_music = None;
                        changed = true;
                    }
                }
            });
            if self.settings.slideshow_music.is_some() {
                changed |= ui
                    .add(
                        egui::Slider::new(&mut self.settings.slideshow_volume, 0..=100)
                            .text("BGM音量"),
                    )
                    .changed();
            }
        }
        #[cfg(windows)]
        if self.enabled(Feature::SlideshowWatch) {
            changed |= ui
                .checkbox(&mut self.settings.slideshow_watch, "追加された写真も再生")
                .changed();
        }
        changed
    }

    pub(super) fn enter_slideshow(&mut self, ctx: &Context, mode: StartMode) {
        let mode = if self.enabled(Feature::Fullscreen) {
            mode
        } else {
            StartMode::Current
        };
        self.slideshow_window.enter(ctx, mode);
        #[cfg(windows)]
        self.start_live_slides(ctx);
        if self.enabled(Feature::SlideshowMusic)
            && let Some(path) = self.settings.slideshow_music.clone()
        {
            self.soundtrack = Some(video::Soundtrack::open(
                path,
                self.settings.slideshow_volume,
                ctx,
            ));
        }
    }

    pub(super) fn slideshow_options(&mut self, ui: &mut Ui) {
        let changed = self.slideshow_order_picker(ui) | self.slideshow_interval_slider(ui);
        if changed {
            self.persist();
        }
        if self.enabled(Feature::SlideshowOrder) || self.enabled(Feature::SlideshowInterval) {
            ui.separator();
        }
        if !self.selected.is_empty() && self.enabled(Feature::SlideshowScope) {
            ui.label(RichText::new("再生範囲").color(muted_text()));
            let previous = self.settings.slideshow_scope;
            for scope in [SlideshowScope::Selected, SlideshowScope::All] {
                let label = if scope == SlideshowScope::Selected {
                    format!("{}（{} 件）", scope.label(), self.selected.len())
                } else {
                    scope.label().to_owned()
                };
                ui.selectable_value(&mut self.settings.slideshow_scope, scope, label);
            }
            if self.settings.slideshow_scope != previous {
                self.persist();
            }
            if self.enabled(Feature::Fullscreen) {
                ui.separator();
            }
        }
        if self.enabled(Feature::Fullscreen) {
            ui.label(RichText::new("今回の表示方法").color(muted_text()));
            for (mode, label) in [
                (StartMode::Windowed, "ウィンドウで再生"),
                (StartMode::Fullscreen, "全画面で再生"),
            ] {
                if ui
                    .add_enabled(
                        !self.order.is_empty() || self.changes.is_some(),
                        egui::Button::new(label),
                    )
                    .clicked()
                {
                    self.start_slideshow_in(ui.ctx(), mode);
                    ui.close();
                }
            }
        }
    }

    pub(super) fn sync_soundtrack(&mut self) {
        if self.soundtrack.is_none() {
            return;
        }
        let playing = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.slideshow_mode && viewer.playing)
            && !(self.current_video_index().is_some() && self.enabled(Feature::VideoAudio));
        if let Some(soundtrack) = &mut self.soundtrack {
            soundtrack.set_playing(playing);
        }
        #[cfg(feature = "qa")]
        if crate::qa::soundtrack()
            && let Some(soundtrack) = &self.soundtrack
            && let Some(probe) = &mut self.probe
        {
            probe.soundtrack_position(soundtrack.position());
        }
    }

    pub(super) fn slideshow_overlay(&mut self, ctx: &Context) {
        if self.help_open {
            return;
        }
        let auto_hide = self.enabled(Feature::SlideshowOverlay);
        if !self.slideshow_window.controls_visible(ctx, auto_hide) {
            if ctx.input(|input| input.pointer.hover_pos().is_some()) {
                ctx.set_cursor_icon(egui::CursorIcon::None);
            }
            return;
        }
        egui::Area::new(egui::Id::unique("slideshow-controls"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -18.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let width = (ctx.content_rect().width() - 32.0).clamp(240.0, 680.0);
                let fill = if ui.visuals().dark_mode {
                    Color32::from_black_alpha(224)
                } else {
                    ui.visuals().window_fill.gamma_multiply(0.96)
                };
                egui::Frame::new()
                    .fill(fill)
                    .stroke(Stroke::new(1.0, panel_border()))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        self.viewer_controls(ui);
                        let changed = ui
                            .horizontal_wrapped(|ui| {
                                self.slideshow_order_picker(ui) | self.slideshow_interval_slider(ui)
                            })
                            .inner;
                        if changed {
                            self.persist();
                        }
                        if self.enabled(Feature::Fullscreen) {
                            let full = self.slideshow_window.fullscreen(ctx);
                            if ui
                                .small_button(if full {
                                    "ウィンドウに戻す"
                                } else {
                                    "全画面にする"
                                })
                                .clicked()
                            {
                                self.slideshow_window.set_fullscreen(ctx, !full);
                            }
                        }
                        if self.current_video_index().is_some() {
                            self.video_controls(ui);
                        }
                        if let Some(error) =
                            self.soundtrack.as_ref().and_then(video::Soundtrack::error)
                        {
                            ui.label(RichText::new(error).color(accent_color()));
                        }
                        #[cfg(windows)]
                        if let Some(error) = &self.live_error {
                            ui.label(RichText::new(error).color(accent_color()));
                        }
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_order_and_interval_during_playback_keeps_current_and_selected_scope() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut app = Browser::with_state(&ctx, None, None);
        assert_eq!(app.configured_slideshow_order(), SlideshowOrder::Random);
        for name in ["10.jpg", "2.jpg", "1.jpg", "other.jpg"] {
            app.photos.push(Photo {
                name: name.to_owned(),
                search_name: name.to_owned(),
                path: Arc::from(Path::new(name)),
                video: false,
                raw: false,
                pdf: false,
                hdr: None,
                extra: None,
            });
        }
        app.order = vec![0, 1, 2, 3];
        app.selected.extend([0, 1, 2]);
        app.settings.slideshow_order = SlideshowOrder::Listed;
        app.start_slideshow(&ctx);
        app.step(1, false);
        let viewer = app.viewer.as_mut().unwrap();
        viewer.deadline = Some(Instant::now() + Duration::from_secs(1));
        app.apply_slideshow_order(SlideshowOrder::NameAscending);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.sequence, [1, 0, 2]);
        assert_eq!(viewer.position, 0);
        assert!(viewer.playing && viewer.deadline.is_some());
        app.apply_slideshow_order(SlideshowOrder::Reverse);
        assert_eq!(app.viewer.as_ref().unwrap().sequence, [1, 0, 2]);
        app.apply_slideshow_order(SlideshowOrder::NameDescending);
        assert_eq!(app.viewer.as_ref().unwrap().sequence, [1, 2, 0]);
        app.settings.set(Feature::SlideshowOverlay, false);
        let frame = |app: &mut Browser, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1100.0, 780.0))),
                    ..Default::default()
                },
                |ui| app.slideshow_overlay(ui.ctx()),
            )
        };
        use egui::accesskit::{Action, ActionData, ActionRequest, Role, TreeId};
        frame(&mut app, vec![]);
        let overlay = frame(&mut app, vec![])
            .platform_output
            .accesskit_update
            .unwrap();
        let target_node = overlay
            .nodes
            .iter()
            .find_map(|(id, node)| (node.role() == Role::Slider).then_some(*id))
            .expect("interval slider in running slideshow");
        frame(
            &mut app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::SetValue,
                target_tree: TreeId::ROOT,
                target_node,
                data: Some(ActionData::NumericValue(15.0)),
            })],
        );
        assert_eq!(app.settings.interval, 15);
        assert!(app.viewer.as_ref().unwrap().deadline.is_none());
        app.thumbs.insert(
            1,
            Some(ctx.load_texture(
                "ready slide",
                egui::ColorImage::filled([8, 8], text_ink()),
                egui::TextureOptions::LINEAR,
            )),
        );
        let now = Instant::now();
        app.slideshow_clock(&ctx);
        assert!(app.viewer.as_ref().unwrap().deadline.unwrap() >= now + Duration::from_secs(15));
        app.apply_slideshow_order(SlideshowOrder::Random);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.sequence[viewer.position], 1);
        assert_eq!(
            viewer.sequence.iter().copied().collect::<BTreeSet<_>>(),
            BTreeSet::from([0, 1, 2])
        );
    }

    fn input(fullscreen: bool, maximized: bool) -> egui::RawInput {
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.fullscreen = Some(fullscreen);
        viewport.maximized = Some(maximized);
        input
    }

    #[test]
    fn normal_slideshow_start_and_exit_do_not_change_any_window_state() {
        for (fullscreen, maximized) in [(false, false), (false, true), (true, false)] {
            let ctx = Context::default();
            let mut window = SlideshowWindow::default();
            let frame = ctx.run_ui(input(fullscreen, maximized), |ui| {
                window.enter(ui.ctx(), StartMode::Current);
                assert_eq!(window.fullscreen(ui.ctx()), fullscreen);
                window.leave(ui.ctx());
            });
            let commands = &frame.viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(!commands.iter().any(|command| matches!(
                command,
                ViewportCommand::Fullscreen(_)
                    | ViewportCommand::Maximized(_)
                    | ViewportCommand::InnerSize(_)
                    | ViewportCommand::OuterPosition(_)
            )));
        }
    }

    #[test]
    fn explicit_windowed_play_restores_preexisting_fullscreen() {
        let ctx = Context::default();
        let mut window = SlideshowWindow::default();
        let frame = ctx.run_ui(input(true, false), |ui| {
            window.enter(ui.ctx(), StartMode::Windowed);
            assert!(!window.fullscreen(ui.ctx()));
            window.leave(ui.ctx());
        });
        let commands: Vec<_> = frame.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter_map(|command| match command {
                ViewportCommand::Fullscreen(value) => Some(*value),
                _ => None,
            })
            .collect();
        assert_eq!(commands, [false, true]);
    }
}
