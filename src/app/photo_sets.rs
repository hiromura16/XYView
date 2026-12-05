use super::*;
use crate::file_ops::{
    PhotoSetAction, PhotoSetFile, PhotoSetKind, photo_set_files, photo_set_key, plan_photo_set,
};
use std::collections::hash_map::Entry;
use std::io;
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct PhotoSets {
    representatives: HashMap<String, usize>,
    counts: HashMap<usize, usize>,
    dialog: Option<Dialog>,
}

struct Dialog {
    seed: Arc<Path>,
    pending: Option<Receiver<io::Result<Vec<PhotoSetFile>>>>,
    rows: Vec<Row>,
    error: Option<String>,
    stars: u8,
    name: String,
    renaming: bool,
}

struct Row {
    file: PhotoSetFile,
    selected: bool,
}

impl PhotoSets {
    pub fn clear_cards(&mut self) {
        self.representatives.clear();
        self.counts.clear();
    }

    pub fn count(&self, index: usize) -> usize {
        self.counts.get(&index).copied().unwrap_or(1)
    }

    fn add_card(&mut self, photos: &[Photo], index: usize) -> bool {
        let Some(key) = photo_set_key(&photos[index].path) else {
            return true;
        };
        match self.representatives.entry(key) {
            Entry::Occupied(entry) => {
                *self.counts.entry(*entry.get()).or_insert(1) += 1;
                false
            }
            Entry::Vacant(entry) => {
                entry.insert(index);
                true
            }
        }
    }

    pub fn dismiss(&mut self) -> bool {
        self.dialog.take().is_some()
    }

    pub fn visible(&self) -> bool {
        self.dialog.is_some()
    }
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_photo_set(&mut self, ctx: &Context) {
        if !crate::qa::photo_set()
            || self.probe.is_none()
            || self.changes.is_some()
            || self.photos.len() != 4
            || self.order.len() != 2
            || !self
                .order
                .iter()
                .any(|&index| self.photo_sets.count(index) == 3)
        {
            return;
        }
        if !self.photo_sets.visible() {
            if let Some(index) = self
                .photos
                .iter()
                .position(|photo| photo.name == "sample.JPG")
            {
                self.open_photo_set(index, ctx);
            }
        } else if let Some(dialog) = &self.photo_sets.dialog
            && dialog.rows.len() == 5
            && dialog.selection().len() == 3
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "photo-set.png");
        }
    }

    pub(super) fn collapse_photo_sets(&self) -> bool {
        self.settings.collapse_photo_sets
            && self.enabled(Feature::PhotoSets)
            && self.archive_view.is_none()
    }

    pub(super) fn fold_photo_sets(&mut self, order: &mut Vec<usize>, rebuild: bool) {
        if rebuild {
            self.photo_sets.clear_cards();
        }
        if self.collapse_photo_sets() {
            order.retain(|&index| self.photo_sets.add_card(&self.photos, index));
        }
    }

    pub(super) fn set_photo_sets_collapsed(&mut self, collapsed: bool, ctx: &Context) {
        self.settings.collapse_photo_sets = collapsed;
        self.sort_and_filter();
        if !self.selected.is_empty() || self.preview.is_some() {
            let visible: std::collections::HashSet<_> = self.order.iter().copied().collect();
            let visible_index = |index: usize| {
                if visible.contains(&index) {
                    Some(index)
                } else {
                    photo_set_key(&self.photos[index].path)
                        .and_then(|key| self.photo_sets.representatives.get(&key).copied())
                }
            };
            self.selected = self
                .selected
                .iter()
                .copied()
                .filter_map(visible_index)
                .collect();
            self.preview = self.preview.and_then(visible_index);
            self.anchor = self.anchor.and_then(visible_index);
        }
        self.prioritize_view();
        self.persist();
        ctx.request_repaint();
    }

    pub(super) fn can_open_photo_set(&self, index: usize) -> bool {
        self.enabled(Feature::PhotoSets)
            && self.archive_view.is_none()
            && photo_set_key(&self.photos[index].path).is_some()
    }

    pub(super) fn open_photo_set(&mut self, index: usize, ctx: &Context) {
        if !self.can_open_photo_set(index)
            || self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.slideshow_mode)
        {
            return;
        }
        let seed = Arc::clone(&self.photos[index].path);
        let (send, receive) = mpsc::sync_channel(1);
        let name = seed
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let stars = self.library.marks(&seed).map_or(0, |marks| marks.stars);
        self.photo_sets.dialog = Some(Dialog {
            seed: seed.clone(),
            pending: Some(receive),
            rows: Vec::new(),
            error: None,
            stars,
            name,
            renaming: false,
        });
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(photo_set_files(&seed));
            ctx.request_repaint();
        });
    }

    fn update_photo_set(&mut self) {
        let Some(dialog) = &mut self.photo_sets.dialog else {
            return;
        };
        let Some(pending) = &dialog.pending else {
            return;
        };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(io::Error::other("写真の組を読み込めませんでした"))
            }
        };
        dialog.pending = None;
        match result {
            Ok(files) => {
                let raw_count = files
                    .iter()
                    .filter(|file| file.kind == PhotoSetKind::Raw)
                    .count();
                let jpeg_count = files
                    .iter()
                    .filter(|file| file.kind == PhotoSetKind::Jpeg)
                    .count();
                dialog.rows = files
                    .into_iter()
                    .map(|file| {
                        let selected = file.path.as_path() == dialog.seed.as_ref()
                            || match file.kind {
                                PhotoSetKind::Raw => raw_count == 1,
                                PhotoSetKind::Jpeg => jpeg_count == 1,
                                PhotoSetKind::Xmp => true,
                            };
                        Row { file, selected }
                    })
                    .collect();
            }
            Err(error) => dialog.error = Some(error.to_string()),
        }
    }

    pub(super) fn photo_set_ui(&mut self, ctx: &Context) {
        if self.photo_sets.visible() && !self.enabled(Feature::PhotoSets) {
            self.photo_sets.dismiss();
            return;
        }
        self.update_photo_set();
        let Some(dialog) = &self.photo_sets.dialog else {
            return;
        };
        let mut stars = dialog.stars;
        let can_rate = self.enabled(Feature::Rating);
        let can_rename = self.enabled(Feature::FileRename) && self.file_action_ready();
        let can_move = self.enabled(Feature::FileMove) && self.file_action_ready();
        let can_history = self.enabled(Feature::FileHistory);
        let mut apply_stars = false;
        let mut show_photo = None;
        let mut edit_name = false;
        let mut move_files = false;
        let mut open_history = false;
        let mut open = true;
        egui::Window::new("写真の組")
            .open(&mut open)
            .default_width(580.0)
            .max_width((ctx.content_rect().width() - 24.0).max(360.0))
            .show(ctx, |ui| {
                let Some(dialog) = &self.photo_sets.dialog else {
                    return;
                };
                if dialog.pending.is_some() {
                    ui.spinner();
                    return;
                }
                if let Some(error) = &dialog.error {
                    ui.label(RichText::new(error).color(accent_color()));
                    if dialog.rows.is_empty() {
                        return;
                    }
                }
                ui.horizontal(|ui| {
                    ui.strong(
                        dialog
                            .seed
                            .file_stem()
                            .unwrap_or_default()
                            .to_string_lossy(),
                    );
                    if can_rate {
                        self.rating_editor(ui, &mut stars);
                    }
                });
                let dialog = self
                    .photo_sets
                    .dialog
                    .as_mut()
                    .expect("the photo set window is open");
                let eligible = dialog.checked_paths();
                let can_open_variant = !self.review.active;
                egui::ScrollArea::vertical().max_height(290.0).show_rows(
                    ui,
                    26.0,
                    dialog.rows.len(),
                    |ui, range| {
                        for row in &mut dialog.rows[range] {
                            ui.horizontal(|ui| {
                                let attachment_selected = row
                                    .file
                                    .attachment
                                    .as_ref()
                                    .is_none_or(|path| eligible.contains(path));
                                ui.add_enabled(
                                    attachment_selected,
                                    egui::Checkbox::new(&mut row.selected, ""),
                                );
                                ui.label(RichText::new(row.file.kind.label()).color(muted_text()));
                                let name = row
                                    .file
                                    .path
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy();
                                ui.add(egui::Label::new(name).truncate())
                                    .on_hover_text(row.file.path.display().to_string());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if can_open_variant
                                        && row.file.kind != PhotoSetKind::Xmp
                                        && ui.small_button("表示").clicked()
                                    {
                                        show_photo = Some(row.file.path.clone());
                                    }
                                    ui.label(
                                        RichText::new(size_text(row.file.bytes))
                                            .color(muted_text()),
                                    )
                                    .on_hover_text(format!("{} B", row.file.bytes));
                                });
                            });
                        }
                    },
                );
                let total = dialog
                    .rows
                    .iter()
                    .map(|row| row.file.bytes)
                    .fold(0, u64::saturating_add);
                let selection = dialog.selection();
                let selected = selection.len();
                let selected_bytes = selection
                    .iter()
                    .map(|file| file.bytes)
                    .fold(0, u64::saturating_add);
                ui.label(format!(
                    "選択 {selected} / {} 件 · {} / {}",
                    dialog.rows.len(),
                    size_text(selected_bytes),
                    size_text(total)
                ));
                ui.horizontal_wrapped(|ui| {
                    if can_rate {
                        let label = if stars == 0 {
                            "選択の星を消す".to_owned()
                        } else {
                            format!("選択に星{stars}を付ける")
                        };
                        apply_stars = ui
                            .add_enabled(selected > 0, egui::Button::new(label))
                            .clicked();
                    }
                    if can_rename
                        && ui
                            .add_enabled(selected > 0, egui::Button::new("まとめて改名…"))
                            .clicked()
                    {
                        dialog.renaming = true;
                    }
                    if can_move {
                        move_files = ui
                            .add_enabled(selected > 0, egui::Button::new("まとめて移動…"))
                            .clicked();
                    }
                    if can_history {
                        open_history = ui.small_button("ファイル操作履歴").clicked();
                    }
                });
                if dialog.renaming {
                    ui.horizontal(|ui| {
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut dialog.name)
                                .hint_text("組の新しい名前"),
                        );
                        self.keyboard_editing |= response.has_focus();
                        edit_name = ui
                            .add_enabled(
                                can_rename && selected > 0,
                                egui::Button::new("改名前後を確認"),
                            )
                            .clicked();
                    });
                }
            });
        if !open {
            self.photo_sets.dismiss();
            return;
        }
        if let Some(dialog) = &mut self.photo_sets.dialog {
            dialog.stars = stars;
        }
        if apply_stars {
            self.apply_photo_set_rating(stars);
        }
        if let Some(path) = show_photo {
            self.show_photo_set_member(&path);
        }
        if open_history {
            self.open_photo_set_history(ctx);
        }
        if edit_name && let Some(dialog) = &self.photo_sets.dialog {
            self.plan_photo_set_change(PhotoSetAction::Rename(dialog.name.trim().to_owned()), ctx);
        }
        if move_files
            && let Some(folder) = rfd::FileDialog::new()
                .set_title("写真の組の移動先")
                .pick_folder()
        {
            self.plan_photo_set_change(PhotoSetAction::Move(folder), ctx);
        }
    }

    fn apply_photo_set_rating(&mut self, stars: u8) {
        let Some(dialog) = &self.photo_sets.dialog else {
            return;
        };
        for file in dialog.selection() {
            let mut marks = self.library.marks(&file.path).cloned().unwrap_or_default();
            marks.stars = stars;
            self.library.update(&file.path, marks);
        }
        self.marks_changed();
    }

    fn show_photo_set_member(&mut self, path: &Path) {
        let Some(index) = self
            .photos
            .iter()
            .position(|photo| photo.path.as_ref() == path)
        else {
            if let Some(dialog) = &mut self.photo_sets.dialog {
                dialog.error = Some("このファイルを一覧に表示する設定を確認してください".into());
            }
            return;
        };
        let mut sequence = self.order.clone();
        if !sequence.contains(&index) {
            let representative =
                photo_set_key(path).and_then(|key| self.photo_sets.representatives.get(&key));
            if let Some(position) = representative
                .and_then(|representative| sequence.iter().position(|item| item == representative))
            {
                sequence[position] = index;
            } else {
                sequence.push(index);
            }
        }
        self.photo_sets.dismiss();
        self.open_viewer(index, sequence);
    }

    fn plan_photo_set_change(&mut self, action: PhotoSetAction, ctx: &Context) {
        if let Some(dialog) = &self.photo_sets.dialog {
            let files = dialog.selection().into_iter().cloned().collect::<Vec<_>>();
            if files.is_empty() {
                return;
            }
            self.photo_sets.dismiss();
            self.prepare_photo_set_action(ctx, move || plan_photo_set(&files, action));
        }
    }
}

impl Dialog {
    fn checked_paths(&self) -> BTreeSet<PathBuf> {
        self.rows
            .iter()
            .filter(|row| row.selected && row.file.kind != PhotoSetKind::Xmp)
            .map(|row| row.file.path.clone())
            .collect()
    }

    fn selection(&self) -> Vec<&PhotoSetFile> {
        let photos = self.checked_paths();
        self.rows
            .iter()
            .filter_map(|row| {
                (row.selected
                    && !photos.is_empty()
                    && row
                        .file
                        .attachment
                        .as_ref()
                        .is_none_or(|part| photos.contains(part)))
                .then_some(&row.file)
            })
            .collect()
    }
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
    use crate::file_ops::{Options, Request, execute};
    use std::fs;

    #[test]
    fn photo_set_combines_cards_and_applies_rating_and_file_history_to_selected_members() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let source = temp.path().join("source");
        let destination = temp.path().join("destination");
        let unrelated = temp.path().join("another");
        for path in [&source, &destination, &unrelated] {
            fs::create_dir(path).unwrap();
        }
        let files = ["a.ARW", "a.NEF", "a.JPG", "a.xmp", "a.JPG.xmp", "a.NEF.xmp"];
        for name in files {
            fs::write(source.join(name), name).unwrap();
        }
        fs::write(unrelated.join("a.JPG"), b"another photo").unwrap();
        let paths = [
            source.join("a.ARW"),
            source.join("a.NEF"),
            source.join("a.JPG"),
            unrelated.join("a.JPG"),
        ];
        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        for (i, path) in paths.iter().enumerate() {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            app.photos.push(Photo {
                name: name.clone(),
                search_name: name,
                path: Arc::from(path.as_path()),
                video: false,
                raw: i < 2,
                pdf: false,
                hdr: None,
                extra: None,
            });
        }
        app.sort_and_filter();
        assert_eq!(app.order.len(), 4);
        app.preview = Some(2);
        app.selected.insert(2);
        app.set_photo_sets_collapsed(true, &ctx);
        assert_eq!(app.order, [0, 3]);
        assert_eq!(app.preview, Some(0));
        assert_eq!(app.selected, BTreeSet::from([0]));
        app.open_photo_set(2, &ctx);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.photo_sets.dialog.as_ref().unwrap().pending.is_some() && Instant::now() < deadline
        {
            app.update_photo_set();
            std::thread::sleep(Duration::from_millis(5));
        }
        let dialog = app.photo_sets.dialog.as_mut().unwrap();
        assert_eq!(dialog.rows.len(), 6);
        assert_eq!(dialog.selection().len(), 3);
        dialog
            .rows
            .iter_mut()
            .find(|row| row.file.path == paths[0])
            .unwrap()
            .selected = true;
        let selection: Vec<_> = dialog.selection().into_iter().cloned().collect();
        assert_eq!(selection.len(), 4);
        assert_eq!(selection.iter().map(|file| file.bytes).sum::<u64>(), 24);
        app.apply_photo_set_rating(4);
        assert_eq!(app.library.marks(&paths[0]).unwrap().stars, 4);
        assert_eq!(app.library.marks(&paths[2]).unwrap().stars, 4);
        assert!(app.library.marks(&paths[1]).is_none());
        assert!(app.library.marks(&paths[3]).is_none());

        let rename = plan_photo_set(&selection, PhotoSetAction::Rename("採用".into())).unwrap();
        let report = execute(&state, Request::Apply(rename), Options::default());
        assert!(report.error.is_none(), "{:?}", report.error);
        assert!(source.join("a.NEF").is_file());
        assert!(source.join("a.NEF.xmp").is_file());
        assert_eq!(fs::read(source.join("採用.JPG.xmp")).unwrap(), b"a.JPG.xmp");
        let moved_files = photo_set_files(&source.join("採用.JPG")).unwrap();
        let movement =
            plan_photo_set(&moved_files, PhotoSetAction::Move(destination.clone())).unwrap();
        let report = execute(&state, Request::Apply(movement), Options::default());
        assert!(report.error.is_none(), "{:?}", report.error);
        assert_eq!(report.changes.len(), 4);
        assert!(destination.join("採用.JPG.xmp").is_file());
        for _ in 0..2 {
            let report = execute(&state, Request::Undo, Options::default());
            assert!(report.error.is_none(), "{:?}", report.error);
            assert_eq!(report.changes.len(), 4);
        }
        for name in files {
            assert_eq!(fs::read(source.join(name)).unwrap(), name.as_bytes());
        }
        app.set_photo_sets_collapsed(false, &ctx);
        assert_eq!(app.order.len(), 4);
    }
}
