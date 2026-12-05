use super::*;
use crate::file_ops::{ReservedPreview, preview_reserved_moves};
use crate::settings::save_at;
use crate::shortcuts::Action;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader};
use std::sync::mpsc;

#[derive(Serialize, Deserialize)]
struct Reservation {
    source: PathBuf,
    folder: PathBuf,
}

struct Store {
    directory: PathBuf,
    _lock: File,
    records: BTreeMap<PathBuf, (PathBuf, Reservation)>,
}

impl Store {
    fn open(directory: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("queue.lock"))?;
        lock.try_lock()
            .map_err(|_| io::Error::other("別のウィンドウで移動予約を使用中です"))?;
        let mut records = BTreeMap::new();
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file()
                || path.extension().and_then(|value| value.to_str()) != Some("json")
                || !path
                    .file_stem()
                    .and_then(|value| value.to_str())
                    .is_some_and(|name| {
                        name.len() == 16 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            {
                continue;
            }
            let reservation: Reservation =
                serde_json::from_reader(BufReader::new(File::open(&path)?))?;
            if records
                .insert(reservation.source.clone(), (path, reservation))
                .is_some()
            {
                return Err(io::Error::other(
                    "予約に同じ元ファイルが複数登録されています",
                ));
            }
        }
        Ok(Self {
            directory,
            _lock: lock,
            records,
        })
    }

    fn save(&mut self, reservation: Reservation) -> io::Result<()> {
        let path = if let Some((path, _)) = self.records.get(&reservation.source) {
            path.clone()
        } else {
            loop {
                let path = self
                    .directory
                    .join(format!("{:016x}.json", fastrand::u64(..)));
                if !path.try_exists()? {
                    break path;
                }
            }
        };
        save_at(&path, &reservation)?;
        self.records
            .insert(reservation.source.clone(), (path, reservation));
        Ok(())
    }

    fn remove(&mut self, source: &Path) -> io::Result<()> {
        if let Some((path, _)) = self.records.get(source) {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        self.records.remove(source);
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct ReservedMoves {
    store: Option<Store>,
    job: Option<Receiver<io::Result<Work>>>,
    preview: Option<ReservedPreview>,
    open: bool,
    include_related: Option<bool>,
    status: Option<(String, bool)>,
    failed_removals: BTreeSet<PathBuf>,
}

enum Work {
    Loaded(Store, Option<PathBuf>),
    Preview(ReservedPreview),
    Completed {
        store: Store,
        failed: BTreeSet<PathBuf>,
        status: (String, bool),
    },
}

impl ReservedMoves {
    pub fn visible(&self) -> bool {
        self.open
    }

    pub fn dismiss(&mut self) -> bool {
        std::mem::take(&mut self.open)
    }

    fn work(&mut self, ctx: &Context, task: impl FnOnce() -> io::Result<Work> + Send + 'static) {
        let (send, receive) = mpsc::sync_channel(1);
        self.job = Some(receive);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(task());
            ctx.request_repaint();
        });
    }

    pub fn finish(
        &mut self,
        completed: Vec<PathBuf>,
        processed: usize,
        error: Option<String>,
        ctx: &Context,
    ) {
        let mut message = format!("{processed} 件を移動しました");
        let failed = error.is_some();
        if let Some(error) = error {
            message.push_str(&format!("\n{error}"));
        }
        self.preview = None;
        if completed.is_empty() || self.store.is_none() {
            self.status = Some((message, failed));
            return;
        }
        let Some(mut store) = self.store.take() else {
            return;
        };
        self.status = None;
        self.work(ctx, move || {
            let mut failed_removals = BTreeSet::new();
            for source in completed {
                if store.remove(&source).is_err() {
                    failed_removals.insert(source);
                }
            }
            if !failed_removals.is_empty() {
                message.push_str(&format!(
                    "\n{} 件の完了済み予約を消せませんでした",
                    failed_removals.len()
                ));
            }
            let error = failed || !failed_removals.is_empty();
            Ok(Work::Completed {
                store,
                failed: failed_removals,
                status: (message, error),
            })
        });
    }

    fn clear_completed(&mut self) {
        if let Some(store) = &mut self.store {
            self.failed_removals
                .retain(|source| store.remove(source).is_err());
        }
    }
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_reserved_moves(&mut self, ctx: &Context) {
        if !crate::qa::reserved_moves() || self.probe.is_none() {
            return;
        }
        if !self.reserved_moves.open {
            self.open_reserved_moves(ctx);
        }
        if let Some(preview) = &self.reserved_moves.preview
            && preview
                .rows
                .iter()
                .any(|row| row.parent.is_some() && row.bytes > 0)
            && preview
                .rows
                .iter()
                .any(|row| row.issue.as_deref() == Some("移動先に同名ファイルがあります"))
            && preview.rows.iter().any(|row| {
                row.issue
                    .as_deref()
                    .is_some_and(|issue| issue.contains("接続してから再確認"))
            })
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "reserved-moves.png");
        }
    }

    fn load_reservations(&mut self, reservation: Option<Reservation>, ctx: &Context) {
        let Some(root) = &self.state else { return };
        let directory = root.join("review-reservations");
        self.reserved_moves.work(ctx, move || {
            let mut store = Store::open(directory)?;
            let source = if let Some(reservation) = reservation {
                let source = reservation.source.clone();
                store.save(reservation)?;
                Some(source)
            } else {
                None
            };
            Ok(Work::Loaded(store, source))
        });
    }

    pub(super) fn review_reserve_move(&mut self, ctx: &Context) {
        if !self.review.active
            || self.review.waiting_after_removal
            || !self.enabled(Feature::ReservedMoves)
            || !self.enabled(Feature::FileMove)
            || self.reserved_moves.job.is_some()
            || !self.file_action_ready()
        {
            return;
        }
        let Some(viewer) = &self.viewer else { return };
        let source = self.photos[viewer.sequence[viewer.position]]
            .path
            .to_path_buf();
        let Some(folder) = self.settings.review_options.destination.clone() else {
            self.notify_reserved_move(
                "レビューの「移動先」からフォルダを登録してください".into(),
                true,
                ctx,
            );
            return;
        };
        if source.parent() == Some(folder.as_path()) {
            self.notify_reserved_move("このファイルは登録したフォルダにあります".into(), true, ctx);
            return;
        }
        let reservation = Reservation { source, folder };
        if self.reserved_moves.store.is_some() {
            self.save_reservation(reservation, ctx);
        } else {
            self.load_reservations(Some(reservation), ctx);
        }
    }

    fn save_reservation(&mut self, reservation: Reservation, ctx: &Context) {
        let source = reservation.source.clone();
        let Some(store) = &mut self.reserved_moves.store else {
            return;
        };
        match store.save(reservation) {
            Ok(()) => self.reservation_saved(&source, ctx),
            Err(error) => {
                self.notify_reserved_move(format!("移動を予約できません。{error}"), true, ctx)
            }
        }
    }

    fn reservation_saved(&mut self, source: &Path, ctx: &Context) {
        self.reserved_moves.preview = None;
        let still_current = self.viewer.as_ref().is_some_and(|viewer| {
            self.review.active
                && self.photos[viewer.sequence[viewer.position]].path.as_ref() == source
        });
        if still_current && self.settings.review_options.advance_move {
            self.step(1, false);
        }
        self.notify_reserved_move("移動を予約しました".into(), false, ctx);
    }

    pub(super) fn open_reserved_moves(&mut self, ctx: &Context) {
        if !self.enabled(Feature::ReservedMoves) || !self.enabled(Feature::FileMove) {
            return;
        }
        if self.state.is_none() {
            return;
        }
        self.reserved_moves.open = true;
        if self.reserved_moves.store.is_none() && self.reserved_moves.job.is_none() {
            self.load_reservations(None, ctx);
        } else if self.reserved_moves.preview.is_none() {
            self.prepare_reserved_moves(ctx);
        }
    }

    fn prepare_reserved_moves(&mut self, ctx: &Context) {
        if self.reserved_moves.job.is_some() || self.reserved_plan_running() {
            return;
        }
        self.reserved_moves.clear_completed();
        let Some(store) = &self.reserved_moves.store else {
            return;
        };
        let records = store
            .records
            .values()
            .filter(|(_, item)| !self.reserved_moves.failed_removals.contains(&item.source))
            .map(|(_, item)| (item.source.clone(), item.folder.clone()))
            .collect::<Vec<_>>();
        let can_include = self.enabled(Feature::RelatedFiles);
        let related = self
            .reserved_moves
            .include_related
            .get_or_insert(can_include);
        let extensions =
            (can_include && *related).then(|| self.settings.related_extensions.clone());
        self.reserved_moves.work(ctx, move || {
            Ok(Work::Preview(preview_reserved_moves(
                records,
                extensions.as_deref(),
            )))
        });
    }

    pub(super) fn update_reserved_moves(&mut self, ctx: &Context) {
        let Some(job) = &self.reserved_moves.job else {
            return;
        };
        let result = match job.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(io::Error::other("移動予約を読み込めませんでした"))
            }
        };
        self.reserved_moves.job = None;
        match result {
            Ok(Work::Loaded(store, source)) => {
                self.reserved_moves.store = Some(store);
                if let Some(source) = source {
                    self.reservation_saved(&source, ctx);
                }
                if self.reserved_moves.open {
                    self.prepare_reserved_moves(ctx);
                }
            }
            Ok(Work::Preview(preview)) => self.reserved_moves.preview = Some(preview),
            Ok(Work::Completed {
                store,
                failed,
                status,
            }) => {
                self.reserved_moves.store = Some(store);
                self.reserved_moves.failed_removals.extend(failed);
                self.reserved_moves.status = Some(status);
                if self.reserved_moves.open {
                    self.prepare_reserved_moves(ctx);
                }
            }
            Err(error) => {
                self.reserved_moves.status = Some((error.to_string(), true));
                self.notify_reserved_move(error.to_string(), true, ctx);
            }
        }
    }

    pub(super) fn reserved_moves_ui(&mut self, ctx: &Context) {
        if !self.reserved_moves.open {
            return;
        }
        let mut open = true;
        let mut recheck = false;
        let mut cancel = None;
        let mut execute = false;
        let running = self.reserved_plan_running();
        let enabled = self.file_action_ready()
            && self.enabled(Feature::ReservedMoves)
            && self.enabled(Feature::FileMove)
            && self.comparison.is_none();
        let can_include_related = self.enabled(Feature::RelatedFiles);
        let queue = &mut self.reserved_moves;
        egui::Window::new("移動予約を確認")
            .open(&mut open)
            .default_width(680.0)
            .max_width((ctx.content_rect().width() - 32.0).max(360.0))
            .show(ctx, |ui| {
                if let Some((message, error)) = &queue.status {
                    ui.label(RichText::new(message).color(if *error {
                        accent_color()
                    } else {
                        text_ink()
                    }));
                }
                if running || queue.job.is_some() {
                    ui.spinner();
                    ui.label(if running {
                        "選んだファイルを移動中…"
                    } else {
                        "移動予約を確認中…"
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    if can_include_related && let Some(include) = &mut queue.include_related {
                        recheck |= ui.checkbox(include, "関連ファイルも対象にする").changed();
                    }
                    recheck |= ui.button("再確認").clicked();
                });
                let Some(preview) = &mut queue.preview else {
                    return;
                };
                if preview.rows.is_empty() {
                    ui.label("移動予約がありません");
                    return;
                }
                egui::ScrollArea::vertical().max_height(440.0).show_rows(
                    ui,
                    82.0,
                    preview.rows.len(),
                    |ui, visible| {
                        for row_index in visible {
                            let parent_selected = preview.rows[row_index]
                                .parent
                                .is_none_or(|owner| preview.rows[owner].included);
                            let row = &mut preview.rows[row_index];
                            ui.push_id(row_index, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_min_height(82.0);
                                    ui.horizontal(|ui| {
                                        ui.add_enabled(
                                            parent_selected && row.issue.is_none(),
                                            egui::Checkbox::new(&mut row.included, ""),
                                        );
                                        let name = row
                                            .source
                                            .file_name()
                                            .unwrap_or_default()
                                            .to_string_lossy();
                                        ui.add(
                                            egui::Label::new(RichText::new(name).strong())
                                                .truncate(),
                                        )
                                        .on_hover_text(row.source.display().to_string());
                                        if row.parent.is_some() {
                                            ui.label(
                                                RichText::new("関連ファイル").color(muted_text()),
                                            );
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if row.parent.is_none()
                                                    && ui.small_button("予約解除").clicked()
                                                {
                                                    cancel = Some(row.source.clone());
                                                }
                                                if row.bytes > 0 || row.issue.is_none() {
                                                    ui.label(
                                                        RichText::new(size_text(row.bytes))
                                                            .color(muted_text()),
                                                    )
                                                    .on_hover_text(format!("{} B", row.bytes));
                                                }
                                            },
                                        );
                                    });
                                    review_path(ui, "元", &row.source);
                                    review_path(ui, "先", &row.destination);
                                    if let Some(issue) = row.issue.as_deref().or(row
                                        .overlap
                                        .then_some("別の予約と元ファイルまたは移動先が重複"))
                                    {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(issue).color(accent_color()),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(issue);
                                    }
                                });
                            });
                        }
                    },
                );
                let (count, bytes) = preview
                    .rows
                    .iter()
                    .filter(|row| preview.includes(row))
                    .fold((0, 0u64), |(count, bytes), row| {
                        (count + 1, bytes.saturating_add(row.bytes))
                    });
                ui.label(format!("移動対象 {count} 件 · {}", size_text(bytes)))
                    .on_hover_text(format!("{bytes} B"));
                execute = ui
                    .add_enabled(
                        enabled && count > 0 && !recheck && cancel.is_none(),
                        egui::Button::new("選んだファイルを移動"),
                    )
                    .clicked();
            });
        queue.open = open;
        if let Some(source) = cancel
            && let Some(store) = &mut queue.store
        {
            match store.remove(&source) {
                Ok(()) => recheck = true,
                Err(error) => queue.status = Some((error.to_string(), true)),
            }
        }
        if recheck {
            if self.reserved_moves.store.is_some() {
                self.prepare_reserved_moves(ctx);
            } else {
                self.load_reservations(None, ctx);
            }
        } else if execute {
            self.execute_reserved_moves(ctx);
        }
    }

    fn execute_reserved_moves(&mut self, ctx: &Context) {
        if let Some(preview) = &self.reserved_moves.preview {
            match preview.plan() {
                Ok(plan) => self.run_reserved_plan(plan, ctx),
                Err(error) => self.reserved_moves.status = Some((error.to_string(), true)),
            }
        }
    }

    pub(super) fn reserved_move_controls(&mut self, ui: &mut Ui, index: usize) {
        if !self.enabled(Feature::ReservedMoves) || !self.enabled(Feature::FileMove) {
            return;
        }
        let can_reserve = self.settings.review_options.destination.is_some()
            && self.file_action_ready()
            && self.reserved_moves.job.is_none();
        if ui
            .add_enabled(can_reserve, egui::Button::new("移動を予約"))
            .on_hover_text(self.shortcut_hint(Action::ReviewReserveMove))
            .clicked()
        {
            self.review_reserve_move(ui.ctx());
        }
        let path = self.photos[index].path.as_ref();
        if let Some(store) = &self.reserved_moves.store
            && let Some((_, reservation)) = store.records.get(path)
        {
            ui.label("予約済み")
                .on_hover_text(reservation.folder.display().to_string());
        }
        if ui
            .button("予約一覧…")
            .on_hover_text(self.shortcut_hint(Action::ReviewReservedMoves))
            .clicked()
        {
            self.open_reserved_moves(ui.ctx());
        }
    }
}

fn review_path(ui: &mut Ui, label: &str, path: &Path) {
    let folder = path.parent().unwrap_or(path);
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(muted_text()));
        ui.add(egui::Label::new(folder.display().to_string()).truncate())
            .on_hover_text(path.display().to_string());
    });
}

fn size_text(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservations_reopen_apply_selected_related_files_and_retry_missing_destination() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let input = temp.path().join("input");
        let destination = temp.path().join("accepted");
        let offline = temp.path().join("removable");
        for folder in [&input, &destination] {
            fs::create_dir(folder).unwrap();
        }
        let paths =
            ["first.jpg", "offline.jpg", "keep.jpg", "exists.jpg"].map(|name| input.join(name));
        for path in &paths {
            fs::write(path, path.file_name().unwrap().to_string_lossy().as_bytes()).unwrap();
        }
        fs::write(input.join("first.xmp"), b"sidecar").unwrap();
        fs::write(destination.join("exists.jpg"), b"already present").unwrap();
        let ctx = Context::default();
        let wait = |app: &mut Browser, ready: fn(&Browser) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !ready(app) && Instant::now() < deadline {
                app.scan_updates(&ctx);
                app.file_actions_update(&ctx);
                app.update_reserved_moves(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(ready(app), "{:?}", app.reserved_moves.status);
        };
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        for path in &paths {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            app.photos.push(Photo {
                name: name.clone(),
                search_name: name,
                path: Arc::from(path.as_path()),
                video: false,
                raw: false,
                pdf: false,
                hdr: None,
                extra: None,
            });
        }
        app.open_review_sequence(0, vec![0, 1, 2, 3]);
        app.settings.review_options.advance_move = false;
        for index in 0..4 {
            app.settings.review_options.destination = Some(if index == 1 {
                offline.clone()
            } else {
                destination.clone()
            });
            app.review_reserve_move(&ctx);
            wait(&mut app, |app| app.reserved_moves.job.is_none());
            app.step(1, false);
        }
        assert_eq!(app.reserved_moves.store.as_ref().unwrap().records.len(), 4);
        assert!(Store::open(state.join("review-reservations")).is_err());
        assert!(paths.iter().all(|path| path.is_file()));
        drop(app);

        let mut reopened =
            Browser::with_state(&ctx, Some(destination.clone()), Some(state.clone()));
        reopened.open_reserved_moves(&ctx);
        wait(&mut reopened, |app| app.reserved_moves.preview.is_some());
        let preview = reopened.reserved_moves.preview.as_mut().unwrap();
        assert_eq!(preview.rows.len(), 5);
        for row in &mut preview.rows {
            if row.source == paths[2] {
                row.included = false;
            }
            if row.source == paths[1] {
                assert!(row.issue.as_deref().unwrap().contains("接続してから"));
            }
            if row.source == paths[3] {
                assert_eq!(row.issue.as_deref(), Some("移動先に同名ファイルがあります"));
            }
        }
        let plan = preview.plan().unwrap();
        assert_eq!(plan.items.len(), 2);
        assert!(plan.items[0].related);
        assert_eq!(plan.items[1].source, paths[0]);
        reopened.execute_reserved_moves(&ctx);
        wait(&mut reopened, |app| {
            !app.reserved_plan_running() && app.reserved_moves.job.is_none()
        });
        wait(&mut reopened, |app| app.changes.is_none());
        assert!(
            reopened
                .photos
                .iter()
                .any(|photo| photo.path.ends_with("first.jpg"))
        );
        assert_eq!(
            reopened
                .reserved_moves
                .store
                .as_ref()
                .unwrap()
                .records
                .len(),
            3
        );
        assert!(!paths[0].exists());
        assert!(paths[1..].iter().all(|path| path.is_file()));
        assert_eq!(
            fs::read(destination.join("exists.jpg")).unwrap(),
            b"already present"
        );
        assert_eq!(fs::read(destination.join("first.xmp")).unwrap(), b"sidecar");
        assert!(!input.join("first.xmp").exists());

        fs::create_dir(&offline).unwrap();
        reopened.prepare_reserved_moves(&ctx);
        wait(&mut reopened, |app| app.reserved_moves.job.is_none());
        for row in &mut reopened.reserved_moves.preview.as_mut().unwrap().rows {
            row.included = row.source == paths[1];
        }
        reopened.execute_reserved_moves(&ctx);
        wait(&mut reopened, |app| {
            !app.reserved_plan_running() && app.reserved_moves.job.is_none()
        });
        assert!(offline.join("offline.jpg").is_file());
        assert_eq!(
            reopened
                .reserved_moves
                .store
                .as_ref()
                .unwrap()
                .records
                .len(),
            2
        );
        drop(reopened);
        for _ in 0..2 {
            let report = crate::file_ops::execute(
                &state,
                crate::file_ops::Request::Undo,
                crate::file_ops::Options::default(),
            );
            assert!(report.error.is_none(), "{:?}", report.error);
        }
        assert!(paths.iter().all(|path| path.is_file()));
        assert_eq!(fs::read(input.join("first.xmp")).unwrap(), b"sidecar");
    }
}
