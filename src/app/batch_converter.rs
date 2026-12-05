use super::contact_sheet::Job;
use super::editor::{details, edit_controls};
use super::*;
use crate::batch_convert::{self, Conflict, Input, Recipe};
use crate::edits::Edit;
use crate::export::Format;
use std::sync::mpsc;

type Preview = [egui::ColorImage; 2];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Input,
    Process,
    Output,
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    sources: Vec<Input>,
    known: BTreeSet<String>,
    sample_index: Option<usize>,
    selected_edit: usize,
    tab: Tab,
    recursive: bool,
    recipe: Recipe,
    folder_loading: Option<Receiver<Result<Vec<Input>, String>>>,
    preview_loading: Option<Receiver<Result<Preview, String>>>,
    before_after: Option<[TextureHandle; 2]>,
    export_preview: super::export_preview::Panel,
    output: Option<PathBuf>,
    preset: String,
    job: Option<Job>,
    result: Option<Result<String, String>>,
}

impl Browser {
    pub(super) fn batch_convert_entry(&mut self, ui: &mut Ui) {
        if self.enabled(Feature::BatchConvert) && ui.button("一括変換…").clicked() {
            self.open_batch_convert();
            ui.close();
        }
    }

    pub(super) fn open_batch_convert(&mut self) {
        if self.batch_convert.sources.is_empty() && !self.selected.is_empty() {
            let paths = self.creation_images(self.enabled(Feature::RawDisplay));
            self.batch_convert.add(paths.into_iter().map(Input::file));
        }
        self.batch_convert.open = true;
    }

    pub(super) fn batch_convert_ui(&mut self, ctx: &Context) {
        #[cfg(feature = "qa")]
        if crate::qa::batch_metadata_preview()
            && !self.batch_convert.open
            && self.probe.is_some()
            && let Some(position) = self.order.iter().position(|&index| {
                let photo = &self.photos[index];
                photo.is_still() && !photo.raw
            })
        {
            self.pick(position, egui::Modifiers::NONE);
            self.open_batch_convert();
            let panel = &mut self.batch_convert;
            panel.tab = Tab::Output;
            panel.recipe.format = Some(Format::Png);
            panel.recipe.metadata.embedded.exif = true;
            panel.recipe.metadata.embedded.xmp = true;
            panel.recipe.encoding.flatten_alpha = true;
            panel.export_preview.verify();
        }
        if !self.batch_convert.open || !self.enabled(Feature::BatchConvert) {
            self.batch_convert.export_preview.invalidate();
            return;
        }
        let preview = self.enabled(Feature::BatchConvertPreview);
        let naming = self.enabled(Feature::BatchConvertNames);
        let variants = self.enabled(Feature::BatchConvertVariants);
        let workers = self.enabled(Feature::BatchConvertWorkers);
        let presets = self.enabled(Feature::BatchConvertPresets);
        let metadata = self.enabled(Feature::BatchConvertMetadata);
        let encoding = self.enabled(Feature::ExportQuality);
        let bmp = self.enabled(Feature::ExportBmp);
        let color_depth = self.enabled(Feature::ExportColorDepth);
        let alpha = self.enabled(Feature::ExportAlpha);
        let export_preview = self.enabled(Feature::ExportPreview);
        let checkerboard = self.transparency_texture(ctx).id();
        let use_raw = self.enabled(Feature::RawDisplay);
        let show_hidden = self.enabled(Feature::HiddenEntries);
        let allowed: BTreeSet<_> = Edit::available()
            .iter()
            .map(details)
            .filter(|feature| self.enabled(*feature))
            .collect();
        let available = |edit: &Edit| allowed.contains(&details(edit));

        let mut open = true;
        let mut add_current = false;
        let mut save_preset = false;
        let mut show_help = false;
        let panel = &mut self.batch_convert;
        if panel.tab != Tab::Output || !export_preview {
            panel.export_preview.invalidate();
        }
        panel.update(ctx);
        egui::Window::new("一括変換")
            .open(&mut open)
            .default_width(740.0)
            .default_height(510.0)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (tab, name) in [
                        (Tab::Input, "入力"),
                        (Tab::Process, "処理"),
                        (Tab::Output, "出力"),
                    ] {
                        ui.selectable_value(&mut panel.tab, tab, name);
                    }
                    ui.label(format!("入力 {} 件", panel.sources.len()));
                    show_help = ui.small_button("ヘルプ").clicked();
                });
                ui.separator();
                if let Some(job) = &panel.job {
                    job.progress(ui, Some(panel.sources.len()));
                } else {
                    match panel.tab {
                        Tab::Input => add_current = panel.input_tab(ui, use_raw, show_hidden),
                        Tab::Process => {
                            self.keyboard_editing |= panel.process_tab(ui, preview, available);
                        }
                        Tab::Output => {
                            self.keyboard_editing |= panel.destination_tab(
                                ui, naming, variants, workers, metadata, encoding, bmp,
                            );
                            if color_depth {
                                let format = panel.recipe.format.unwrap_or(Format::Png);
                                super::export_preview::color_depth_controls(
                                    ui,
                                    format,
                                    &mut panel.recipe.encoding,
                                    alpha,
                                );
                            }
                            if alpha {
                                super::export_preview::alpha_controls(
                                    ui,
                                    panel.recipe.format,
                                    &mut panel.recipe.encoding,
                                );
                            }
                            if export_preview {
                                panel.encoding_preview(
                                    ui,
                                    available,
                                    metadata,
                                    (encoding, color_depth, alpha),
                                    bmp,
                                    checkerboard,
                                );
                            }
                            if presets {
                                ui.horizontal_wrapped(|ui| {
                                    ui.menu_button("プリセット", |ui| {
                                        if self.settings.conversion_presets.is_empty() {
                                            ui.label("保存したプリセットはありません");
                                        }
                                        for (name, recipe) in &self.settings.conversion_presets {
                                            if ui.button(name).clicked() {
                                                panel.recipe = recipe.clone();
                                                panel.selected_edit = 0;
                                                panel.preset.clone_from(name);
                                                panel.clear_preview();
                                                ui.close();
                                            }
                                        }
                                    });
                                    self.keyboard_editing |= ui
                                        .add(
                                            egui::TextEdit::singleline(&mut panel.preset)
                                                .hint_text("プリセット名")
                                                .char_limit(64),
                                        )
                                        .has_focus();
                                    let name = panel.preset.trim();
                                    if ui
                                        .add_enabled(!name.is_empty(), egui::Button::new("保存"))
                                        .clicked()
                                    {
                                        self.settings
                                            .conversion_presets
                                            .insert(name.to_owned(), panel.recipe.clone());
                                        save_preset = true;
                                    }
                                    if ui
                                        .add_enabled(
                                            self.settings.conversion_presets.contains_key(name),
                                            egui::Button::new("削除"),
                                        )
                                        .clicked()
                                    {
                                        self.settings.conversion_presets.remove(name);
                                        save_preset = true;
                                    }
                                });
                            }
                        }
                    }
                    ui.separator();
                    let ready = !panel.sources.is_empty()
                        && panel.folder_loading.is_none()
                        && panel.recipe.format.is_none_or(|format| format.enabled(bmp))
                        && panel.output.is_some();
                    if ui
                        .add_enabled(ready, egui::Button::new("変換する"))
                        .clicked()
                    {
                        let mut recipe = panel.recipe.clone();
                        recipe.edits.retain(available);
                        if !naming {
                            recipe.pattern = "{name}".into();
                            recipe.preserve_folders = false;
                            recipe.conflict = Conflict::Suffix;
                        }
                        if !variants {
                            recipe.variants.clear();
                        }
                        if !workers {
                            recipe.workers = 1;
                        }
                        if !metadata {
                            recipe.metadata = Default::default();
                        }
                        if !encoding {
                            recipe.quality = Recipe::default().quality;
                        }
                        recipe.encoding =
                            recipe
                                .encoding
                                .enabled_options(encoding, color_depth, alpha);
                        panel.start(ui.ctx(), recipe, bmp);
                    }
                }
                if let Some(result) = &panel.result {
                    egui::ScrollArea::vertical()
                        .id_salt("batch-report")
                        .max_height(130.0)
                        .show(ui, |ui| match result {
                            Ok(message) => {
                                ui.label(message);
                            }
                            Err(error) => {
                                ui.colored_label(accent_color(), error);
                            }
                        });
                }
            });
        panel.open = open;
        if add_current {
            let inputs: Vec<_> = self
                .order
                .iter()
                .copied()
                .filter(|&index| {
                    self.photos[index].is_still() && (use_raw || !self.photos[index].raw)
                })
                .map(|index| Input::file(self.photos[index].path.to_path_buf()))
                .collect();
            self.batch_convert.add(inputs);
        }
        if save_preset {
            self.persist();
        }
        if show_help {
            self.open_help_topic(Feature::BatchConvert.label());
        }
        #[cfg(feature = "qa")]
        if crate::qa::batch_metadata_preview()
            && let Some(bytes) = self.batch_convert.export_preview.verified_size()
            && let Some(probe) = &mut self.probe
        {
            probe.capture_export_preview(ctx, bytes);
        }
    }
}

impl Panel {
    fn add(&mut self, inputs: impl IntoIterator<Item = Input>) {
        for input in inputs {
            let key = input.path.to_string_lossy().to_lowercase();
            if self.known.insert(key) {
                self.sources.push(input);
            }
        }
        if !self.sources.is_empty() && self.sample_index.is_none() {
            self.sample_index = Some(0);
        }
    }

    fn input_tab(&mut self, ui: &mut Ui, use_raw: bool, show_hidden: bool) -> bool {
        let mut add_current = false;
        ui.horizontal_wrapped(|ui| {
            if ui.button("画像を追加…").clicked()
                && let Some(paths) = rfd::FileDialog::new().pick_files()
            {
                self.add(
                    paths
                        .into_iter()
                        .filter(|path| batch_convert::accepts(path, use_raw))
                        .map(Input::file),
                );
            }
            if ui
                .add_enabled(
                    self.folder_loading.is_none(),
                    egui::Button::new("フォルダを追加…"),
                )
                .clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                let (send, receive) = mpsc::sync_channel(1);
                let ctx = ui.ctx().clone();
                let recursive = self.recursive;
                self.folder_loading = Some(receive);
                std::thread::spawn(move || {
                    let result =
                        batch_convert::folder_inputs(&path, recursive, use_raw, show_hidden)
                            .map_err(|error| error.to_string());
                    let _ = send.send(result);
                    ctx.request_repaint();
                });
            }
            ui.checkbox(&mut self.recursive, "サブフォルダも含める");
            add_current = ui.button("現在の一覧を追加").clicked();
        });
        if self.folder_loading.is_some() {
            ui.spinner();
        }
        egui::ScrollArea::vertical()
            .id_salt("batch-sources")
            .max_height(290.0)
            .show_rows(ui, 20.0, self.sources.len(), |ui, rows| {
                for index in rows {
                    let selected = self.sample_index == Some(index);
                    let path = &self.sources[index].path;
                    if ui
                        .add(
                            egui::Button::new(path.display().to_string())
                                .selected(selected)
                                .truncate(),
                        )
                        .clicked()
                        && !selected
                    {
                        self.sample_index = Some(index);
                        self.clear_preview();
                    }
                }
            });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.sample_index.is_some(),
                    egui::Button::new("この入力を取り除く"),
                )
                .clicked()
                && let Some(index) = self.sample_index
            {
                let removed = self.sources.remove(index);
                self.known
                    .remove(&removed.path.to_string_lossy().to_lowercase());
                self.sample_index = self
                    .sources
                    .len()
                    .checked_sub(1)
                    .map(|last| index.min(last));
                self.clear_preview();
            }
            if ui
                .add_enabled(
                    !self.sources.is_empty(),
                    egui::Button::new("一覧を空にする"),
                )
                .clicked()
            {
                self.sources.clear();
                self.known.clear();
                self.sample_index = None;
                self.clear_preview();
            }
        });
        add_current
    }

    fn process_tab(
        &mut self,
        ui: &mut Ui,
        preview: bool,
        available: impl Fn(&Edit) -> bool,
    ) -> bool {
        let old_edits = self.recipe.edits.clone();
        let mut typing = false;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(270.0);
                ui.menu_button("処理を追加", |ui| {
                    for edit in Edit::available().into_iter().filter(&available) {
                        if ui.button(edit.label()).clicked() {
                            self.recipe.edits.push(edit);
                            self.selected_edit = self.recipe.edits.len() - 1;
                            ui.close();
                        }
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt("batch-edits")
                    .max_height(100.0)
                    .show(ui, |ui| {
                        for (index, edit) in self.recipe.edits.iter().enumerate() {
                            if ui
                                .selectable_label(self.selected_edit == index, edit.label())
                                .clicked()
                            {
                                self.selected_edit = index;
                            }
                        }
                    });
                let count = self.recipe.edits.len();
                let current = &mut self.selected_edit;
                *current = (*current).min(count.saturating_sub(1));
                if count > 0 {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(*current > 0, egui::Button::new("上へ"))
                            .clicked()
                        {
                            self.recipe.edits.swap(*current, *current - 1);
                            *current -= 1;
                        }
                        if ui
                            .add_enabled(*current + 1 < count, egui::Button::new("下へ"))
                            .clicked()
                        {
                            self.recipe.edits.swap(*current, *current + 1);
                            *current += 1;
                        }
                        if ui.small_button("取り除く").clicked() {
                            self.recipe.edits.remove(*current);
                        }
                    });
                    if let Some(edit) = self.recipe.edits.get_mut(*current) {
                        if available(edit) {
                            typing |= edit_controls(ui, edit);
                        } else {
                            ui.label("この処理は機能設定でオフになっています");
                        }
                    }
                }
            });
            if preview {
                ui.vertical(|ui| {
                    if ui
                        .add_enabled(
                            self.sample_index.is_some() && self.preview_loading.is_none(),
                            egui::Button::new("変換前後を見る"),
                        )
                        .clicked()
                    {
                        self.preview(ui.ctx(), &available);
                    }
                    if self.preview_loading.is_some() {
                        ui.spinner();
                    }
                    if let Some([before, after]) = &self.before_after {
                        let width = (ui.available_width() * 0.5 - 8.0).clamp(100.0, 260.0);
                        ui.horizontal_top(|ui| {
                            for (label, texture) in [("変換前", before), ("変換後", after)] {
                                ui.vertical(|ui| {
                                    ui.label(label);
                                    ui.add(egui::Image::new(texture).max_size(vec2(width, 240.0)));
                                });
                            }
                        });
                    }
                });
            }
        });
        if old_edits != self.recipe.edits {
            self.clear_preview();
        }
        typing
    }

    fn destination_tab(
        &mut self,
        ui: &mut Ui,
        naming: bool,
        variants: bool,
        workers: bool,
        metadata: bool,
        encoding: bool,
        bmp: bool,
    ) -> bool {
        let mut typing = false;
        ui.horizontal_wrapped(|ui| {
            if ui.button("保存先フォルダを選ぶ…").clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                self.output = Some(path);
            }
            if let Some(path) = &self.output {
                ui.label(path.display().to_string());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.recipe.format, None, "元の形式");
            for format in Format::available(bmp) {
                ui.selectable_value(&mut self.recipe.format, Some(format), format.label());
            }
        });
        if self
            .recipe
            .format
            .is_some_and(|format| !format.enabled(bmp))
        {
            ui.label("BMP書き出しは機能設定でオフです。出力形式を選んでください。");
        }
        if encoding {
            match self.recipe.format {
                Some(format) => super::export_preview::encoding_controls(
                    ui,
                    format,
                    &mut self.recipe.quality,
                    &mut self.recipe.encoding,
                ),
                None => {
                    ui.collapsing("形式ごとの圧縮設定", |ui| {
                        for format in Format::available(bmp) {
                            super::export_preview::encoding_controls(
                                ui,
                                format,
                                &mut self.recipe.quality,
                                &mut self.recipe.encoding,
                            );
                        }
                    });
                }
            }
        }
        if naming {
            ui.horizontal(|ui| {
                ui.label("出力名");
                typing = ui
                    .add(egui::TextEdit::singleline(&mut self.recipe.pattern).char_limit(180))
                    .has_focus();
                ui.label("{name} 元の名前　{n} 連番");
            });
            ui.checkbox(&mut self.recipe.preserve_folders, "元のフォルダ階層を保つ");
            ui.horizontal_wrapped(|ui| {
                ui.label("同名ファイル");
                ui.selectable_value(&mut self.recipe.conflict, Conflict::Suffix, "連番を付ける");
                ui.selectable_value(&mut self.recipe.conflict, Conflict::Skip, "スキップ");
            });
        }
        if variants {
            if ui.small_button("縮小版を追加").clicked() {
                self.recipe.variants.push(1024);
            }
            let mut remove = None;
            for (index, edge) in self.recipe.variants.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label("縮小版の長辺");
                    ui.add(
                        egui::DragValue::new(edge)
                            .range(16..=crate::edits::MAX_EDGE)
                            .suffix(" px"),
                    );
                    if ui.small_button("取り除く").clicked() {
                        remove = Some(index);
                    }
                });
            }
            if let Some(index) = remove {
                self.recipe.variants.remove(index);
            }
        }
        if workers {
            ui.horizontal(|ui| {
                ui.label("同時に処理する枚数");
                ui.add(egui::DragValue::new(&mut self.recipe.workers).range(1..=4));
            });
        }
        if metadata {
            ui.label("出力に残す情報");
            super::metadata_editor::group_options(ui, &mut self.recipe.metadata.embedded);
            ui.checkbox(&mut self.recipe.metadata.sidecar, "関連XMPの情報を埋め込む")
                .on_hover_text("関連XMPの情報を出力画像に埋め込みます。同じ項目がある場合は関連XMPを優先します。");
            if let Some(message) = self
                .recipe
                .format
                .and_then(|format| self.recipe.metadata.validate_format(format).err())
            {
                ui.colored_label(accent_color(), message);
            }
        }
        typing
    }

    fn encoding_preview(
        &mut self,
        ui: &mut Ui,
        available: impl Fn(&Edit) -> bool,
        metadata: bool,
        features: (bool, bool, bool),
        bmp: bool,
        checkerboard: egui::TextureId,
    ) {
        let (encoding, color_depth, alpha) = features;
        let sample = self
            .sample_index
            .and_then(|index| self.sources.get(index))
            .or_else(|| self.sources.first());
        let recipe = crate::export::Recipe {
            format: self
                .recipe
                .format
                .or_else(|| sample.and_then(|sample| Format::existing(&sample.path)))
                .unwrap_or(Format::Jpeg),
            quality: if encoding {
                self.recipe.quality
            } else {
                Recipe::default().quality
            },
            encoding: self
                .recipe
                .encoding
                .enabled_options(encoding, color_depth, alpha),
            ..Default::default()
        };
        let source = sample.filter(|_| recipe.format.enabled(bmp)).map(|sample| {
            super::export_preview::ImageSource::Batch {
                path: sample.path.clone(),
                edits: self
                    .recipe
                    .edits
                    .iter()
                    .filter(|edit| available(edit))
                    .cloned()
                    .collect(),
                metadata: if metadata {
                    self.recipe.metadata
                } else {
                    Default::default()
                },
            }
        });
        self.export_preview.ui(ui, source, recipe, checkerboard);
    }

    fn update(&mut self, ctx: &Context) {
        if let Some(result) = self.folder_loading.as_ref().and_then(receive) {
            self.folder_loading = None;
            match result {
                Ok(inputs) => self.add(inputs),
                Err(error) => self.result = Some(Err(error)),
            }
        }
        if let Some(result) = self.preview_loading.as_ref().and_then(receive) {
            self.preview_loading = None;
            match result {
                Ok([before, after]) => {
                    self.before_after = Some([
                        ctx.load_texture("batch-before", before, egui::TextureOptions::LINEAR),
                        ctx.load_texture("batch-after", after, egui::TextureOptions::LINEAR),
                    ])
                }
                Err(error) => self.result = Some(Err(error)),
            }
        }
        if let Some(result) = self.job.as_ref().and_then(Job::result) {
            self.job = None;
            self.result = Some(result);
        }
    }

    fn clear_preview(&mut self) {
        self.before_after = None;
        self.preview_loading = None;
    }

    fn preview(&mut self, ctx: &Context, available: impl Fn(&Edit) -> bool) {
        let Some(input) = self.sample_index.and_then(|index| self.sources.get(index)) else {
            return;
        };
        let path = input.path.clone();
        let edits = self
            .recipe
            .edits
            .iter()
            .filter(|edit| available(edit))
            .cloned()
            .collect::<Vec<_>>();
        let (send, receive) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        self.preview_loading = Some(receive);
        self.before_after = None;
        std::thread::spawn(move || {
            let result = crate::edits::read(&path).and_then(|original| {
                let before = thumbnail(&original);
                let edited = edits.iter().try_fold(original, |image, edit| {
                    edit.apply(image).map_err(|error| error.to_string())
                })?;
                Ok([before, thumbnail(&edited)])
            });
            let _ = send.send(result);
            ctx.request_repaint();
        });
    }

    fn start(&mut self, ctx: &Context, recipe: Recipe, bmp: bool) {
        let Some(output) = self.output.clone() else {
            return;
        };
        let sources = self.sources.clone();
        self.result = None;
        self.job = Some(Job::start(ctx.clone(), move |proceed| {
            let report = batch_convert::save(&sources, &recipe, &output, bmp, proceed)?;
            let cancelled = if report.cancelled {
                "中止しました。"
            } else {
                ""
            };
            let mut summary = format!(
                "{cancelled}保存 {} 件　スキップ {} 件　失敗 {} 件",
                report.files, report.skipped, report.failed
            );
            if !report.issues.is_empty() {
                summary.push('\n');
                summary.push_str(&report.issues.join("\n"));
            }
            if report.failed > 0 {
                Err(summary)
            } else {
                Ok(summary)
            }
        }));
    }
}

fn receive<T>(job: &Receiver<Result<T, String>>) -> Option<Result<T, String>> {
    match job.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("一括変換の準備を完了できませんでした".into())),
    }
}

fn thumbnail(image: &image::RgbaImage) -> egui::ColorImage {
    let scale = (520.0 / image.width().max(image.height()) as f64).min(1.0);
    let pixels = image::imageops::thumbnail(
        image,
        (f64::from(image.width()) * scale).round().max(1.0) as u32,
        (f64::from(image.height()) * scale).round().max(1.0) as u32,
    );
    egui::ColorImage::from_rgba_unmultiplied(
        [pixels.width() as usize, pixels.height() as usize],
        pixels.as_raw(),
    )
}
