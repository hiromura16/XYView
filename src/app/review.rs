use super::*;
use crate::settings::ReviewMark;
use crate::shortcuts::Action;
use std::os::windows::fs::MetadataExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct Review {
    preparation: Option<Preparation>,
    pub active: bool,
    pub waiting_after_removal: bool,
    quarantine_session: Option<crate::file_ops::QuarantineSession>,
    problem: Option<String>,
}

enum Preparation {
    Listing,
    Sorting(Sorting),
}

struct Sorting {
    result: Receiver<Vec<usize>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Sorting {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Review {
    pub fn cancel_preparation(&mut self) -> bool {
        self.preparation.take().is_some()
    }
}

impl Browser {
    pub(super) fn current_quarantine_session(
        &mut self,
    ) -> Option<crate::file_ops::QuarantineSession> {
        if !self.review.active {
            return None;
        }
        if let Some(project) = self.review_projects.quarantine_session() {
            return Some(project);
        }
        let name = self
            .folder
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .unwrap_or("レビュー");
        Some(
            self.review
                .quarantine_session
                .get_or_insert_with(|| crate::file_ops::QuarantineSession::unsaved(name))
                .clone(),
        )
    }

    pub(super) fn start_review(&mut self, ctx: &Context) {
        if self.viewer.is_none()
            && self.comparison.is_none()
            && self.review.preparation.is_none()
            && self.enabled(Feature::ReviewQueue)
        {
            self.review.problem = None;
            self.review.preparation = Some(Preparation::Listing);
            self.update_review(ctx);
        }
    }

    pub(super) fn update_review(&mut self, ctx: &Context) {
        if self.comparison.is_some() {
            self.review.cancel_preparation();
            return;
        }
        match &self.review.preparation {
            Some(Preparation::Listing) if self.changes.is_none() => {}
            Some(Preparation::Sorting(sorting)) => {
                match sorting.result.try_recv() {
                    Ok(sequence) => {
                        self.review.preparation = None;
                        if let Some(&first) = sequence.first() {
                            self.open_review_sequence(first, sequence);
                        }
                    }
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => {
                        self.review.preparation = None;
                        self.review.problem = Some("レビューの順序を準備できませんでした".into());
                    }
                }
                return;
            }
            _ => return,
        }
        let selected_only = !self.selected.is_empty();
        let files: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|index| !selected_only || self.selected.contains(index))
            .filter_map(|index| {
                let photo = &self.photos[index];
                self.review_eligible(photo)
                    .then(|| (index, Arc::clone(&photo.path), photo.video))
            })
            .collect();
        if files.is_empty() || self.archive_view.is_some() {
            self.review.preparation = None;
            self.review.problem = Some("レビューで開ける写真・動画がありません".into());
            return;
        }
        let (send, result) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&cancelled);
        self.review.preparation = Some(Preparation::Sorting(Sorting { result, cancelled }));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Some(order) = capture_order(&files, &worker_stop) {
                let _ = send.send(order);
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn open_review_sequence(&mut self, first: usize, sequence: Vec<usize>) {
        self.open_viewer(first, sequence);
        self.review.active = self.viewer.is_some();
        if let Some(viewer) = &mut self.viewer {
            viewer.follows_scan = false;
            viewer.whole_folder = false;
        }
        self.waiting_slideshow = None;
    }

    pub(super) fn review_eligible(&self, photo: &Photo) -> bool {
        if !photo.is_visual() {
            false
        } else if photo.video {
            self.enabled(Feature::VideoPlayback) && self.enabled(Feature::VideoFiles)
        } else {
            self.enabled(Feature::Viewer)
                && !photo.pdf
                && (!photo.raw
                    || self.enabled(Feature::RawDisplay) && self.enabled(Feature::RawFiles))
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_review(&mut self, ctx: &Context) {
        if !crate::qa::review() || self.probe.is_none() || self.changes.is_some() {
            return;
        }
        if !self.review.active
            && self.review.preparation.is_none()
            && self.review.problem.is_none()
            && self.order.len() >= 2
        {
            self.start_review(ctx);
        }
        if let Some(viewer) = &self.viewer
            && self.review.active
            && let &[first, second, third] = viewer.sequence.as_slice()
            && self.photos[first].name == "z_older.ARW"
            && self.photos[second].name == "a_video.mp4"
            && self.photos[third].name == "b_fallback.jpg"
            && self.full.get(&first).is_some_and(Option::is_some)
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "review.png");
        }
    }

    pub(super) fn review_preparation_ui(&mut self, ctx: &Context) {
        if self.review.preparation.is_none() && self.review.problem.is_none() {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new("レビューで仕分け")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                if let Some(problem) = &self.review.problem {
                    ui.label(problem);
                    close = ui.button("閉じる").clicked();
                } else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("写真と動画を撮影順に準備しています…");
                    });
                    close = ui.button("キャンセル").clicked();
                }
            });
        if close || !open {
            self.review.cancel_preparation();
            self.review.problem = None;
        }
    }

    pub(super) fn review_mark(&mut self, mark: ReviewMark) {
        if !self.review.active
            || self.review.waiting_after_removal
            || self.viewer_delete_pending()
            || self.review_projects.creating_project()
        {
            return;
        }
        let Some(viewer) = &self.viewer else { return };
        let path = &self.photos[viewer.sequence[viewer.position]].path;
        let mut marks = self.library.marks(path).cloned().unwrap_or_default();
        marks.review = Some(mark);
        self.library.update(path, marks);
        self.write_marks_at = Some(Instant::now() + Duration::from_millis(450));
        self.review_projects
            .record_mark(viewer.sequence[viewer.position], mark);
        let options = &self.settings.review_options;
        if match mark {
            ReviewMark::Keep => options.advance_keep,
            ReviewMark::Hold => options.advance_hold,
        } {
            self.step(1, false);
        }
    }

    pub(super) fn review_move(&mut self, ctx: &Context) {
        if self.review.active
            && !self.review.waiting_after_removal
            && !self.review_projects.creating_project()
            && self.enabled(Feature::FileMove)
            && let Some(destination) = self.settings.review_options.destination.clone()
        {
            self.move_displayed_for_review(destination, ctx);
        }
    }

    pub(super) fn review_controls(&mut self, ui: &mut Ui) {
        let Some(viewer) = &self.viewer else { return };
        let index = viewer.sequence[viewer.position];
        let position = viewer.position + 1;
        let count = viewer.sequence.len();
        let photo = &self.photos[index];
        let title = photo.name.clone();
        let mark = self
            .review_projects
            .mark_for(index)
            .unwrap_or_else(|| self.library.marks(&photo.path).and_then(|mark| mark.review));
        let ctx = ui.ctx().clone();
        let busy = self.viewer_delete_pending() || self.review_projects.creating_project();
        let waiting = self.review.waiting_after_removal;
        ui.horizontal_wrapped(|ui| {
            if !busy && ui.button("一覧に戻る").clicked() {
                self.preview = Some(index);
                self.close_viewer(&ctx);
                self.prioritize_view();
                return;
            }
            ui.add_enabled_ui(!busy && !waiting, |ui| {
                if ui
                    .add_enabled(position > 1, egui::Button::new("前へ"))
                    .clicked()
                {
                    self.step(-1, false);
                }
                if ui
                    .add_enabled(position < count, egui::Button::new("次へ"))
                    .clicked()
                {
                    self.step(1, false);
                }
                if ui
                    .selectable_label(mark == Some(ReviewMark::Keep), "残す")
                    .on_hover_text(self.shortcut_hint(Action::ReviewKeep))
                    .clicked()
                {
                    self.review_mark(ReviewMark::Keep);
                }
                if ui
                    .selectable_label(mark == Some(ReviewMark::Hold), "保留")
                    .on_hover_text(self.shortcut_hint(Action::ReviewHold))
                    .clicked()
                {
                    self.review_mark(ReviewMark::Hold);
                }
                if self.enabled(Feature::Quarantine)
                    && ui
                        .button("廃棄保管")
                        .on_hover_text(self.shortcut_hint(Action::Quarantine))
                        .clicked()
                {
                    self.delete_displayed_file(&ctx);
                }
                if self.enabled(Feature::FileMove) {
                    let destination = self.settings.review_options.destination.as_deref();
                    if let Some(destination) = destination {
                        let label = destination
                            .file_name()
                            .unwrap_or(destination.as_os_str())
                            .to_string_lossy();
                        if ui
                            .button(format!("移動 · {label}"))
                            .on_hover_text(format!(
                                "{}\n{}",
                                destination.display(),
                                self.shortcut_hint(Action::ReviewMove)
                            ))
                            .clicked()
                        {
                            self.review_move(&ctx);
                        }
                    }
                    ui.menu_button("移動先", |ui| self.review_destinations(ui));
                }
                ui.menu_button("次へ進む条件", |ui| {
                    if self.review_advance_options(ui) {
                        self.persist();
                    }
                });
                self.review_project_controls(ui, index);
                self.reserved_move_controls(ui, index);
                if self.can_open_photo_set(index) && ui.small_button("写真の組…").clicked() {
                    self.open_photo_set(index, &ctx);
                }
            });
            if !waiting {
                ui.label(RichText::new(format!("{position} / {count}")).color(muted_text()));
                ui.add(egui::Label::new(title).truncate());
            }
        });
    }

    fn review_destinations(&mut self, ui: &mut Ui) {
        let options = &mut self.settings.review_options;
        let mut changed = false;
        egui::ScrollArea::vertical()
            .max_height(240.0)
            .show(ui, |ui| {
                for path in &options.destinations {
                    if ui
                        .selectable_label(
                            Some(path) == options.destination.as_ref(),
                            path.display().to_string(),
                        )
                        .clicked()
                    {
                        options.destination = Some(path.clone());
                        changed = true;
                        ui.close();
                    }
                }
            });
        if ui.button("フォルダを登録…").clicked()
            && let Some(folder) = rfd::FileDialog::new()
                .set_title("レビューの移動先を登録")
                .pick_folder()
        {
            if !options.destinations.contains(&folder) {
                options.destinations.push(folder.clone());
            }
            options.destination = Some(folder);
            changed = true;
            ui.close();
        }
        if options.destination.is_some() && ui.button("選択中の登録を解除").clicked() {
            options
                .destinations
                .retain(|path| Some(path) != options.destination.as_ref());
            options.destination = options.destinations.first().cloned();
            changed = true;
        }
        if changed {
            self.persist();
        }
    }

    pub(super) fn review_advance_options(&mut self, ui: &mut Ui) -> bool {
        let options = &mut self.settings.review_options;
        ui.checkbox(&mut options.advance_keep, "残したら次へ")
            .changed()
            | ui.checkbox(&mut options.advance_hold, "保留にしたら次へ")
                .changed()
            | ui.checkbox(&mut options.advance_quarantine, "廃棄保管したら次へ")
                .changed()
            | ui.checkbox(&mut options.advance_move, "移動したら次へ")
                .changed()
    }

    pub(super) fn review_waiting_screen(&mut self, ui: &mut Ui) {
        let area = ui.available_rect_before_wrap();
        ui.painter().rect_filled(area, 0.0, surface_fill());
        if let Some(frame) = self
            .viewer
            .as_ref()
            .and_then(|viewer| viewer.delete_frame.as_ref())
        {
            draw_photo(ui, area, frame);
        }
        if ui
            .button("次のファイルを見る")
            .on_hover_text(self.shortcut_hint(Action::Next))
            .clicked()
        {
            self.step(1, false);
        }
    }
}

fn capture_order(files: &[(usize, Arc<Path>, bool)], cancelled: &AtomicBool) -> Option<Vec<usize>> {
    use crate::detail_columns::{self, TagName};
    let program = crate::metadata::runtime().ok();
    let tags = [
        "EXIF:DateTimeOriginal",
        "EXIF:OffsetTimeOriginal",
        "QuickTime:CreationDate",
        "QuickTime:MediaCreateDate",
        "QuickTime:CreateDate",
    ]
    .map(|tag| TagName::parse(tag).expect("review date tag"));
    let mut dates = Vec::with_capacity(files.len());
    for batch in files.chunks(128) {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let paths: Vec<_> = batch
            .iter()
            .map(|(_, path, _)| path.to_path_buf())
            .collect();
        let cells = program
            .as_ref()
            .and_then(|program| detail_columns::read_tags(program, &paths, &tags).ok());
        for (row, (index, path, video)) in batch.iter().enumerate() {
            let clock = cells
                .as_ref()
                .and_then(|cells| cells.get(row))
                .and_then(|cells| {
                    let [shot, zone, creation, media, container] = cells.as_slice() else {
                        return None;
                    };
                    let parse = |date: &Option<String>, zone| {
                        crate::file_ops::times::date_ticks(date.as_deref()?, zone).ok()
                    };
                    parse(shot, zone.as_deref()).or_else(|| {
                        video
                            .then(|| {
                                parse(creation, None)
                                    .or_else(|| parse(media, Some("Z")))
                                    .or_else(|| parse(container, Some("Z")))
                            })
                            .flatten()
                    })
                })
                .or_else(|| path.metadata().ok().map(|meta| meta.last_write_time()));
            dates.push((clock, *index));
        }
    }
    dates.sort_by_key(|(date, _)| (date.is_none(), *date));
    Some(dates.into_iter().map(|(_, index)| index).collect())
}
