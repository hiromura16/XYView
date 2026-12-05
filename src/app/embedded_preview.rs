use super::editor::{take_result, worker};
use super::*;
use crate::embedded_preview::{self, PreviewSet, ThumbnailDraft};
use image::RgbaImage;
use std::collections::HashSet;

type Job<T> = Receiver<Result<T, String>>;

enum Completed {
    Extracted(PathBuf),
    Regenerated(PathBuf),
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    source: Option<PathBuf>,
    listing: Option<Job<PreviewSet>>,
    images: Option<Arc<PreviewSet>>,
    list_error: Option<String>,
    selected: usize,
    decoding: Option<(usize, Job<RgbaImage>)>,
    texture: Option<(usize, Result<TextureHandle, String>)>,
    preparing: Option<Job<(ThumbnailDraft, RgbaImage)>>,
    draft: Option<(Arc<ThumbnailDraft>, TextureHandle)>,
    operation: Option<Job<Completed>>,
    result: Option<Result<Completed, String>>,
}

impl Browser {
    pub(super) fn embedded_preview_entry(&mut self, ui: &mut Ui) {
        if !self.enabled(Feature::ExtractEmbeddedPreview)
            && !self.enabled(Feature::RegenerateEmbeddedThumbnail)
        {
            return;
        }
        let path = self.embedded_preview_input(None);
        if ui
            .add_enabled(path.is_some(), egui::Button::new("埋め込みサムネイル…"))
            .on_hover_text(self.shortcut_hint(crate::shortcuts::Action::EmbeddedPreview))
            .clicked()
            && let Some(path) = path
        {
            self.open_embedded_preview(path, ui.ctx());
            ui.close();
        }
    }

    pub(super) fn embedded_preview_shortcut(&mut self, viewer_index: Option<usize>, ctx: &Context) {
        if self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.slideshow_mode)
        {
            return;
        }
        if let Some(path) = self.embedded_preview_input(viewer_index) {
            self.open_embedded_preview(path, ctx);
        }
    }

    fn embedded_preview_input(&self, viewer_index: Option<usize>) -> Option<PathBuf> {
        let index = match viewer_index {
            Some(index) => index,
            None if self.selected.len() == 1 => *self.selected.first()?,
            None => return None,
        };
        let photo = self.photos.get(index)?;
        let can_extract = self.enabled(Feature::ExtractEmbeddedPreview)
            && embedded_preview::can_extract(&photo.path);
        let can_regenerate = self.enabled(Feature::RegenerateEmbeddedThumbnail)
            && crate::jpeg_transform::is_jpeg(&photo.path);
        (can_extract || can_regenerate).then(|| photo.path.to_path_buf())
    }

    fn open_embedded_preview(&mut self, path: PathBuf, ctx: &Context) {
        let extract =
            self.enabled(Feature::ExtractEmbeddedPreview) && embedded_preview::can_extract(&path);
        let panel = &mut self.embedded_preview;
        if panel.operation.is_some() {
            panel.open = true;
            return;
        }
        *panel = Panel {
            open: true,
            source: Some(path),
            ..Default::default()
        };
        if extract {
            panel.read_list(ctx);
        }
    }

    pub(super) fn embedded_preview_ui(&mut self, ctx: &Context) {
        #[cfg(feature = "qa")]
        let verify = crate::qa::embedded_preview();
        #[cfg(feature = "qa")]
        if verify.is_some()
            && !self.embedded_preview.open
            && self.probe.is_some()
            && let Some(path) = self
                .order
                .iter()
                .find_map(|&index| self.embedded_preview_input(Some(index)))
        {
            self.open_embedded_preview(path, ctx);
        }
        if !self.embedded_preview.open && self.embedded_preview.operation.is_none() {
            return;
        }
        let can_extract = self.enabled(Feature::ExtractEmbeddedPreview);
        let can_regenerate = self.enabled(Feature::RegenerateEmbeddedThumbnail);
        if let Some(path) = self.embedded_preview.update(ctx) {
            self.metadata_panel.invalidate();
            self.detail_info.clear();
            self.folder_covers.clear();
            self.rebuild_thumbnail_paths(HashSet::from([Arc::from(path)]), ctx);
            if can_extract && self.embedded_preview.open {
                self.embedded_preview.read_list(ctx);
            }
        }
        let panel = &mut self.embedded_preview;
        if !panel.open {
            if panel.operation.is_none() {
                *panel = Panel::default();
            }
            return;
        }
        let Some(path) = panel.source.clone() else {
            return;
        };
        let can_extract = can_extract && embedded_preview::can_extract(&path);
        let can_regenerate = can_regenerate && crate::jpeg_transform::is_jpeg(&path);
        if !can_extract && !can_regenerate {
            panel.dismiss();
            return;
        }
        #[cfg(feature = "qa")]
        if let Some(mode) = verify.as_deref()
            && panel.result.is_none()
            && panel.operation.is_none()
        {
            match mode {
                "extract"
                    if panel
                        .texture
                        .as_ref()
                        .is_some_and(|(_, result)| result.is_ok()) =>
                {
                    if let Some(destination) = std::env::var_os("XYVIEW_VERIFY_EMBEDDED_DEST") {
                        panel.save_preview(PathBuf::from(destination), ctx);
                    }
                }
                "regenerate" if panel.draft.is_some() => panel.commit_draft(ctx),
                "regenerate" if panel.preparing.is_none() => panel.prepare_draft(ctx),
                "confirm" if panel.preparing.is_none() && panel.draft.is_none() => {
                    panel.prepare_draft(ctx)
                }
                _ => {}
            }
        }
        let mut open = true;
        egui::Window::new("埋め込みサムネイル")
            .open(&mut open)
            .collapsible(false)
            .default_width(600.0)
            .show(ctx, |ui| {
                ui.add(
                    egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy())
                        .truncate(),
                )
                .on_hover_text(path.display().to_string());
                if can_extract && can_regenerate && panel.draft.is_some() {
                    ui.separator();
                    ui.columns(2, |columns| {
                        panel.extraction(&mut columns[0], &path, 184.0);
                        panel.regeneration(&mut columns[1], 184.0);
                    });
                } else {
                    if can_extract {
                        panel.extraction(ui, &path, 265.0);
                    }
                    if can_regenerate {
                        if can_extract {
                            ui.separator();
                        }
                        panel.regeneration(ui, 184.0);
                    }
                }
                if panel.operation.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("保存中…");
                    });
                }
                if let Some(result) = &panel.result {
                    match result {
                        Ok(Completed::Extracted(path)) | Ok(Completed::Regenerated(path)) => {
                            let label = format!(
                                "保存しました · {}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            );
                            ui.add(egui::Label::new(label).truncate())
                                .on_hover_text(path.display().to_string());
                        }
                        Err(error) => {
                            ui.colored_label(accent_color(), error);
                        }
                    }
                }
            });
        if !open {
            panel.dismiss();
        }
        #[cfg(feature = "qa")]
        if (verify.as_deref() == Some("confirm") && panel.draft.is_some()
            || verify.is_some() && panel.result.as_ref().is_some_and(Result::is_ok))
            && panel.listing.is_none()
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "embedded-preview.png");
        }
    }
}

impl Panel {
    pub(super) fn visible(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) -> bool {
        let was_open = std::mem::take(&mut self.open);
        if was_open && self.operation.is_none() {
            *self = Self::default();
        }
        was_open
    }

    fn read_list(&mut self, ctx: &Context) {
        let Some(source) = self.source.clone() else {
            return;
        };
        self.selected = 0;
        self.images = None;
        self.decoding = None;
        self.texture = None;
        self.list_error = None;
        self.listing = Some(worker(ctx.clone(), move || {
            PreviewSet::open(&source).map_err(|error| error.to_string())
        }));
    }

    fn update(&mut self, ctx: &Context) -> Option<PathBuf> {
        if let Some(result) = self.listing.as_ref().and_then(take_result) {
            self.listing = None;
            match result {
                Ok(images) => self.images = Some(Arc::new(images)),
                Err(error) => self.list_error = Some(error),
            }
        }
        if let Some((index, result)) = self
            .decoding
            .as_ref()
            .and_then(|(index, job)| take_result(job).map(|result| (*index, result)))
        {
            self.decoding = None;
            if index == self.selected {
                self.texture = Some((
                    index,
                    result.map(|image| texture(ctx, "stored-preview", image)),
                ));
            }
        }
        if let Some(result) = self.preparing.as_ref().and_then(take_result) {
            self.preparing = None;
            match result {
                Ok((draft, pixels)) => {
                    self.draft = Some((
                        Arc::new(draft),
                        texture(ctx, "regenerated-thumbnail", pixels),
                    ))
                }
                Err(error) => self.result = Some(Err(error)),
            }
        }
        if let Some(result) = self.operation.as_ref().and_then(take_result) {
            self.operation = None;
            let changed = match &result {
                Ok(Completed::Regenerated(path)) => {
                    self.draft = None;
                    Some(path.clone())
                }
                _ => None,
            };
            self.result = Some(result);
            return changed;
        }
        None
    }

    fn extraction(&mut self, ui: &mut Ui, source: &Path, height: f32) {
        if self.listing.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("埋め込み画像を確認中…");
            });
            return;
        }
        if let Some(error) = &self.list_error {
            ui.colored_label(accent_color(), error);
        }
        let Some(images) = self.images.clone() else {
            return;
        };
        if images.images.is_empty() {
            ui.label("取り出せる埋め込み画像がありません");
            return;
        }
        let describe = |index: usize| {
            let image = &images.images[index];
            format!("{} · {} × {} px", image.label, image.size[0], image.size[1])
        };
        if images.images.len() == 1 {
            ui.label(describe(0));
        } else {
            egui::ComboBox::from_id_salt("embedded-preview-options")
                .selected_text(describe(self.selected))
                .show_ui(ui, |ui| {
                    for index in 0..images.images.len() {
                        ui.selectable_value(&mut self.selected, index, describe(index));
                    }
                });
        }
        let current = self
            .texture
            .as_ref()
            .filter(|(index, _)| *index == self.selected);
        if let Some((_, pixels)) = current {
            match pixels {
                Ok(texture) => show_image(ui, texture, height),
                Err(error) => {
                    ui.colored_label(accent_color(), error);
                }
            }
        } else if self.decoding.is_none() {
            let index = self.selected;
            let images = Arc::clone(&images);
            self.decoding = Some((
                index,
                worker(ui.ctx().clone(), move || {
                    images.images[index]
                        .pixels()
                        .map_err(|error| error.to_string())
                }),
            ));
        }
        ui.horizontal_wrapped(|ui| {
            let current = &images.images[self.selected];
            ui.label(format!(
                "{} · {:.1} KiB",
                current.extension.to_uppercase(),
                current.bytes as f64 / 1024.0
            ));
            if ui
                .add_enabled(
                    self.operation.is_none(),
                    egui::Button::new("画像を取り出す…"),
                )
                .clicked()
            {
                let mut picker = rfd::FileDialog::new()
                    .add_filter(current.extension, &[current.extension])
                    .set_file_name(format!(
                        "{}-埋め込み.{}",
                        source.file_stem().unwrap_or_default().to_string_lossy(),
                        current.extension
                    ));
                if let Some(parent) = source.parent() {
                    picker = picker.set_directory(parent);
                }
                if let Some(destination) = picker.save_file() {
                    self.save_preview(destination, ui.ctx());
                }
            }
        });
    }

    fn regeneration(&mut self, ui: &mut Ui, height: f32) {
        if self.preparing.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("JPEGの元画像からサムネイルを作成中…");
            });
        } else if let Some((_, texture)) = &self.draft {
            ui.strong("新しい埋め込みサムネイル");
            show_image(ui, texture, height);
            ui.label("選択したJPEGを更新します。初回編集前のファイルは _original に保存します。");
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        self.operation.is_none(),
                        egui::Button::new("JPEGのサムネイルを更新"),
                    )
                    .clicked()
                {
                    self.commit_draft(ui.ctx());
                }
                if ui
                    .add_enabled(self.operation.is_none(), egui::Button::new("取り消す"))
                    .clicked()
                {
                    self.draft = None;
                }
            });
        } else if ui
            .add_enabled(
                self.operation.is_none(),
                egui::Button::new("新しいサムネイルを確認…"),
            )
            .clicked()
        {
            self.prepare_draft(ui.ctx());
        }
    }

    fn save_preview(&mut self, destination: PathBuf, ctx: &Context) {
        let Some(images) = self.images.clone() else {
            return;
        };
        let index = self.selected;
        self.result = None;
        self.operation = Some(worker(ctx.clone(), move || {
            images.images[index]
                .save(&destination)
                .map(Completed::Extracted)
                .map_err(|error| error.to_string())
        }));
    }

    fn prepare_draft(&mut self, ctx: &Context) {
        let Some(source) = self.source.clone() else {
            return;
        };
        self.result = None;
        self.preparing = Some(worker(ctx.clone(), move || {
            let draft = ThumbnailDraft::prepare(&source).map_err(|error| error.to_string())?;
            let pixels = draft.pixels().map_err(|error| error.to_string())?;
            Ok((draft, pixels))
        }));
    }

    fn commit_draft(&mut self, ctx: &Context) {
        let Some((draft, _)) = &self.draft else {
            return;
        };
        let draft = Arc::clone(draft);
        self.result = None;
        self.operation = Some(worker(ctx.clone(), move || {
            draft
                .apply()
                .map(Completed::Regenerated)
                .map_err(|error| error.to_string())
        }));
    }
}

fn texture(ctx: &Context, name: &str, image: RgbaImage) -> TextureHandle {
    ctx.load_texture(
        name,
        egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ),
        egui::TextureOptions::LINEAR,
    )
}

fn show_image(ui: &mut Ui, image: &TextureHandle, height: f32) {
    let (outer, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    ui.painter().rect_filled(outer, 4.0, surface_fill());
    draw_photo(ui, outer.shrink(8.0), image);
}
