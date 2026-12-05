use super::*;
use crate::settings::XMP_SETTINGS;
use crate::xmp_sync::{
    self, Change, Destination, Direction, Options, Report, Sample, Source, Values,
};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Scope {
    Selected,
    #[default]
    Listing,
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    writing: bool,
    scope: Scope,
    worker: Option<Worker>,
    report: Option<Report>,
    checked_options: Option<Options>,
    folder: u64,
    automatic: bool,
    auto_started: Option<u64>,
    auto_at: Option<(u64, Instant)>,
    auto_samples: Vec<Sample>,
    auto_position: usize,
    applying: Option<Import>,
    outcome: Option<Outcome>,
    show_ready: bool,
}

struct Worker {
    result: Receiver<std::io::Result<Work>>,
    cancel: Arc<AtomicBool>,
}

impl Worker {
    fn start(
        ctx: &Context,
        work: impl FnOnce(&dyn Fn() -> bool) -> std::io::Result<Work> + Send + 'static,
    ) -> std::io::Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let ctx = ctx.clone();
        let (send, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("xyview-xmp-sync".to_owned())
            .spawn(move || {
                #[cfg(windows)]
                {
                    use windows::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
                    };
                    let _ = unsafe {
                        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN)
                    };
                }
                let _ = send.send(work(&|| !flag.load(Relaxed)));
                ctx.request_repaint();
            })?;
        Ok(Self { result, cancel })
    }

    fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

enum Work {
    Preview(Report),
    Written(Outcome),
}

struct Import {
    rows: std::vec::IntoIter<xmp_sync::Row>,
    outcome: Outcome,
}

#[derive(Default)]
struct Outcome {
    done: usize,
    issues: Vec<(Arc<Path>, String)>,
    stopped: bool,
    failure: Option<String>,
}

impl Outcome {
    fn issue(&mut self, path: &Arc<Path>, issue: String) {
        self.issues.push((Arc::clone(path), issue));
    }
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_xmp_sync(&mut self, ctx: &Context) {
        let Some(mode) = crate::qa::xmp_sync() else {
            return;
        };
        if self.probe.is_none() || self.changes.is_some() || self.order.is_empty() {
            return;
        }
        if mode == "auto" {
            if let Some(outcome) = &self.xmp_sync.outcome
                && self.write_marks_at.is_none()
            {
                let done = outcome.done;
                let warnings = outcome.issues.len();
                self.open_xmp_sync();
                if let Some(probe) = &mut self.probe {
                    probe.capture_xmp_sync(ctx, done, warnings);
                }
            }
            return;
        }
        if !self.xmp_sync.open {
            self.open_xmp_sync();
            self.xmp_sync.writing = mode == "export";
            self.start_xmp_preview(ctx);
        }
        if let Some(report) = &self.xmp_sync.report
            && let Some(probe) = &mut self.probe
        {
            probe.capture_xmp_sync(ctx, report.ready, report.warnings);
        }
    }

    pub(super) fn open_xmp_sync(&mut self) {
        if self.xmp_sync.worker.is_none() && self.xmp_sync.report.is_none() {
            self.xmp_sync.scope = if self.selected.is_empty() {
                Scope::Listing
            } else {
                Scope::Selected
            };
        }
        self.xmp_sync.open = true;
    }

    pub(super) fn xmp_sync_preferences(&mut self, ui: &mut Ui) {
        if !self.enabled(Feature::CatalogXmpExchange) {
            return;
        }
        let auto = self.enabled(Feature::CatalogXmpAutoImport);
        let options = &mut self.settings.xmp_sync;
        let mut changed = source_picker(ui, &mut options.source)
            | destination_picker(ui, &mut options.destination);
        ui.horizontal_wrapped(|ui| {
            changed |= ui.checkbox(&mut options.rating, "星の評価").changed();
            changed |= ui.checkbox(&mut options.label, "色ラベル").changed();
            changed |= ui.checkbox(&mut options.categories, "カテゴリ").changed();
        });
        if options.categories {
            changed |= ui
                .checkbox(
                    &mut options.read_flat,
                    "階層がない写真から通常のキーワードを取り込む",
                )
                .changed();
            changed |= ui
                .checkbox(
                    &mut options.write_flat,
                    "カテゴリの末尾の名前も通常のキーワードに書き出す",
                )
                .changed();
            changed |= ui
                .checkbox(
                    &mut options.merge_categories,
                    "読み込み時はカタログのカテゴリに追加する",
                )
                .changed();
        }
        changed |= ui
            .checkbox(
                &mut options.clear_missing,
                "XMPに項目がない写真はカタログの値を解除する",
            )
            .changed();
        if auto {
            changed |= ui
                .checkbox(
                    &mut options.auto_import,
                    "フォルダを開いたあとに自動で取り込む",
                )
                .changed();
        }
        if options.label {
            ui.collapsing("外部アプリで使う色ラベル名", |ui| {
                for (index, label) in options.labels.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(crate::settings::LABEL_NAMES[index + 1]);
                        let response = ui.text_edit_singleline(label);
                        self.keyboard_editing |= response.has_focus();
                        changed |= response.changed();
                    });
                }
            });
        }
        if !options.valid_labels() {
            ui.label(
                RichText::new("色ごとに異なるラベル名を入力してください").color(accent_color()),
            );
        }
        if changed {
            self.persist();
        }
        ui.separator();
    }

    fn xmp_sample(&self, index: usize) -> Option<Sample> {
        let photo = &self.photos[index];
        photo.is_visual().then(|| Sample {
            photo: Arc::clone(&photo.path),
            values: Values::snapshot(self.library.marks(&photo.path)),
        })
    }

    fn start_xmp_preview(&mut self, ctx: &Context) {
        let panel = &self.xmp_sync;
        if panel.worker.is_some() || panel.applying.is_some() {
            return;
        }
        let options = self.settings.xmp_sync.clone();
        if !options.has_fields() || !options.valid_labels() {
            return;
        }
        let direction = if panel.writing {
            Direction::Export
        } else {
            Direction::Import
        };
        let samples: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|index| panel.scope == Scope::Listing || self.selected.contains(index))
            .filter_map(|index| self.xmp_sample(index))
            .collect();
        self.launch_xmp_preview(ctx, samples, direction, options, false);
    }

    fn launch_xmp_preview(
        &mut self,
        ctx: &Context,
        samples: Vec<Sample>,
        direction: Direction,
        options: Options,
        automatic: bool,
    ) {
        if samples.is_empty() {
            return;
        }
        let panel = &mut self.xmp_sync;
        panel.report = None;
        panel.outcome = None;
        panel.checked_options = Some(options.clone());
        panel.folder = self.folder_ticket;
        panel.automatic = automatic;
        match Worker::start(ctx, move |wanted| {
            let program = crate::metadata::runtime()?;
            xmp_sync::prepare(&program, samples, direction, &options, wanted).map(Work::Preview)
        }) {
            Ok(worker) => panel.worker = Some(worker),
            Err(error) => {
                panel.outcome = Some(Outcome {
                    failure: Some(error.to_string()),
                    ..Outcome::default()
                })
            }
        }
    }

    pub(super) fn update_xmp_sync(&mut self, ctx: &Context) {
        if let Some(worker) = &self.xmp_sync.worker {
            if !self.enabled(Feature::CatalogXmpExchange)
                || self.xmp_sync.automatic
                    && (self.xmp_sync.folder != self.folder_ticket
                        || !self.enabled(Feature::CatalogXmpAutoImport)
                        || !self.settings.xmp_sync.auto_import)
            {
                worker.cancel();
            }
            match worker.result.try_recv() {
                Ok(result) => {
                    let cancelled = worker.cancel.load(Relaxed);
                    self.xmp_sync.worker = None;
                    match result {
                        Ok(Work::Preview(report)) if !cancelled => {
                            if self.xmp_sync.automatic {
                                if self.xmp_sync.folder == self.folder_ticket
                                    && self.xmp_sync.checked_options.as_ref()
                                        == Some(&self.settings.xmp_sync)
                                    && self.enabled(Feature::CatalogXmpExchange)
                                    && self.enabled(Feature::CatalogXmpAutoImport)
                                {
                                    self.begin_catalog_import(report);
                                }
                            } else {
                                self.xmp_sync.report = Some(report);
                            }
                        }
                        Ok(Work::Written(outcome)) => {
                            if outcome.done > 0 {
                                self.metadata_panel.invalidate();
                                self.detail_info.clear();
                            }
                            self.xmp_sync.outcome = Some(outcome);
                        }
                        Err(error) if error.kind() != std::io::ErrorKind::Interrupted => {
                            self.xmp_sync.outcome = Some(Outcome {
                                failure: Some(error.to_string()),
                                ..Outcome::default()
                            });
                        }
                        _ if !self.xmp_sync.automatic => {
                            self.xmp_sync.outcome = Some(Outcome {
                                stopped: true,
                                ..Outcome::default()
                            })
                        }
                        _ => {}
                    }
                    ctx.request_repaint();
                }
                Err(TryRecvError::Disconnected) => {
                    self.xmp_sync.worker = None;
                    self.xmp_sync.outcome = Some(Outcome {
                        failure: Some("XMPの同期を完了できませんでした".to_owned()),
                        ..Outcome::default()
                    });
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        self.apply_catalog_import(ctx);
        if self.settings.xmp_sync.auto_import
            && self.enabled(Feature::CatalogXmpAutoImport)
            && self.enabled(Feature::CatalogXmpExchange)
        {
            self.schedule_auto_xmp_import(ctx);
        } else if !self.xmp_sync.auto_samples.is_empty() {
            self.xmp_sync.auto_samples.clear();
            self.xmp_sync.auto_position = 0;
        }
    }

    fn schedule_auto_xmp_import(&mut self, ctx: &Context) {
        if !self.enabled(Feature::CatalogXmpExchange)
            || !self.enabled(Feature::CatalogXmpAutoImport)
            || self.xmp_sync.auto_started == Some(self.folder_ticket)
            || self.xmp_sync.open
            || self.xmp_sync.worker.is_some()
            || self.xmp_sync.applying.is_some()
            || self.changes.is_some()
            || self.viewer.is_some()
            || self.comparison.is_some()
            || self.folder.is_none()
            || self.order.is_empty()
            || self.collection_open()
            || self.catalog_error.is_some()
            || self.catalog_state.is_none()
        {
            return;
        }
        let now = Instant::now();
        if self
            .xmp_sync
            .auto_at
            .is_none_or(|(ticket, _)| ticket != self.folder_ticket)
        {
            self.xmp_sync.auto_samples.clear();
            self.xmp_sync.auto_position = 0;
        }
        let (_, at) = self
            .xmp_sync
            .auto_at
            .filter(|(folder, _)| *folder == self.folder_ticket)
            .unwrap_or((self.folder_ticket, now + Duration::from_millis(600)));
        self.xmp_sync.auto_at = Some((self.folder_ticket, at));
        if now < at {
            ctx.request_repaint_after(at - now);
            return;
        }
        let start = self.xmp_sync.auto_position.min(self.photos.len());
        let end = (start + 512).min(self.photos.len());
        let mut samples = std::mem::take(&mut self.xmp_sync.auto_samples);
        samples.extend((start..end).filter_map(|index| self.xmp_sample(index)));
        if end < self.photos.len() {
            self.xmp_sync.auto_samples = samples;
            self.xmp_sync.auto_position = end;
            ctx.request_repaint();
        } else {
            self.xmp_sync.auto_started = Some(self.folder_ticket);
            let options = self.settings.xmp_sync.clone();
            if options.has_fields() && options.valid_labels() {
                self.launch_xmp_preview(ctx, samples, Direction::Import, options, true);
            }
        }
    }

    fn begin_catalog_import(&mut self, report: Report) {
        self.xmp_sync.applying = Some(Import {
            rows: report.rows.into_iter(),
            outcome: Outcome::default(),
        });
    }

    fn apply_catalog_import(&mut self, ctx: &Context) {
        if self.xmp_sync.applying.is_none() {
            return;
        }
        let enabled = self.enabled(Feature::CatalogXmpExchange)
            && (!self.xmp_sync.automatic
                || self.enabled(Feature::CatalogXmpAutoImport)
                    && self.settings.xmp_sync.auto_import);
        if self.xmp_sync.automatic
            && self.xmp_sync.applying.is_some()
            && (self.viewer.is_some() || self.comparison.is_some())
        {
            return;
        }
        let Some(applying) = &mut self.xmp_sync.applying else {
            return;
        };
        if !enabled || self.xmp_sync.automatic && self.xmp_sync.folder != self.folder_ticket {
            applying.outcome.stopped = true;
        }
        if !applying.outcome.stopped {
            for row in applying.rows.by_ref().take(128) {
                if let Some(note) = row.note {
                    applying.outcome.issue(&row.photo, note);
                }
                let Some(Change::Import { before, after }) = row.change else {
                    continue;
                };
                if !before.matches(self.library.marks(&row.photo)) {
                    applying
                        .outcome
                        .issue(&row.photo, "確認後にカタログの値が変わりました".to_owned());
                    continue;
                }
                let mut marks = self.library.marks(&row.photo).cloned().unwrap_or_default();
                after.apply(&mut marks);
                self.library.update(&row.photo, marks);
                applying.outcome.done += 1;
            }
        }
        if applying.outcome.stopped || applying.rows.len() == 0 {
            let result = self.xmp_sync.applying.take().unwrap().outcome;
            if result.done > 0 {
                self.marks_changed();
            }
            self.xmp_sync.outcome = Some(result);
        }
        ctx.request_repaint();
    }

    fn confirm_xmp_sync(&mut self, ctx: &Context) {
        let Some(report) = self.xmp_sync.report.take() else {
            return;
        };
        self.xmp_sync.outcome = None;
        if report.direction == Direction::Import {
            self.begin_catalog_import(report);
            return;
        }
        match Worker::start(ctx, move |wanted| {
            let program = crate::metadata::runtime()?;
            let mut outcome = Outcome::default();
            for row in report.rows {
                if !wanted() {
                    outcome.stopped = true;
                    break;
                }
                if let Some(note) = row.note {
                    outcome.issue(&row.photo, note);
                }
                let Some(Change::Export { target, edits }) = row.change else {
                    continue;
                };
                match crate::metadata_write::write_catalog_xmp(&program, &target, &edits) {
                    Ok(()) => outcome.done += 1,
                    Err(error) => outcome.issue(&row.photo, error.to_string()),
                }
            }
            Ok(Work::Written(outcome))
        }) {
            Ok(worker) => self.xmp_sync.worker = Some(worker),
            Err(error) => {
                self.xmp_sync.outcome = Some(Outcome {
                    failure: Some(error.to_string()),
                    ..Outcome::default()
                })
            }
        }
    }

    pub(super) fn xmp_sync_ui(&mut self, ctx: &Context) {
        if !self.xmp_sync.open || !self.enabled(Feature::CatalogXmpExchange) {
            return;
        }
        let mut open = true;
        let mut start = false;
        let mut apply = false;
        let mut settings = false;
        let mut changed = false;
        let can_import = self.catalog_state.is_some() && self.catalog_error.is_none();
        let options = &mut self.settings.xmp_sync;
        let panel = &mut self.xmp_sync;
        let width = (ctx.content_rect().width() - 38.0).clamp(250.0, 825.0);
        egui::Window::new("カタログとXMPを同期")
            .open(&mut open)
            .default_width(width)
            .max_width(width)
            .default_pos(ctx.content_rect().center() - vec2(width * 0.5, 235.0))
            .collapsible(false)
            .show(ctx, |ui| {
                let busy = panel.worker.is_some() || panel.applying.is_some();
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let direction_changed = ui
                            .selectable_value(&mut panel.writing, false, "XMP → カタログ")
                            .changed()
                            | ui.selectable_value(&mut panel.writing, true, "カタログ → XMP")
                                .changed();
                        if direction_changed {
                            panel.report = None;
                        }
                        settings = ui.button("同期設定…").clicked();
                    });
                    changed = if panel.writing {
                        destination_picker(ui, &mut options.destination)
                    } else {
                        source_picker(ui, &mut options.source)
                    };
                    if changed {
                        panel.report = None;
                    }
                    ui.horizontal_wrapped(|ui| {
                        let before = panel.scope;
                        ui.selectable_value(&mut panel.scope, Scope::Selected, "選んだ写真");
                        ui.selectable_value(&mut panel.scope, Scope::Listing, "開いている一覧");
                        if before != panel.scope {
                            panel.report = None;
                        }
                        let available = !self.order.is_empty()
                            && match panel.scope {
                                Scope::Selected => !self.selected.is_empty(),
                                Scope::Listing => self.changes.is_none(),
                            };
                        start = ui
                            .add_enabled(
                                available && options.has_fields() && options.valid_labels(),
                                egui::Button::new("対象を確認"),
                            )
                            .clicked();
                    });
                });
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if panel.automatic {
                            "XMPを自動で取り込み中…"
                        } else {
                            "XMPを処理中…"
                        });
                        if ui.button("残りを中止").clicked() {
                            if let Some(worker) = &panel.worker {
                                worker.cancel();
                            }
                            if let Some(applying) = &mut panel.applying {
                                applying.outcome.stopped = true;
                            }
                        }
                    });
                }
                if let Some(report) = &panel.report {
                    let current = panel.folder == self.folder_ticket
                        && panel.checked_options.as_ref() == Some(options);
                    show_report(ui, report, &mut panel.show_ready);
                    if !current {
                        ui.weak("場所または設定が変わりました。対象を再確認してください。");
                    }
                    let enabled = current && report.ready > 0 && (panel.writing || can_import);
                    let operation = if panel.writing {
                        "件をXMPに書き込む"
                    } else {
                        "件をカタログに反映"
                    };
                    apply = ui
                        .add_enabled(
                            enabled,
                            egui::Button::new(format!("{} {operation}", report.ready)),
                        )
                        .clicked();
                }
                if let Some(outcome) = &panel.outcome {
                    show_outcome(ui, outcome);
                }
            });
        panel.open = open;
        if changed {
            self.persist();
        }
        if settings {
            self.settings_category = XMP_SETTINGS;
            self.settings_query.clear();
            self.settings_open = true;
        }
        if start {
            self.start_xmp_preview(ctx);
        }
        if apply {
            self.confirm_xmp_sync(ctx);
        }
    }
}

fn source_picker(ui: &mut Ui, source: &mut Source) -> bool {
    let before = *source;
    egui::ComboBox::from_label("読み込み元")
        .selected_text(source.label())
        .show_ui(ui, |ui| {
            for choice in Source::ALL {
                ui.selectable_value(source, choice, choice.label());
            }
        });
    before != *source
}

fn destination_picker(ui: &mut Ui, destination: &mut Destination) -> bool {
    let before = *destination;
    egui::ComboBox::from_label("書き出し先")
        .selected_text(destination.label())
        .show_ui(ui, |ui| {
            for choice in Destination::ALL {
                ui.selectable_value(destination, choice, choice.label());
            }
        });
    before != *destination
}

fn show_report(ui: &mut Ui, report: &Report, show_ready: &mut bool) {
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!(
            "変更 {} 件 · 確認事項 {} 件 · 対象 {} 件",
            report.ready,
            report.warnings,
            report.rows.len()
        ));
        ui.checkbox(show_ready, "変更・確認事項だけ表示");
    });
    let count = if *show_ready {
        report.visible_changes.len()
    } else {
        report.rows.len()
    };
    let height = (ui.ctx().content_rect().height() * 0.43).clamp(120.0, 345.0);
    egui::ScrollArea::vertical()
        .id_salt(("xmp-sync-report", *show_ready))
        .max_height(height)
        .min_scrolled_height(84.0_f32.min(count as f32 * 60.0))
        .show_rows(ui, 63.0, count, |ui, range| {
            for index in range {
                let index = if *show_ready {
                    report.visible_changes[index]
                } else {
                    index
                };
                let row = &report.rows[index];
                ui.vertical(|ui| {
                    ui.set_min_height(63.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                row.photo.file_name().unwrap_or_default().to_string_lossy(),
                            )
                            .strong(),
                        )
                        .truncate(),
                    )
                    .on_hover_text(row.photo.display().to_string());
                    let text = match &row.change {
                        Some(Change::Import { before, after }) => {
                            let mut fields = Vec::new();
                            if before.stars != after.stars {
                                fields.push(format!("星 {} → {}", before.stars, after.stars));
                            }
                            if before.color != after.color {
                                fields.push(format!(
                                    "色 {} → {}",
                                    label_name(before.color),
                                    label_name(after.color)
                                ));
                            }
                            if before.categories != after.categories {
                                fields.push(format!(
                                    "カテゴリ {} → {}",
                                    before
                                        .categories
                                        .iter()
                                        .map(String::as_str)
                                        .collect::<Vec<_>>()
                                        .join("、"),
                                    after
                                        .categories
                                        .iter()
                                        .map(String::as_str)
                                        .collect::<Vec<_>>()
                                        .join("、")
                                ));
                            }
                            fields.join(" · ")
                        }
                        Some(Change::Export { edits, .. }) => edits
                            .iter()
                            .map(|edit| {
                                let values = edit
                                    .values
                                    .iter()
                                    .filter(|value| !value.is_empty())
                                    .map(String::as_str)
                                    .collect::<Vec<_>>()
                                    .join("、");
                                format!(
                                    "{} {}",
                                    edit.tag.label(),
                                    if values.is_empty() {
                                        "解除".to_owned()
                                    } else {
                                        values
                                    }
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" · "),
                        None => "変更なし".to_owned(),
                    };
                    ui.add(egui::Label::new(&text).truncate())
                        .on_hover_text(&text);
                    if let Some(note) = &row.note {
                        ui.add(
                            egui::Label::new(RichText::new(note).color(accent_color())).truncate(),
                        )
                        .on_hover_text(note);
                    } else if let Some(path) = &row.path {
                        let path = path.display().to_string();
                        ui.add(
                            egui::Label::new(RichText::new(&path).color(muted_text())).truncate(),
                        )
                        .on_hover_text(&path);
                    }
                });
            }
        });
}

fn label_name(color: u8) -> &'static str {
    crate::settings::LABEL_NAMES
        .get(usize::from(color))
        .copied()
        .unwrap_or("色なし")
}

fn show_outcome(ui: &mut Ui, outcome: &Outcome) {
    ui.separator();
    ui.label(format!(
        "同期 {} 件 · 確認事項 {} 件",
        outcome.done,
        outcome.issues.len()
    ));
    if outcome.stopped {
        ui.weak("残りの処理を中止しました");
    }
    if let Some(error) = &outcome.failure {
        ui.label(RichText::new(error).color(accent_color()));
    }
    egui::ScrollArea::vertical().max_height(220.0).show_rows(
        ui,
        29.0,
        outcome.issues.len(),
        |ui, rows| {
            for (path, issue) in &outcome.issues[rows] {
                let label = format!("{} · {issue}", path.display());
                ui.add(egui::Label::new(&label).truncate())
                    .on_hover_text(&label);
            }
        },
    );
}
