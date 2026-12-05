use super::*;
use crate::sheet::{self, Layout, Recipe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    inputs: Vec<PathBuf>,
    recipe: Recipe,
    job: Option<Job>,
    result: Option<Result<String, String>>,
}

#[derive(Default)]
struct State {
    cancelled: AtomicBool,
    done: AtomicUsize,
}

pub(super) struct Job {
    state: Arc<State>,
    result: Receiver<Result<String, String>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.state.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Job {
    pub(super) fn start(
        ctx: Context,
        run: impl FnOnce(&mut (dyn FnMut(usize) -> bool + Send)) -> Result<String, String>
        + Send
        + 'static,
    ) -> Self {
        let state = Arc::new(State::default());
        let worker = Arc::clone(&state);
        let (send, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let saved = run(&mut |done| {
                if worker.done.swap(done, Ordering::Relaxed) != done {
                    ctx.request_repaint();
                }
                !worker.cancelled.load(Ordering::Relaxed)
            });
            let _ = send.send(saved);
            ctx.request_repaint();
        });
        Self { state, result }
    }

    pub(super) fn result(&self) -> Option<Result<String, String>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => Some(Err("画像の作成処理が終了しました".into())),
            Err(TryRecvError::Empty) => None,
        }
    }

    pub(super) fn progress(&self, ui: &mut Ui, count: Option<usize>) {
        let done = self.state.done.load(Ordering::Relaxed);
        if let Some(count) = count {
            ui.add(
                egui::ProgressBar::new(done as f32 / count.max(1) as f32).text(if done == count {
                    "保存中…".into()
                } else {
                    format!("{done} / {count} 枚")
                }),
            );
        } else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("{done} 枚を処理しました"));
            });
        }
        let cancelling = self.state.cancelled.load(Ordering::Relaxed);
        if ui
            .add_enabled(
                !cancelling,
                egui::Button::new(if cancelling { "中止中…" } else { "中止" }),
            )
            .clicked()
        {
            self.state.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

impl Browser {
    pub(super) fn creation_images(&self, allow_raw: bool) -> Vec<PathBuf> {
        self.order
            .iter()
            .copied()
            .filter(|index| self.selected.is_empty() || self.selected.contains(index))
            .filter(|&index| {
                self.photos[index].is_still() && (allow_raw || !self.photos[index].raw)
            })
            .map(|index| self.photos[index].path.to_path_buf())
            .collect()
    }

    pub(super) fn creation_menu(&mut self, ui: &mut Ui) {
        let options = [
            (Feature::ContactSheet, Layout::Contact, "コンタクトシート"),
            (Feature::ImageStrip, Layout::Horizontal, "画像ストリップ"),
            (Feature::ImageMosaic, Layout::Mosaic, "モザイク"),
        ];
        if !options.iter().any(|&(feature, _, _)| self.enabled(feature))
            && !self.enabled(Feature::DocumentCreate)
            && !self.enabled(Feature::DocumentExtract)
            && !self.enabled(Feature::VideoFrameExtract)
            && !self.enabled(Feature::PhotoPrint)
            && !self.enabled(Feature::BatchConvert)
            && !self.enabled(Feature::EditClipboard)
        {
            return;
        }
        ui.menu_button("作成", |ui| {
            if self.enabled(Feature::EditClipboard)
                && self.enabled(Feature::ImageEditor)
                && ui.button("クリップボードから画像を作る").clicked()
            {
                self.new_from_image_clipboard(ui.ctx());
                ui.close();
            }
            for (feature, layout, name) in options {
                if self.enabled(feature)
                    && ui
                        .add_enabled(!self.order.is_empty(), egui::Button::new(name))
                        .clicked()
                {
                    ui.close();
                    if self.contact_sheet.job.is_none() {
                        let allow_raw =
                            self.enabled(Feature::RawFiles) && self.enabled(Feature::RawThumbnails);
                        self.contact_sheet.inputs = self.creation_images(allow_raw);
                        self.contact_sheet.recipe.layout = layout;
                        self.contact_sheet.result = None;
                    }
                    self.contact_sheet.open = true;
                }
            }
            self.document_menu_entries(ui);
            self.video_frame_menu(ui);
            self.print_command(ui, None);
            self.batch_convert_entry(ui);
        });
    }

    pub(super) fn contact_sheet_ui(&mut self, ctx: &Context) {
        if let Some(result) = self.contact_sheet.job.as_ref().and_then(Job::result) {
            self.contact_sheet.job = None;
            self.contact_sheet.result = Some(result);
        }
        if !self.contact_sheet.open {
            return;
        }
        let feature = match self.contact_sheet.recipe.layout {
            Layout::Contact => Feature::ContactSheet,
            Layout::Horizontal | Layout::Vertical => Feature::ImageStrip,
            Layout::Mosaic => Feature::ImageMosaic,
        };
        let allow_recipe = self.enabled(feature);
        let labels = self.enabled(Feature::SheetLabels);
        let mut open = true;
        let mut help = false;
        let mut save = false;
        let panel = &mut self.contact_sheet;
        let count = panel.inputs.len();
        egui::Window::new(panel.recipe.layout.label())
            .id(egui::Id::unique("contact-sheet-window"))
            .open(&mut open)
            .default_width(400.0)
            .show(ctx, |ui| {
                ui.label(format!("静止画 {count} 枚を一覧の順で配置します"));
                if let Some(job) = &panel.job {
                    job.progress(ui, Some(count));
                } else if allow_recipe {
                    let recipe = &mut panel.recipe;
                    if matches!(recipe.layout, Layout::Horizontal | Layout::Vertical) {
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut recipe.layout, Layout::Horizontal, "横一列");
                            ui.selectable_value(&mut recipe.layout, Layout::Vertical, "縦一列");
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.label("列数");
                            ui.add(egui::DragValue::new(&mut recipe.columns).range(1..=128));
                        });
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label("セルの幅・高さ");
                        ui.add(
                            egui::DragValue::new(&mut recipe.width)
                                .range(64..=2048)
                                .suffix(" px"),
                        );
                        ui.label("×");
                        ui.add(
                            egui::DragValue::new(&mut recipe.height)
                                .range(64..=2048)
                                .suffix(" px"),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("間隔と外側の余白");
                        ui.add(
                            egui::DragValue::new(&mut recipe.gap)
                                .range(0..=100)
                                .suffix(" px"),
                        );
                        ui.label("背景色");
                        ui.color_edit_button_srgb(&mut recipe.background);
                    });
                    if labels {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut recipe.names, "ファイル名");
                            ui.add_enabled(
                                recipe.names,
                                egui::DragValue::new(&mut recipe.font_size)
                                    .range(9..=48)
                                    .prefix("文字 ")
                                    .suffix(" px"),
                            );
                        });
                    }
                    let geometry = Recipe {
                        names: labels && recipe.names,
                        ..*recipe
                    }
                    .geometry(count);
                    match &geometry {
                        Ok(size) => {
                            ui.label(format!("出力寸法 {} × {} px", size.width, size.height));
                        }
                        Err(error) => {
                            ui.colored_label(accent_color(), *error);
                        }
                    }
                    ui.horizontal(|ui| {
                        save = ui
                            .add_enabled(geometry.is_ok(), egui::Button::new("新しいPNGに保存…"))
                            .clicked();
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
        if save
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("PNG画像", &["png"])
                .set_file_name("XYView.png")
                .save_file()
        {
            let path = path.with_extension("png");
            let recipe = Recipe {
                names: labels && panel.recipe.names,
                ..panel.recipe
            };
            let inputs = panel.inputs.clone();
            panel.result = None;
            panel.job = Some(Job::start(ctx.clone(), move |proceed| {
                sheet::save(recipe, &inputs, &path, proceed)
                    .map(|()| format!("保存しました  {}", path.display()))
            }));
        }
        if help {
            self.open_help_topic(feature.label());
        }
    }
}
