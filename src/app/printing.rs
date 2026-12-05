use super::contact_sheet::Job;
use super::*;
use crate::printer::{self, Options};

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    paths: Vec<PathBuf>,
    options: Options,
    job: Option<Job>,
    result: Option<Result<String, String>>,
}

impl Browser {
    pub(super) fn print_command(&mut self, ui: &mut Ui, image: Option<usize>) {
        if !self.enabled(Feature::PhotoPrint)
            || image.is_some_and(|index| self.document_page(index).is_some())
            || !ui
                .add_enabled(
                    image.is_some() || !self.selected.is_empty(),
                    egui::Button::new("写真を印刷…"),
                )
                .clicked()
        {
            return;
        }
        ui.close();
        self.open_printing(image);
    }

    pub(super) fn open_printing(&mut self, image: Option<usize>) {
        if image.is_some_and(|index| self.document_page(index).is_some()) {
            return;
        }
        if self.printing.job.is_none() {
            let paths = if let Some(index) = image {
                vec![self.photos[index].path.to_path_buf()]
            } else {
                self.creation_images(self.enabled(Feature::RawDisplay))
            };
            self.printing.paths = paths;
            self.printing.result = None;
        }
        self.printing.open = true;
    }

    pub(super) fn printing_ui(&mut self, ctx: &Context) {
        let enabled = self.enabled(Feature::PhotoPrint);
        let panel = &mut self.printing;
        if let Some(result) = panel.job.as_ref().and_then(Job::result) {
            panel.job = None;
            panel.result = Some(result);
        }
        if !panel.open {
            return;
        }
        let mut start = false;
        let mut help = false;
        let mut open = true;
        egui::Window::new("写真を印刷")
            .open(&mut open)
            .default_width(420.0)
            .show(ctx, |ui| {
                let count = panel.paths.len();
                ui.label(format!("静止画 {count} 枚を1ページに1枚ずつ配置します"));
                if let Some(job) = &panel.job {
                    job.progress(ui, Some(count));
                } else if enabled {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("四辺の余白");
                        ui.add(
                            egui::DragValue::new(&mut panel.options.margin_mm)
                                .range(0.0..=100.0)
                                .speed(0.25)
                                .suffix(" mm"),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut panel.options.fill, false, "写真全体を収める");
                        ui.selectable_value(&mut panel.options.fill, true, "余白まで埋める");
                    });
                    ui.checkbox(&mut panel.options.grayscale, "グレースケール");
                    ui.horizontal(|ui| {
                        start = ui
                            .add_enabled(count > 0, egui::Button::new("プリンターと用紙を選ぶ…"))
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
        if start {
            match printer::select(self.slideshow_window.hwnd().unwrap_or_default()) {
                Ok(Some(printer)) => {
                    let options = panel.options;
                    let paths = panel.paths.clone();
                    panel.result = None;
                    panel.job = Some(Job::start(ctx.clone(), move |proceed| {
                        printer::print(printer, options, &paths, proceed)
                            .map(|()| format!("{}ページをプリンターに送信しました", paths.len()))
                    }));
                }
                Ok(None) => {}
                Err(error) => panel.result = Some(Err(error)),
            }
        }
        if help {
            self.open_help_topic(Feature::PhotoPrint.label());
        }
    }
}
