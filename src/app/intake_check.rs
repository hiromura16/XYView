use super::*;
use crate::intake_check::{ImportReference, Issue, Job, Options, Reference, Report};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Compare {
    #[default]
    NoSource,
    Folder,
    LastImport,
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    folder: Option<PathBuf>,
    source: Option<PathBuf>,
    compare: Compare,
    recursive: bool,
    job: Option<Job>,
    report: Option<Report>,
    issue: Issue,
    status: Option<String>,
    pub(super) last_import: Option<Arc<ImportReference>>,
}

impl Panel {
    fn start(&mut self, ctx: &Context) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let reference = match self.compare {
            Compare::NoSource => Reference::None,
            Compare::Folder => {
                let Some(source) = self.source.clone() else {
                    return;
                };
                Reference::Folder(source)
            }
            Compare::LastImport => {
                let Some(import) = &self.last_import else {
                    return;
                };
                Reference::Import(Arc::clone(import))
            }
        };
        self.report = None;
        self.status = None;
        match Job::start(
            Options {
                folder,
                recursive: self.recursive,
                reference,
            },
            ctx,
        ) {
            Ok(job) => self.job = Some(job),
            Err(error) => self.status = Some(format!("検査を開始できません ({error})")),
        }
    }
}

impl Browser {
    pub(super) fn open_intake_check(&mut self) {
        let panel = &mut self.intake_check;
        if panel.folder.is_none() {
            panel.folder = self.folder.clone();
            panel.recursive = true;
        }
        panel.open = true;
    }

    pub(super) fn intake_check_updates(&mut self, ctx: &Context) {
        if self.intake_check.job.is_none() {
            return;
        }
        let enabled = self.enabled(Feature::IntakeCheck);
        let panel = &mut self.intake_check;
        let Some(job) = &panel.job else { return };
        if !enabled {
            job.cancel();
        }
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(std::io::Error::other("検査を完了できませんでした"))
            }
        };
        let cancelled = job.cancelled();
        panel.job = None;
        match result {
            Ok(report) if !cancelled => {
                panel.issue = Issue::ALL
                    .into_iter()
                    .find(|&issue| !report.findings(issue).is_empty())
                    .unwrap_or_default();
                panel.report = Some(report);
            }
            _ if cancelled => panel.status = Some("検査を中止しました".to_owned()),
            Err(error) => panel.status = Some(format!("検査を完了できません ({error})")),
            Ok(_) => {}
        }
        ctx.request_repaint();
    }

    pub(super) fn intake_check_ui(&mut self, ctx: &Context) {
        if !self.enabled(Feature::IntakeCheck) || !self.intake_check.open {
            return;
        }
        let panel = &mut self.intake_check;
        let mut open = true;
        let mut help = false;
        let mut reveal = None;
        let width = (ctx.content_rect().width() - 34.0).clamp(250.0, 800.0);
        let position = ctx.content_rect().center() - vec2(width * 0.5, 222.0);
        egui::Window::new("取り込み後の検査")
            .open(&mut open)
            .default_width(width)
            .default_pos(position)
            .max_width(width)
            .collapsible(false)
            .show(ctx, |ui| {
                let running = panel.job.is_some();
                if ui
                    .add_enabled_ui(!running, |ui| scan_options(ui, panel))
                    .inner
                {
                    panel.report = None;
                    panel.status = None;
                }
                ui.horizontal_wrapped(|ui| {
                    if let Some(job) = &panel.job {
                        ui.spinner();
                        if job.cancelled() {
                            ui.label("中止しています…");
                        } else {
                            ui.label(format!("検査中 · {} 件を処理", job.checked()));
                            if ui.button("中止").clicked() {
                                job.cancel();
                            }
                        }
                        ctx.request_repaint_after(Duration::from_millis(150));
                    } else {
                        let ready = panel.folder.is_some()
                            && (panel.compare != Compare::Folder || panel.source.is_some());
                        if ui
                            .add_enabled(ready, egui::Button::new("検査を開始"))
                            .clicked()
                        {
                            panel.start(ctx);
                        }
                    }
                    help = ui.button("ヘルプ").clicked();
                });
                if let Some(status) = &panel.status {
                    ui.label(RichText::new(status).color(accent_color()));
                }
                if let Some(report) = &panel.report {
                    ui.separator();
                    reveal = display_report(ui, report, &mut panel.issue, panel.folder.as_deref());
                }
            });
        panel.open = open;
        if !open && let Some(job) = &panel.job {
            job.cancel();
        }
        if help {
            self.open_help_topic(Feature::IntakeCheck.label());
        }
        if let Some(path) = reveal {
            let folder = self.intake_check.folder.as_deref();
            let directory = if path.is_dir() {
                &path
            } else {
                folder.unwrap_or(&path)
            };
            self.intake_check.open = false;
            self.open(directory.to_owned(), ctx);
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_intake_check(&mut self, ctx: &Context) {
        let Some(source) = crate::qa::intake_check() else {
            return;
        };
        if self.probe.is_none() || self.changes.is_some() || self.folder.is_none() {
            return;
        }
        if !self.intake_check.open {
            self.open_intake_check();
            self.intake_check.source = Some(source);
            self.intake_check.compare = Compare::Folder;
            self.intake_check.start(ctx);
        }
        if let Some(report) = &self.intake_check.report
            && let Some(probe) = &mut self.probe
        {
            probe.capture_intake_check(ctx, report);
        }
    }
}

fn scan_options(ui: &mut Ui, panel: &mut Panel) -> bool {
    let mut changed = folder_picker(ui, "検査するフォルダ…", &mut panel.folder);
    changed |= ui
        .checkbox(&mut panel.recursive, "サブフォルダも検査")
        .changed();
    ui.horizontal_wrapped(|ui| {
        ui.label("コピーの照合");
        changed |= ui
            .selectable_value(&mut panel.compare, Compare::NoSource, "なし")
            .changed();
        changed |= ui
            .selectable_value(&mut panel.compare, Compare::Folder, "元のフォルダを指定")
            .changed();
        if let Some(import) = &panel.last_import
            && ui
                .selectable_value(&mut panel.compare, Compare::LastImport, "直前の取り込み")
                .changed()
        {
            panel.folder = Some(import.root.clone());
            panel.recursive = true;
            changed = true;
        }
    });
    if panel.compare == Compare::Folder {
        changed |= folder_picker(ui, "元のフォルダ…", &mut panel.source);
        ui.weak("元のフォルダを基準に、同じ相対パスのファイルを内容まで照合します。");
    }
    if panel.compare == Compare::LastImport
        && changed
        && let Some(import) = &panel.last_import
    {
        if panel.folder.as_ref() != Some(&import.root) {
            panel.compare = Compare::NoSource;
        }
    }
    changed
}

fn folder_picker(ui: &mut Ui, label: &str, folder: &mut Option<PathBuf>) -> bool {
    ui.horizontal(|ui| {
        let mut changed = false;
        if ui.button(label).clicked() {
            let mut dialog = rfd::FileDialog::new().set_title(label);
            if let Some(path) = folder.as_ref() {
                dialog = dialog.set_directory(path);
            }
            if let Some(selected) = dialog.pick_folder() {
                *folder = Some(selected);
                changed = true;
            }
        }
        let label = folder
            .as_deref()
            .map_or_else(|| "未選択".into(), |path| path.display().to_string());
        ui.add(egui::Label::new(&label).truncate())
            .on_hover_text(&label);
        changed
    })
    .inner
}

fn display_report(
    ui: &mut Ui,
    report: &Report,
    selected: &mut Issue,
    folder: Option<&Path>,
) -> Option<PathBuf> {
    ui.label(format!(
        "{} 件を検査 · {} 件を元ファイルと照合",
        report.inspected, report.compared
    ));
    if report.no_metadata_tool {
        ui.label(
            RichText::new("ExifToolが見つからないため、撮影日時は未確認です").color(accent_color()),
        );
    }
    ui.horizontal_wrapped(|ui| {
        for issue in Issue::ALL {
            let count = report.findings(issue).len();
            ui.selectable_value(selected, issue, format!("{} {}", issue.label(), count));
        }
    });
    let findings = report.findings(*selected);
    if findings.is_empty() {
        ui.weak("この分類の指摘はありません。");
        return None;
    }
    let mut reveal = None;
    let height = (ui.ctx().content_rect().height() * 0.49).clamp(125.0, 425.0);
    let row_height = 44.0;
    let content_height = findings.len() as f32 * (row_height + ui.spacing().item_spacing.y);
    egui::ScrollArea::vertical()
        .id_salt(("intake-results", *selected as usize))
        .max_height(height)
        .min_scrolled_height(content_height.min(height))
        .auto_shrink([false, true])
        .show_rows(ui, row_height, findings.len(), |ui, rows| {
            for index in rows {
                let finding = &findings[index];
                let path = &finding.path;
                ui.push_id(index, |ui| {
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), row_height),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            if ui.small_button("場所を開く").clicked() {
                                reveal = path
                                    .parent()
                                    .map(Path::to_owned)
                                    .or_else(|| folder.map(Path::to_owned));
                            }
                            if ui.small_button("パスをコピー").clicked() {
                                ui.ctx().copy_text(path.display().to_string());
                            }
                            ui.vertical(|ui| {
                                let relative = folder
                                    .and_then(|folder| path.strip_prefix(folder).ok())
                                    .unwrap_or(path);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(relative.display().to_string()).strong(),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(path.display().to_string());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&finding.detail).color(muted_text()),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&finding.detail);
                            });
                        },
                    );
                });
            }
        });
    reveal
}
