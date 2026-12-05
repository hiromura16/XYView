use super::contact_sheet::Job;
use super::*;
use crate::video_frames::{self, Range};

pub(super) struct Panel {
    path: Option<PathBuf>,
    open: bool,
    range: Range,
    edge: u32,
    columns: u32,
    sheet: bool,
    job: Option<Job>,
    result: Option<Result<String, String>>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            path: None,
            open: false,
            range: Range::default(),
            edge: 320,
            columns: 4,
            sheet: false,
            job: None,
            result: None,
        }
    }
}

impl Browser {
    pub(super) fn video_frame_menu(&mut self, ui: &mut Ui) {
        if !self.enabled(Feature::VideoFrameExtract)
            || !ui.button("動画のフレームを取り出す…").clicked()
        {
            return;
        }
        ui.close();
        if self.video_frames.job.is_some() {
            self.video_frames.open = true;
            return;
        }
        let chosen = if self.selected.len() == 1 {
            self.selected
                .iter()
                .next()
                .copied()
                .filter(|&index| self.photos[index].video)
                .map(|index| self.photos[index].path.to_path_buf())
        } else {
            None
        };
        let file = chosen.or_else(|| {
            let mut picker = rfd::FileDialog::new().add_filter(
                "動画",
                &[
                    "mp4", "m4v", "mov", "avi", "mkv", "webm", "wmv", "mts", "m2ts", "mpg", "mpeg",
                    "ts", "flv",
                ],
            );
            if let Some(folder) = &self.folder {
                picker = picker.set_directory(folder);
            }
            picker.pick_file()
        });
        if let Some(path) = file {
            self.video_frames.path = Some(path);
            self.video_frames.open = true;
            self.video_frames.result = None;
        }
    }

    pub(super) fn video_frame_dialog(&mut self, ctx: &Context) {
        let enabled = self.enabled(Feature::VideoFrameExtract);
        let allow_sheet = self.enabled(Feature::VideoFrameSheet);
        let panel = &mut self.video_frames;
        if let Some(result) = panel.job.as_ref().and_then(Job::result) {
            panel.job = None;
            panel.result = Some(result);
        }
        let Some(source) = panel.path.as_ref().filter(|_| panel.open) else {
            return;
        };
        let mut save = false;
        let mut help = false;
        let mut open = true;
        egui::Window::new("動画のフレームを取り出す")
            .open(&mut open)
            .default_width(425.0)
            .show(ctx, |ui| {
                ui.add(
                    egui::Label::new(source.file_name().unwrap_or_default().to_string_lossy())
                        .truncate(),
                )
                .on_hover_text(source.display().to_string());
                if let Some(job) = &panel.job {
                    job.progress(ui, panel.range.times().ok().map(|times| times.len()));
                } else if enabled {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut panel.range.batch, false, "1枚");
                        ui.selectable_value(&mut panel.range.batch, true, "等間隔");
                    });
                    ui.horizontal_wrapped(|ui| {
                        seconds(
                            ui,
                            &mut panel.range.start,
                            if panel.range.batch {
                                "開始"
                            } else {
                                "時刻"
                            },
                            0.0,
                        );
                        if panel.range.batch {
                            seconds(ui, &mut panel.range.end, "終了", 0.0);
                            seconds(ui, &mut panel.range.interval, "間隔", 0.05);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("長辺の上限");
                        ui.add(
                            egui::DragValue::new(&mut panel.edge)
                                .range(64..=4096)
                                .suffix(" px"),
                        );
                        if allow_sheet && panel.range.batch {
                            ui.checkbox(&mut panel.sheet, "コンタクトシート");
                            if panel.sheet {
                                ui.add(
                                    egui::DragValue::new(&mut panel.columns)
                                        .range(1..=32)
                                        .suffix(" 列"),
                                );
                            }
                        }
                    });
                    let contact = panel.sheet && allow_sheet && panel.range.batch;
                    let times = panel.range.times();
                    let safe_size = times
                        .as_ref()
                        .map(|times| {
                            if contact {
                                crate::sheet::Recipe {
                                    columns: panel.columns,
                                    width: panel.edge,
                                    height: panel.edge * 3 / 4,
                                    ..Default::default()
                                }
                                .geometry(times.len())
                                .map(|_| times.len())
                            } else {
                                Ok(times.len())
                            }
                        })
                        .unwrap_or_else(|error| Err(*error));
                    let ready = match safe_size {
                        Ok(count) => {
                            ui.label(format!("{count} 枚を取り出します"));
                            true
                        }
                        Err(error) => {
                            ui.colored_label(accent_color(), error);
                            false
                        }
                    };
                    ui.horizontal(|ui| {
                        let label = if contact {
                            "新しいPNGに保存…"
                        } else {
                            "PNGを保存するフォルダを選ぶ…"
                        };
                        save = ui.add_enabled(ready, egui::Button::new(label)).clicked();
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
        if save && let Ok(times) = panel.range.times() {
            let contact = panel.sheet && allow_sheet && panel.range.batch;
            let mut picker = rfd::FileDialog::new();
            if let Some(parent) = source.parent() {
                picker = picker.set_directory(parent);
            }
            let target = if contact {
                picker
                    .add_filter("PNG画像", &["png"])
                    .set_file_name("動画のフレーム.png")
                    .save_file()
                    .map(|path| path.with_extension("png"))
            } else {
                picker.pick_folder()
            };
            if let Some(target) = target {
                let source = source.clone();
                let (edge, columns) = (panel.edge, panel.columns);
                panel.result = None;
                panel.job = Some(Job::start(ctx.clone(), move |proceed| {
                    video_frames::save(&source, &times, edge, &target, contact, columns, proceed)
                        .map(|count| format!("{count}枚を保存しました  {}", target.display()))
                }));
            }
        }
        if help {
            self.open_help_topic(Feature::VideoFrameExtract.label());
        }
    }
}

fn seconds(ui: &mut Ui, value: &mut f64, label: &str, minimum: f64) {
    ui.label(label);
    ui.add(
        egui::DragValue::new(value)
            .range(minimum..=86_400.0)
            .speed(0.1)
            .max_decimals(3)
            .suffix(" 秒"),
    );
}
