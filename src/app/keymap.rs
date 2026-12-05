use super::*;
use crate::shortcuts::{self, Action, Binding};

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    query: String,
    capture: Option<Action>,
    conflict: Option<(Action, Binding, Action)>,
    reset_all: bool,
}

impl Browser {
    pub(super) fn open_keymap(&mut self) {
        self.keymap.open = true;
    }

    pub(super) fn shortcut_hint(&self, action: Action) -> String {
        if self.enabled(Feature::Keyboard) {
            action
                .binding(&self.settings.shortcuts)
                .map_or_else(String::new, Binding::label)
        } else {
            String::new()
        }
    }

    pub(super) fn keymap_ui(&mut self, ctx: &Context) {
        if !self.keymap.open {
            return;
        }
        let mut open = true;
        let mut change = None;
        let mut reset = false;
        let mut select = None;
        egui::Window::new("ショートカット")
            .open(&mut open)
            .default_width(650.0)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.keymap.query)
                            .hint_text("操作名またはキーで検索")
                            .desired_width(230.0),
                    );
                    if ui.small_button("クリア").clicked() {
                        self.keymap.query.clear();
                    }
                    if ui.small_button("すべて初期値に戻す…").clicked() {
                        self.keymap.reset_all = true;
                    }
                });
                if let Some(action) = self.keymap.capture {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            accent_color(),
                            format!("「{}」に割り当てるキーを押してください", action.label()),
                        );
                        if ui.small_button("キャンセル").clicked() {
                            self.keymap.capture = None;
                        }
                    });
                }
                if let Some((action, key, other)) = self.keymap.conflict {
                    ui.label(format!(
                        "{} は「{}」で使われています",
                        key.label(),
                        other.label()
                    ));
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button(format!("「{}」に割り当てる", action.label()))
                            .clicked()
                        {
                            change = Some((action, Some(key)));
                            self.keymap.conflict = None;
                        }
                        if ui.small_button("キャンセル").clicked() {
                            self.keymap.conflict = None;
                        }
                    });
                }
                if self.keymap.reset_all {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("すべての操作を初期値に戻します。");
                        if ui.button("初期値に戻す").clicked() {
                            reset = true;
                            self.keymap.reset_all = false;
                        }
                        if ui.small_button("キャンセル").clicked() {
                            self.keymap.reset_all = false;
                        }
                    });
                }
                let query = self.keymap.query.trim().to_lowercase().replace('＋', "+");
                let idle = self.keymap.capture.is_none()
                    && self.keymap.conflict.is_none()
                    && !self.keymap.reset_all;
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 170.0).max(180.0))
                    .show(ui, |ui| {
                        for &(group, actions) in shortcuts::GROUPS {
                            let entries: Vec<_> = actions
                                .iter()
                                .copied()
                                .filter_map(|action| {
                                    let binding = action.binding(&self.settings.shortcuts);
                                    let label =
                                        binding.map_or_else(|| "未割り当て".into(), Binding::label);
                                    if !query.is_empty()
                                        && !action.label().contains(&query)
                                        && !group.contains(&query)
                                        && !label.to_lowercase().replace('＋', "+").contains(&query)
                                    {
                                        return None;
                                    }
                                    Some((action, binding, label))
                                })
                                .collect();
                            if entries.is_empty() {
                                continue;
                            }
                            ui.strong(group);
                            egui::Grid::new(egui::IdSalt::new(("shortcut-table", group)))
                                .striped(true)
                                .show(ui, |ui| {
                                    for (action, binding, key) in entries {
                                        ui.label(action.label());
                                        ui.monospace(key);
                                        if ui.add_enabled(idle, egui::Button::new("変更")).clicked()
                                        {
                                            select = Some(action);
                                        }
                                        if ui
                                            .add_enabled(
                                                idle && binding.is_some(),
                                                egui::Button::new("解除"),
                                            )
                                            .clicked()
                                        {
                                            change = Some((action, None));
                                        }
                                        let initial = action.default_binding();
                                        if ui
                                            .add_enabled(
                                                idle && binding != Some(initial),
                                                egui::Button::new("初期値"),
                                            )
                                            .clicked()
                                        {
                                            select = None;
                                            self.propose_binding(action, initial);
                                        }
                                        ui.end_row();
                                    }
                                });
                            ui.separator();
                        }
                    });
            });
        self.keymap.open = open;
        if let Some(action) = select {
            self.keymap.capture = Some(action);
        }
        if let Some((action, binding)) = change {
            self.apply_binding(action, binding);
        }
        if reset {
            self.settings.shortcuts.clear();
            self.persist();
        }
        if !open {
            self.keymap.capture = None;
            self.keymap.conflict = None;
            self.keymap.reset_all = false;
        }
    }

    fn propose_binding(&mut self, action: Action, key: Binding) {
        self.keymap.capture = None;
        if let Some(other) = Action::actions()
            .find(|&other| other != action && other.binding(&self.settings.shortcuts) == Some(key))
        {
            self.keymap.conflict = Some((action, key, other));
        } else {
            self.apply_binding(action, Some(key));
        }
    }

    fn apply_binding(&mut self, action: Action, binding: Option<Binding>) {
        shortcuts::replace(&mut self.settings.shortcuts, action, binding);
        self.persist();
    }

    pub(super) fn update_shortcuts(&mut self, ctx: &Context) {
        self.accept_dropped_files(ctx);
        if self.keymap.open {
            if let Some(action) = self.keymap.capture
                && let Some(key) = ctx.input_mut(|input| {
                    let key = input
                        .events
                        .iter()
                        .filter_map(Binding::event)
                        .find(|(_, repeat)| !repeat)
                        .map(|(key, _)| key);
                    if key.is_some() {
                        input.events.retain(|event| {
                            !matches!(event, egui::Event::Key { .. } | egui::Event::Text(_))
                        });
                    }
                    key
                })
            {
                self.propose_binding(action, key);
            }
            return;
        }
        if !self.enabled(Feature::Keyboard) {
            return;
        }
        let typing = self.keyboard_editing;
        let pressed =
            ctx.input(|input| {
                let mut actions = input.events.iter().filter_map(Binding::event).filter_map(
                    |(binding, repeated)| {
                        Action::actions().find(|&action| {
                            action.binding(&self.settings.shortcuts) == Some(binding)
                                && (!repeated || action.repeats())
                                && (!typing
                                    || action == Action::Help
                                        && binding == Action::Help.default_binding())
                        })
                    },
                );
                let first = actions.next();
                if self.viewer.is_some()
                    && first != Some(Action::Quarantine)
                    && actions.any(|action| action == Action::Quarantine)
                {
                    Some(Action::Quarantine)
                } else {
                    first
                }
            });
        if let Some(action) = pressed
            && (action != Action::Close || !egui::Popup::is_any_open(ctx))
        {
            self.run_shortcut(action, ctx);
        }
    }

    pub(super) fn run_shortcut(&mut self, action: Action, ctx: &Context) {
        use Action::*;
        #[cfg(windows)]
        if self.viewer_delete_pending() || self.delete_confirmation_open() {
            return;
        }
        if action == Help {
            self.help_open = !self.help_open;
            return;
        }
        if action == Close {
            #[cfg(windows)]
            if !self.help_open
                && (self.reserved_moves.dismiss()
                    || self.photo_sets.dismiss()
                    || self.jpeg_transform.dismiss()
                    || self.embedded_preview.dismiss()
                    || self.dismiss_file_history())
            {
                return;
            }
            if self.help_open {
                self.help_open = false;
            } else if self.settings_open {
                self.settings_open = false;
            } else if self.export_dialog {
                self.export_dialog = false;
            } else if self.editing_photo() {
                self.close_photo_editor();
            } else {
                #[cfg(windows)]
                if self.review.cancel_preparation() {
                    return;
                }
                self.waiting_slideshow = None;
                if self.comparison.is_some() {
                    self.close_comparison(ctx);
                } else if self.viewer.is_some() {
                    self.close_viewer(ctx);
                } else {
                    self.clear_selection();
                }
                self.prioritize_view();
            }
            return;
        }
        if self.help_open {
            return;
        }
        #[cfg(windows)]
        if self.reserved_moves.visible()
            || self.photo_sets.visible()
            || self.jpeg_transform.visible()
            || self.embedded_preview.visible()
            || (action == Quarantine && self.file_history_visible())
        {
            return;
        }
        if action == Preferences {
            self.settings_open = !self.settings_open;
            return;
        }
        if self.settings_open || self.export_dialog {
            return;
        }
        #[cfg(windows)]
        if self.review.active && self.comparison.is_some() {
            return;
        }
        #[cfg(windows)]
        if self.review.waiting_after_removal && !matches!(action, Next | Previous) {
            return;
        }
        if self.editing_photo() {
            #[cfg(windows)]
            if self.enabled(Feature::EditClipboard) {
                match action {
                    CopyImage => self.copy_editor_image(ctx),
                    PasteImage => self.paste_editor_image(ctx),
                    _ => {}
                }
            }
            return;
        }
        let browser = self.viewer.is_none() && self.comparison.is_none();
        let viewer_index = self
            .viewer
            .as_ref()
            .map(|viewer| viewer.sequence[viewer.position]);
        match action {
            #[cfg(windows)]
            ReviewStart if browser => self.start_review(ctx),
            #[cfg(windows)]
            PhotoSet => {
                if let Some(index) = viewer_index
                    .or(self.preview)
                    .or_else(|| self.selected.first().copied())
                {
                    self.open_photo_set(index, ctx);
                }
            }
            #[cfg(windows)]
            ReviewProjects
                if browser
                    && self.enabled(Feature::ReviewQueue)
                    && self.enabled(Feature::ReviewProjects) =>
            {
                self.open_review_projects(ctx)
            }
            #[cfg(windows)]
            ReviewSaveProject => self.prompt_review_project_name(),
            #[cfg(windows)]
            ReviewKeep => self.review_mark(crate::settings::ReviewMark::Keep),
            #[cfg(windows)]
            ReviewHold => self.review_mark(crate::settings::ReviewMark::Hold),
            #[cfg(windows)]
            ReviewMove => self.review_move(ctx),
            #[cfg(windows)]
            ReviewReserveMove => self.review_reserve_move(ctx),
            #[cfg(windows)]
            ReviewReservedMoves => self.open_reserved_moves(ctx),
            OpenFolder => self.choose_folder(ctx),
            SaveViewSession => self.pick_session_file(true, ctx),
            OpenViewSession => self.pick_session_file(false, ctx),
            Address if browser && self.enabled(Feature::Address) => {
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("browser-address")))
            }
            QuickFilter if browser && self.enabled(Feature::FilenameFilter) => {
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("browser-filter")))
            }
            Refresh if browser && self.enabled(Feature::Refresh) => self.refresh(ctx),
            RefreshThumbnails if browser && self.enabled(Feature::RefreshThumbnails) => {
                if self.selected.is_empty() {
                    self.rebuild_folder_thumbnails(ctx);
                } else {
                    self.rebuild_selected_thumbnails(ctx);
                }
            }
            Back | Forward if browser && self.enabled(Feature::Navigation) => {
                self.go_history(if action == Back { -1 } else { 1 }, ctx)
            }
            Parent if browser && self.enabled(Feature::Navigation) => {
                if let Some(parent) = self
                    .list_path
                    .as_deref()
                    .or(self.folder.as_deref())
                    .and_then(Path::parent)
                    .map(Path::to_owned)
                {
                    self.open(parent, ctx);
                }
            }
            Favorite if browser && self.enabled(Feature::Favorites) => {
                if let Some(folder) = &self.folder {
                    if let Some(index) = self
                        .settings
                        .favorites
                        .iter()
                        .position(|path| path == folder)
                    {
                        self.settings.favorites.remove(index);
                    } else {
                        self.settings.favorites.push(folder.clone());
                    }
                    self.persist();
                }
            }
            OpenPreview if browser => {
                if let Some(position) = self
                    .preview
                    .and_then(|index| self.order.iter().position(|&item| item == index))
                {
                    self.open_photo(position);
                }
            }
            All | Invert if browser && self.enabled(Feature::Selection) => {
                let invert = action == Invert;
                if self.enabled(if invert {
                    Feature::InvertSelection
                } else {
                    Feature::SelectAll
                }) {
                    self.select_from_list(invert);
                }
            }
            Grid | Filmstrip | Details | ThumbnailDetails | Squares | Tight if browser => {
                self.shortcut_view(action)
            }
            PreviewPane | InfoPane | FolderTree if browser => {
                let feature = match action {
                    PreviewPane => Feature::Preview,
                    InfoPane => Feature::Info,
                    _ => Feature::FolderTree,
                };
                let enable = !self.enabled(feature);
                if enable
                    && feature != Feature::FolderTree
                    && self.settings.layout == LayoutMode::Gallery
                {
                    self.settings.layout = LayoutMode::ThreePane;
                }
                self.update_features(ctx, &[(feature, enable)]);
                self.persist();
            }
            Compare if browser && self.enabled(Feature::Compare) => self.open_comparison(),
            Advanced if browser && self.enabled(Feature::AdvancedSearch) => {
                self.advanced.open = true
            }
            #[cfg(windows)]
            Ocr if browser && self.enabled(Feature::OcrSearch) => self.ocr.open = true,
            Unrated | Star1 | Star2 | Star3 | Star4 | Star5 | Check => {
                self.shortcut_marks(action, viewer_index)
            }
            Play => {
                if self
                    .viewer
                    .as_ref()
                    .is_some_and(|viewer| !viewer.slideshow_mode)
                    && self.current_video_index().is_some()
                {
                    if let Some((_, player)) = &self.video_player {
                        player.toggle();
                    }
                } else {
                    self.start_slideshow(ctx);
                }
            }
            Next | Previous if viewer_index.is_some() => {
                self.step(if action == Next { 1 } else { -1 }, false)
            }
            #[cfg(windows)]
            PreviousPage | NextPage if self.enabled(Feature::DocumentPages) => {
                self.change_document_page(ctx, if action == NextPage { 1 } else { -1 });
            }
            First | Last if self.enabled(Feature::ViewerJump) => {
                if let Some(viewer) = &self.viewer {
                    let target = if action == First {
                        0
                    } else {
                        viewer.sequence.len() - 1
                    };
                    self.step(target as isize - viewer.position as isize, false);
                }
            }
            Enlarge | Shrink => {
                let up = action == Enlarge;
                let tick = if up { 1.0 } else { -1.0 };
                if viewer_index.is_some()
                    && self.current_video_index().is_none()
                    && self.enabled(Feature::Zoom)
                {
                    let zoom = self.zoom_step();
                    if let Some(viewer) = &mut self.viewer {
                        viewer.zoom = zoom.apply(viewer.zoom, tick, 1.24).clamp(1.0, 30.0);
                    }
                } else if browser {
                    let step = if up { 1 } else { -1 };
                    let mode = self.effective_mode();
                    if mode == Some(ViewMode::ThumbnailDetails) && self.enabled(Feature::TileSize) {
                        self.settings.detail_thumbnail_edge = (self.settings.detail_thumbnail_edge
                            * 1.16_f32.powf(tick))
                        .round()
                        .clamp(
                            crate::settings::MIN_DETAIL_THUMBNAIL_EDGE,
                            crate::settings::MAX_DETAIL_THUMBNAIL_EDGE,
                        );
                        self.persist();
                    } else if mode == Some(ViewMode::Grid)
                        && self.enabled(Feature::TileColumns)
                        && self.thumbnail_sizing() == crate::settings::TileSizing::Columns
                    {
                        self.settings.grid.columns = self
                            .settings
                            .grid
                            .columns
                            .saturating_add_signed(-step)
                            .clamp(1, crate::settings::MAX_TILE_COLUMNS);
                        self.persist();
                    } else if self.enabled(Feature::TileSize) {
                        self.settings.tile_width = (self.settings.tile_width * 1.16_f32.powf(tick))
                            .round()
                            .clamp(
                                crate::settings::MIN_TILE_WIDTH,
                                crate::settings::MAX_TILE_WIDTH,
                            );
                        self.persist();
                    }
                }
            }
            Fit | ActualPixels
                if viewer_index.is_some()
                    && self.current_video_index().is_none()
                    && (action == Fit || self.enabled(Feature::OriginalPixels)) =>
            {
                if let Some(viewer) = &mut self.viewer {
                    viewer.fit = if action == Fit {
                        FitMode::Window
                    } else {
                        FitMode::Pixels
                    };
                    viewer.zoom = 1.0;
                    viewer.pan = Vec2::ZERO;
                }
            }
            RotateLeft | RotateRight
                if self.current_video_index().is_none() && self.enabled(Feature::RotateView) =>
            {
                if let Some(viewer) = &mut self.viewer {
                    viewer.quarter_turns =
                        (viewer.quarter_turns + if action == RotateLeft { 3 } else { 1 }) % 4;
                    viewer.pan = Vec2::ZERO;
                }
            }
            #[cfg(windows)]
            Quarantine if viewer_index.is_some() => self.delete_displayed_file(ctx),
            #[cfg(windows)]
            Paste if browser && self.paste_similar_reference(ctx) => {}
            #[cfg(windows)]
            Cut | Copy | Paste | Rename | BatchRename | UndoFiles | History | Quarantine
                if browser =>
            {
                self.file_shortcut(action, ctx)
            }
            OpenList if browser && self.enabled(Feature::OpenFileList) => {
                self.choose_file_list(ctx)
            }
            Edit => {
                if let Some(index) = viewer_index.or(self.preview) {
                    self.open_photo_editor(index, ctx);
                }
            }
            #[cfg(windows)]
            LosslessJpeg => self.jpeg_transform_shortcut(viewer_index, ctx),
            #[cfg(windows)]
            EmbeddedPreview => self.embedded_preview_shortcut(viewer_index, ctx),
            Export if browser && self.enabled(Feature::Export) && !self.selected.is_empty() => {
                self.export_dialog = true
            }
            #[cfg(windows)]
            BatchConvert if browser && self.enabled(Feature::BatchConvert) => {
                self.open_batch_convert()
            }
            #[cfg(windows)]
            MediaImport if browser && self.enabled(Feature::MediaImport) => {
                self.open_media_import()
            }
            #[cfg(windows)]
            FileTimestamps
                if browser
                    && self.enabled(Feature::FileTimestamps)
                    && !self.selected.is_empty() =>
            {
                self.open_timestamp_editor()
            }
            #[cfg(windows)]
            OpenZip if browser && self.enabled(Feature::ArchiveBrowse) => self.pick_archive(ctx),
            #[cfg(windows)]
            NewFromClipboard
                if self.enabled(Feature::EditClipboard) && self.enabled(Feature::ImageEditor) =>
            {
                self.new_from_image_clipboard(ctx)
            }
            #[cfg(windows)]
            Print
                if self.enabled(Feature::PhotoPrint)
                    && self.current_video_index().is_none()
                    && (viewer_index.is_some() || browser && !self.selected.is_empty()) =>
            {
                self.open_printing(viewer_index)
            }
            _ => {}
        }
    }

    fn shortcut_view(&mut self, action: Action) {
        use Action::*;
        if action == ThumbnailDetails {
            if !self.enabled(Feature::ThumbnailDetails) {
                return;
            }
            self.settings.mode = ViewMode::ThumbnailDetails;
        } else if action == Details {
            if !self.enabled(Feature::Details) {
                return;
            }
            self.settings.mode = ViewMode::Details;
        } else if self.enabled(Feature::Thumbnails) {
            self.settings.mode = if action == Filmstrip {
                ViewMode::Filmstrip
            } else {
                ViewMode::Grid
            };
            if self.enabled(Feature::GridStyles) {
                match action {
                    Grid => self.settings.grid.style = crate::settings::GridStyle::Cards,
                    Squares => self.settings.grid.style = crate::settings::GridStyle::Square,
                    Tight => self.settings.grid.style = crate::settings::GridStyle::Tight,
                    _ => {}
                }
            }
        } else {
            return;
        }
        self.persist();
        self.prioritize_view();
    }

    pub(super) fn shortcut_marks(&mut self, action: Action, viewer: Option<usize>) {
        let rating = action.rating();
        if !self.enabled(if rating.is_some() {
            Feature::Rating
        } else {
            Feature::Check
        }) {
            return;
        }
        let selected = if let Some(index) = viewer {
            vec![index]
        } else if self.selected.is_empty() {
            self.preview.into_iter().collect()
        } else {
            self.selected.iter().copied().collect()
        };
        if selected.is_empty() {
            return;
        }
        let checked = selected.iter().any(|&index| {
            self.library
                .marks(&self.photos[index].path)
                .is_none_or(|marks| !marks.checked)
        });
        for index in selected {
            let path = &self.photos[index].path;
            let mut marks = self.library.marks(path).cloned().unwrap_or_default();
            if let Some(stars) = rating {
                marks.stars = stars;
            } else {
                marks.checked = checked;
            }
            self.library.update(path, marks);
        }
        self.marks_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn customized_key_reaches_the_normal_browser_dispatcher() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let mut browser = Browser::with_state(&ctx, None, Some(temp.path().to_owned()));
        shortcuts::replace(
            &mut browser.settings.shortcuts,
            Action::Help,
            Some(Action::Refresh.default_binding()),
        );
        let press = |browser: &mut Browser, key| {
            let input = egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| browser.update_shortcuts(ui.ctx()));
        };
        press(&mut browser, Key::F1);
        assert!(!browser.help_open);
        press(&mut browser, Key::F5);
        assert!(browser.help_open);
        shortcuts::replace(&mut browser.settings.shortcuts, Action::Help, None);
        press(&mut browser, Key::F5);
        assert!(browser.help_open);
    }
}
