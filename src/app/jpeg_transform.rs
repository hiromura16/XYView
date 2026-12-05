use super::editor::{take_result, worker};
use super::*;
use crate::jpeg_transform::{self, Geometry, Plan, Region, Source, Turn};

type Job<T> = Receiver<Result<T, String>>;

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    loading: Option<Job<Source>>,
    source: Option<Arc<Source>>,
    preview: Option<(Turn, TextureHandle)>,
    turn: Turn,
    trim: bool,
    crop: Option<Region>,
    drag_origin: Option<egui::Pos2>,
    saving: Option<Job<PathBuf>>,
    result: Option<Result<PathBuf, String>>,
}

impl Browser {
    pub(super) fn jpeg_transform_entry(&mut self, ui: &mut Ui) {
        if !self.enabled(Feature::LosslessJpegOrientation)
            && !self.enabled(Feature::LosslessJpegCrop)
        {
            return;
        }
        let path = self.jpeg_transform_input();
        if ui
            .add_enabled(path.is_some(), egui::Button::new("JPEGのロスレス編集…"))
            .on_hover_text(self.shortcut_hint(crate::shortcuts::Action::LosslessJpeg))
            .clicked()
            && let Some(path) = path
        {
            self.open_jpeg_transform(path, ui.ctx());
            ui.close();
        }
    }

    pub(super) fn jpeg_transform_shortcut(&mut self, viewer_index: Option<usize>, ctx: &Context) {
        if (!self.enabled(Feature::LosslessJpegOrientation)
            && !self.enabled(Feature::LosslessJpegCrop))
            || self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.slideshow_mode)
        {
            return;
        }
        let path = if let Some(index) = viewer_index {
            let path = &self.photos[index].path;
            jpeg_transform::is_jpeg(path).then(|| path.to_path_buf())
        } else {
            self.jpeg_transform_input()
        };
        if let Some(path) = path {
            self.open_jpeg_transform(path, ctx);
        }
    }

    fn jpeg_transform_input(&self) -> Option<PathBuf> {
        if self.selected.len() != 1 {
            return None;
        }
        let path = &self.photos[*self.selected.first()?].path;
        jpeg_transform::is_jpeg(path).then(|| path.to_path_buf())
    }

    fn open_jpeg_transform(&mut self, path: PathBuf, ctx: &Context) {
        let panel = &mut self.jpeg_transform;
        if panel.saving.is_some() {
            panel.open = true;
            return;
        }
        *panel = Panel {
            open: true,
            loading: Some(worker(ctx.clone(), move || {
                Source::open(&path).map_err(|error| error.to_string())
            })),
            ..Default::default()
        };
    }

    pub(super) fn jpeg_transform_ui(&mut self, ctx: &Context) {
        #[cfg(feature = "qa")]
        let verify = crate::qa::jpeg_transform();
        #[cfg(feature = "qa")]
        if verify.is_some()
            && !self.jpeg_transform.open
            && self.probe.is_some()
            && let Some(path) = self
                .order
                .iter()
                .map(|&index| &self.photos[index].path)
                .find(|path| jpeg_transform::is_jpeg(path))
        {
            self.open_jpeg_transform(path.to_path_buf(), ctx);
        }
        if !self.jpeg_transform.open {
            return;
        }
        let allow_turn = self.enabled(Feature::LosslessJpegOrientation);
        let allow_crop = self.enabled(Feature::LosslessJpegCrop);
        if !allow_turn && !allow_crop {
            self.jpeg_transform.open = false;
            return;
        }
        let panel = &mut self.jpeg_transform;
        if let Some(result) = panel.loading.as_ref().and_then(take_result) {
            panel.loading = None;
            match result {
                Ok(source) => panel.source = Some(Arc::new(source)),
                Err(error) => panel.result = Some(Err(error)),
            }
        }
        if let Some(result) = panel.saving.as_ref().and_then(take_result) {
            panel.saving = None;
            panel.result = Some(result);
        }
        let source = panel.source.clone();
        #[cfg(feature = "qa")]
        if let Some(destination) = &verify
            && let Some(source) = &source
            && panel.saving.is_none()
            && panel.result.is_none()
        {
            let geometry = source.geometry(panel.turn);
            let [x, y] = geometry.block;
            let [width, height] = geometry.trimmed;
            if x < width && y < height {
                let crop = Region {
                    x,
                    y,
                    width: width - x,
                    height: height - y,
                };
                panel.trim = geometry.full != geometry.trimmed;
                panel.crop = Some(crop);
                if let Ok(plan) = source.plan(panel.turn, panel.crop, panel.trim) {
                    panel.save(Arc::clone(source), plan, destination.clone(), ctx);
                }
            }
        }
        let mut open = true;
        egui::Window::new("JPEGのロスレス編集")
            .open(&mut open)
            .default_width(630.0)
            .collapsible(false)
            .show(ctx, |ui| {
                if let Some(source) = &source {
                    panel.options(ui, source, allow_turn, allow_crop);
                } else if panel.loading.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("画像を読み込み中…");
                    });
                }
                if let Some(result) = &panel.result {
                    match result {
                        Ok(path) => {
                            let label = format!(
                                "保存しました · {}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            );
                            ui.add(egui::Label::new(&label).truncate())
                                .on_hover_text(path.display().to_string());
                        }
                        Err(error) => {
                            ui.colored_label(accent_color(), error);
                        }
                    }
                }
            });
        panel.open = open;
        #[cfg(feature = "qa")]
        if verify.is_some()
            && panel.result.as_ref().is_some_and(Result::is_ok)
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "jpeg-transform.png");
        }
    }
}

impl Panel {
    pub(super) fn visible(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) -> bool {
        std::mem::take(&mut self.open)
    }

    fn options(&mut self, ui: &mut Ui, source: &Arc<Source>, allow_turn: bool, allow_crop: bool) {
        let name = source
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        ui.add(egui::Label::new(name).truncate())
            .on_hover_text(source.path.display().to_string());
        let previous_turn = self.turn;
        let previous_trim = self.trim;
        if !allow_turn {
            self.turn = Turn::CAMERA;
        }
        if !allow_crop {
            self.crop = None;
        }
        ui.add_enabled_ui(self.saving.is_none(), |ui| {
            if allow_turn {
                ui.horizontal_wrapped(|ui| {
                    ui.label("向き");
                    let selected = Turn::OPTIONS.iter().find(|(turn, _)| *turn == self.turn).unwrap().1;
                    egui::ComboBox::from_id_salt("lossless-jpeg-turn").selected_text(selected).show_ui(ui, |ui| {
                        for (turn, label) in Turn::OPTIONS {
                            ui.selectable_value(&mut self.turn, turn, label);
                        }
                    });
                    if source.exif_orientation() != 1 {
                        ui.label(format!("EXIFの向き {}", source.exif_orientation()));
                    }
                });
            }
            let geometry = source.geometry(self.turn);
            if geometry.trimmed != geometry.full {
                let [full_width, full_height] = geometry.full;
                let [width, height] = geometry.trimmed;
                ui.checkbox(&mut self.trim, "端の不完全なブロックを取り除く")
                    .on_hover_text(format!("対象範囲は {full_width} × {full_height} px から {width} × {height} px になります"));
            }
            let size = geometry.size(self.trim);
            if (previous_turn != self.turn || previous_trim != self.trim) && self.crop.is_some() {
                self.crop = Some(Region::whole(size));
            }
            if allow_crop && !size.contains(&0) {
                let mut crop_on = self.crop.is_some();
                if ui.checkbox(&mut crop_on, "切り抜き範囲を指定").changed() {
                    self.crop = crop_on.then(|| Region::whole(size));
                }
                if let Some(crop) = &mut self.crop {
                    region_inputs(ui, crop, size, geometry.block);
                }
            }
            self.image(ui, source, geometry);
        });
        let plan = source.plan(self.turn, self.crop, self.trim);
        match &plan {
            Ok(plan) => {
                ui.label(format!(
                    "出力サイズ  {} × {} px",
                    plan.size[0], plan.size[1]
                ));
            }
            Err(error) => {
                ui.label(error.to_string());
            }
        }
        if self.saving.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("JPEGを保存中…");
            });
        } else if ui
            .add_enabled(
                plan.is_ok() && (allow_turn || self.crop.is_some()),
                egui::Button::new("別のJPEGに保存…"),
            )
            .clicked()
            && let Ok(plan) = plan
        {
            let stem = source
                .path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy();
            let mut picker = rfd::FileDialog::new()
                .add_filter("JPEG", &["jpg", "jpeg"])
                .set_file_name(format!("{stem}-ロスレス.jpg"));
            if let Some(parent) = source.path.parent() {
                picker = picker.set_directory(parent);
            }
            if let Some(path) = picker.save_file() {
                let path = if jpeg_transform::is_jpeg(&path) {
                    path
                } else {
                    path.with_extension("jpg")
                };
                self.save(Arc::clone(source), plan, path, ui.ctx());
            }
        }
    }

    fn save(&mut self, source: Arc<Source>, plan: Plan, path: PathBuf, ctx: &Context) {
        self.result = None;
        self.saving = Some(worker(ctx.clone(), move || {
            source.save(plan, &path).map_err(|error| error.to_string())
        }));
    }

    fn image(&mut self, ui: &mut Ui, source: &Source, geometry: Geometry) {
        if self
            .preview
            .as_ref()
            .is_none_or(|(turn, _)| *turn != self.turn)
        {
            let pixels = source.preview(self.turn);
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [pixels.width() as usize, pixels.height() as usize],
                pixels.as_raw(),
            );
            self.preview = Some((
                self.turn,
                ui.ctx().load_texture(
                    "jpeg-transform-preview",
                    image,
                    egui::TextureOptions::LINEAR,
                ),
            ));
        }
        let Some((_, texture)) = &self.preview else {
            return;
        };
        let (area, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 335.0), egui::Sense::hover());
        ui.painter().rect_filled(area, 4.0, surface_fill());
        let rect = draw_photo(ui, area.shrink(8.0), texture);
        let response = ui.interact(
            rect,
            ui.scope_id().with("lossless-jpeg-region"),
            egui::Sense::click_and_drag(),
        );
        let transform = egui::emath::RectTransform::from_to(
            Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(geometry.full[0] as f32, geometry.full[1] as f32),
            ),
            rect,
        );
        let bounds = geometry.size(self.trim);
        if self.trim && bounds != geometry.full {
            let keep = transform.transform_rect(Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(bounds[0] as f32, bounds[1] as f32),
            ));
            shade_outside(ui, rect, keep, 155);
        }
        if !bounds.contains(&0)
            && let Some(crop) = &mut self.crop
        {
            let to_pixel = |point| transform.inverse().transform_pos(point);
            if response.drag_started() {
                self.drag_origin = ui.input(|input| input.pointer.press_origin()).map(to_pixel);
            }
            if let Some(start) = self.drag_origin
                && let Some(pointer) = response.interact_pointer_pos()
            {
                let end = to_pixel(pointer);
                let x = start
                    .x
                    .min(end.x)
                    .floor()
                    .clamp(0.0, (bounds[0] - 1) as f32) as u32;
                let y = start
                    .y
                    .min(end.y)
                    .floor()
                    .clamp(0.0, (bounds[1] - 1) as f32) as u32;
                let right = start
                    .x
                    .max(end.x)
                    .ceil()
                    .clamp((x + 1) as f32, bounds[0] as f32) as u32;
                let bottom = start
                    .y
                    .max(end.y)
                    .ceil()
                    .clamp((y + 1) as f32, bounds[1] as f32) as u32;
                *crop = Region {
                    x,
                    y,
                    width: right - x,
                    height: bottom - y,
                };
            }
            if response.drag_stopped() {
                self.drag_origin = None;
            }
            let outline = transform.transform_rect(Rect::from_min_size(
                pos2(crop.x as f32, crop.y as f32),
                vec2(crop.width as f32, crop.height as f32),
            ));
            shade_outside(ui, rect, outline, 105);
            ui.painter().rect_stroke(
                outline,
                0.0,
                Stroke::new(2.0, accent_color()),
                egui::StrokeKind::Inside,
            );
        }
    }
}

fn shade_outside(ui: &Ui, frame: Rect, inside: Rect, opacity: u8) {
    let fill = Color32::from_black_alpha(opacity);
    for (start, end) in [
        (frame.min, pos2(frame.right(), inside.top())),
        (pos2(frame.left(), inside.bottom()), frame.max),
        (
            pos2(frame.left(), inside.top()),
            pos2(inside.left(), inside.bottom()),
        ),
        (
            pos2(inside.right(), inside.top()),
            pos2(frame.right(), inside.bottom()),
        ),
    ] {
        ui.painter()
            .rect_filled(Rect::from_min_max(start, end), 0.0, fill);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::Action;

    #[test]
    fn dragging_inside_the_centered_preview_selects_source_pixels() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("プレビュー.jpg");
        image::RgbImage::new(80, 64).save(&path).unwrap();
        let source = Source::open(&path).unwrap();
        let geometry = source.geometry(Turn::CAMERA);
        let mut panel = Panel {
            crop: Some(Region::whole(geometry.full)),
            ..Default::default()
        };
        let mut frame = |events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(540.0, 390.0))),
                    ..Default::default()
                },
                |ui| panel.image(ui, &source, geometry),
            )
        };
        let output = frame(Vec::new());
        let rect = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) => Some(mesh.calc_bounds()),
                _ => None,
            })
            .unwrap();
        let project = egui::emath::RectTransform::from_to(
            Rect::from_min_size(pos2(0.0, 0.0), vec2(80.0, 64.0)),
            rect,
        );
        let start = project.transform_pos(pos2(16.4, 16.4));
        let end = project.transform_pos(pos2(72.6, 50.6));
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = frame(vec![egui::Event::PointerMoved(start)]);
        let _ = frame(vec![press(start, true)]);
        let _ = frame(vec![egui::Event::PointerMoved(end)]);
        let _ = frame(vec![press(end, false)]);
        assert_eq!(
            panel.crop,
            Some(Region {
                x: 16,
                y: 16,
                width: 57,
                height: 35
            })
        );
        assert_eq!(
            source.plan(panel.turn, panel.crop, false).unwrap().size,
            [57, 35]
        );
    }

    #[test]
    fn lossless_jpeg_shortcut_obeys_features_and_close_keeps_the_selected_photo() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("選択中.jpg");
        image::RgbImage::new(32, 32).save(&path).unwrap();
        let mut browser = Browser::with_state(&ctx, None, Some(temp.path().join("state")));
        browser.photos.push(Photo {
            name: "選択中.jpg".into(),
            search_name: "選択中.jpg".into(),
            path: Arc::from(path),
            video: false,
            raw: false,
            pdf: false,
            hdr: None,
            extra: None,
        });
        browser.order.push(0);
        browser.selected.insert(0);
        browser
            .settings
            .set(Feature::LosslessJpegOrientation, false);
        browser.settings.set(Feature::LosslessJpegCrop, false);
        browser.run_shortcut(Action::LosslessJpeg, &ctx);
        assert!(!browser.jpeg_transform.visible());
        browser.settings.set(Feature::LosslessJpegCrop, true);
        browser.run_shortcut(Action::LosslessJpeg, &ctx);
        assert!(browser.jpeg_transform.visible());
        assert!(
            browser
                .jpeg_transform
                .loading
                .as_ref()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .is_ok()
        );
        browser.run_shortcut(Action::Close, &ctx);
        assert!(!browser.jpeg_transform.visible());
        assert_eq!(browser.selected, BTreeSet::from([0]));
    }
}

fn region_inputs(ui: &mut Ui, crop: &mut Region, [width, height]: [u32; 2], block: [u32; 2]) {
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut crop.x)
                .prefix("左 ")
                .range(0..=width - 1),
        );
        ui.add(
            egui::DragValue::new(&mut crop.y)
                .prefix("上 ")
                .range(0..=height - 1),
        );
        ui.add(
            egui::DragValue::new(&mut crop.width)
                .prefix("幅 ")
                .range(1..=width - crop.x),
        );
        ui.add(
            egui::DragValue::new(&mut crop.height)
                .prefix("高さ ")
                .range(1..=height - crop.y),
        );
        let aligned = crop.x % block[0] == 0 && crop.y % block[1] == 0;
        if ui
            .add_enabled(!aligned, egui::Button::new("左上をブロック境界にそろえる"))
            .on_hover_text(format!(
                "JPEGのブロックは {} × {} px。右下を維持して左上を手前の境界にそろえます。",
                block[0], block[1]
            ))
            .clicked()
        {
            crop.align_origin(block);
        }
        ui.label(format!("境界 {} × {} px", block[0], block[1]));
    });
}
