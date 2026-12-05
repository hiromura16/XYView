use super::contact_sheet::Job;
use super::*;
use crate::documents::{self, Format, Recipe};

enum Input {
    Create(Vec<PathBuf>),
    Extract(PathBuf),
}

pub(super) struct Panel {
    open: bool,
    input: Option<Input>,
    recipe: Recipe,
    all_pages: bool,
    first: u32,
    last: u32,
    extract_edge: u32,
    job: Option<Job>,
    result: Option<Result<String, String>>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            input: None,
            recipe: Recipe::default(),
            all_pages: true,
            first: 1,
            last: 1,
            extract_edge: 2400,
            job: None,
            result: None,
        }
    }
}

impl Browser {
    pub(super) fn document_menu_entries(&mut self, ui: &mut Ui) {
        if self.enabled(Feature::DocumentCreate)
            && ui
                .add_enabled(
                    !self.order.is_empty(),
                    egui::Button::new("複数ページのPDF・TIFF…"),
                )
                .clicked()
        {
            if self.document_creator.job.is_none() {
                let allow_raw =
                    self.enabled(Feature::RawFiles) && self.enabled(Feature::RawDisplay);
                self.document_creator.input = Some(Input::Create(self.creation_images(allow_raw)));
                self.document_creator.result = None;
            }
            self.document_creator.open = true;
            ui.close();
        }
        if self.enabled(Feature::DocumentExtract) && ui.button("ページを抽出…").clicked() {
            if self.document_creator.job.is_some() {
                self.document_creator.open = true;
            } else {
                let mut picker =
                    rfd::FileDialog::new().add_filter("PDF・TIFF", &["pdf", "tiff", "tif"]);
                if let Some(folder) = &self.folder {
                    picker = picker.set_directory(folder);
                }
                if let Some(path) = picker.pick_file() {
                    self.document_creator.input = Some(Input::Extract(path));
                    self.document_creator.result = None;
                    self.document_creator.open = true;
                }
            }
            ui.close();
        }
    }

    pub(super) fn document_creator_ui(&mut self, ctx: &Context) {
        let feature = match self.document_creator.input {
            Some(Input::Create(_)) => Feature::DocumentCreate,
            Some(Input::Extract(_)) => Feature::DocumentExtract,
            None => return,
        };
        let enabled = self.enabled(feature);
        let panel = &mut self.document_creator;
        if let Some(result) = panel.job.as_ref().and_then(Job::result) {
            panel.job = None;
            panel.result = Some(result);
        }
        if !panel.open {
            return;
        }
        let Some(input) = &panel.input else { return };
        let title = match input {
            Input::Create(_) => "複数ページのPDF・TIFFを作成",
            Input::Extract(_) => "ページを抽出",
        };
        let mut save = false;
        let mut help = false;
        let mut open = true;
        egui::Window::new(title)
            .open(&mut open)
            .default_width(420.0)
            .show(ctx, |ui| {
                if let Some(job) = &panel.job {
                    let count = match input {
                        Input::Create(paths) => Some(paths.len()),
                        Input::Extract(_) if !panel.all_pages => {
                            Some((panel.last - panel.first + 1) as usize)
                        }
                        Input::Extract(_) => None,
                    };
                    job.progress(ui, count);
                } else if enabled {
                    let (valid, button) = match input {
                        Input::Create(paths) => {
                            ui.label(format!(
                                "静止画 {} 枚を一覧の順で1枚ずつページにします",
                                paths.len()
                            ));
                            let valid = (1..=documents::MAX_PAGES).contains(&paths.len());
                            if !valid {
                                ui.colored_label(
                                    accent_color(),
                                    "対象の静止画を1〜1,000枚にしてください",
                                );
                            }
                            ui.horizontal(|ui| {
                                for format in [Format::Pdf, Format::Tiff] {
                                    ui.selectable_value(
                                        &mut panel.recipe.format,
                                        format,
                                        format.label(),
                                    );
                                }
                            });
                            if panel.recipe.format == Format::Pdf {
                                ui.label("A4に余白を付けて配置します。縦・横は画像に合わせます。");
                                ui.horizontal(|ui| {
                                    ui.label("画像のJPEG画質");
                                    ui.add(egui::Slider::new(
                                        &mut panel.recipe.jpeg_quality,
                                        35..=100,
                                    ));
                                });
                            }
                            edge(ui, &mut panel.recipe.edge);
                            (valid, "新しいファイルに保存…")
                        }
                        Input::Extract(path) => {
                            ui.add(
                                egui::Label::new(
                                    path.file_name().unwrap_or_default().to_string_lossy(),
                                )
                                .truncate(),
                            )
                            .on_hover_text(path.display().to_string());
                            ui.checkbox(&mut panel.all_pages, "全ページ");
                            if !panel.all_pages {
                                ui.horizontal(|ui| {
                                    ui.label("最初のページ");
                                    ui.add(
                                        egui::DragValue::new(&mut panel.first).range(1..=u32::MAX),
                                    );
                                    ui.label("最後のページ");
                                    ui.add(
                                        egui::DragValue::new(&mut panel.last)
                                            .range(panel.first..=u32::MAX),
                                    );
                                    panel.last = panel.last.max(panel.first);
                                });
                            }
                            edge(ui, &mut panel.extract_edge);
                            (
                                panel.all_pages
                                    || ((panel.last - panel.first) as usize) < documents::MAX_PAGES,
                                "PNGを保存するフォルダを選ぶ…",
                            )
                        }
                    };
                    ui.horizontal(|ui| {
                        save = ui.add_enabled(valid, egui::Button::new(button)).clicked();
                        help = ui.small_button("ヘルプ").clicked();
                    });
                }
                if let Some(result) = &panel.result {
                    match result {
                        Ok(message) => {
                            ui.label(message);
                        }
                        Err(error) => {
                            ui.colored_label(accent_color(), error);
                        }
                    }
                }
            });
        panel.open = open;
        if save {
            let dialog = rfd::FileDialog::new();
            match input {
                Input::Create(paths) => {
                    let recipe = panel.recipe;
                    let extension = recipe.format.suffix();
                    let dialog = dialog
                        .add_filter(recipe.format.label(), &[extension])
                        .set_file_name(format!("写真一覧.{extension}"));
                    if let Some(target) = dialog.save_file() {
                        let target = target.with_extension(extension);
                        let inputs = paths.clone();
                        panel.result = None;
                        panel.job = Some(Job::start(ctx.clone(), move |proceed| {
                            documents::create(recipe, &inputs, &target, proceed)
                                .map(|()| format!("保存しました  {}", target.display()))
                                .map_err(|error| error.to_string())
                        }));
                    }
                }
                Input::Extract(path) => {
                    let dialog = if let Some(parent) = path.parent() {
                        dialog.set_directory(parent)
                    } else {
                        dialog
                    };
                    if let Some(folder) = dialog.pick_folder() {
                        let source = path.clone();
                        let (first, last) = if panel.all_pages {
                            (1, None)
                        } else {
                            (panel.first, Some(panel.last))
                        };
                        let edge = panel.extract_edge;
                        panel.result = None;
                        panel.job = Some(Job::start(ctx.clone(), move |proceed| {
                            documents::extract(&source, &folder, first, last, edge, proceed)
                                .map(|count| {
                                    format!("{count}枚を保存しました  {}", folder.display())
                                })
                                .map_err(|error| error.to_string())
                        }));
                    }
                }
            }
        }
        if help {
            self.open_help_topic(feature.label());
        }
    }
}

fn edge(ui: &mut Ui, size: &mut u32) {
    ui.horizontal(|ui| {
        ui.label("長辺のピクセル数");
        ui.add(
            egui::DragValue::new(size)
                .range(256..=documents::MAX_EDGE)
                .suffix(" px"),
        );
    });
}
