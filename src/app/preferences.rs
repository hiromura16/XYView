use super::*;
use crate::settings::{
    CACHE_SETTINGS, CONTROL_SETTINGS, FILE_SETTINGS, KEY_SETTINGS, MARKS_SETTINGS, SLIDES_SETTINGS,
    STORAGE_SETTINGS, StartupFolder, StartupViewer, VIEWER_SETTINGS,
};

impl Browser {
    pub(super) fn preferences(&mut self, ctx: &Context) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        let mut updates = Vec::new();
        let width = (ctx.content_rect().width() - 32.0).clamp(228.0, 780.0);
        let height = (ctx.content_rect().height() - 168.0).clamp(130.0, 530.0);
        egui::Window::new("機能設定")
            .open(&mut open)
            .default_width(width)
            .default_pos(ctx.content_rect().center() - vec2(width, height + 74.0) * 0.5)
            .min_width(228.0)
            .max_width(width)
            .collapsible(false)
            .show(ctx, |ui| {
                let changed = self.settings_search(ui);
                ui.add_space(5.0);
                let wide = ui.available_width() >= 570.0;
                if wide {
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(
                            vec2(180.0, height),
                            Layout::top_down(Align::Min),
                            |ui| {
                                self.settings_category_list(ui, height);
                            },
                        );
                        ui.separator();
                        self.settings_page(ui, height, changed, &mut updates);
                    });
                } else {
                    egui::ComboBox::from_id_salt("settings-category-menu")
                        .selected_text(self.settings_category)
                        .show_ui(ui, |ui| {
                            for &(category, _) in GROUPS {
                                if ui
                                    .selectable_value(
                                        &mut self.settings_category,
                                        category,
                                        category,
                                    )
                                    .clicked()
                                {
                                    self.settings_query.clear();
                                }
                            }
                        });
                    ui.separator();
                    self.settings_page(ui, height, changed, &mut updates);
                }
            });
        self.settings_open = open;
        self.update_features(ctx, &updates);
        #[cfg(feature = "qa")]
        if crate::qa::settings_page().is_some()
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "settings.png");
        }
    }

    fn settings_search(&mut self, ui: &mut Ui) -> bool {
        ui.horizontal(|ui| {
            let (icon, _) = ui.allocate_exact_size(vec2(19.0, 24.0), Sense::hover());
            icons::Icon::Search.paint(ui.painter(), icon.center(), muted_text());
            let query = ui.add(
                egui::TextEdit::singleline(&mut self.settings_query)
                    .hint_text("すべてのカテゴリから設定を検索")
                    .desired_width((ui.available_width() - 38.0).max(125.0)),
            );
            self.keyboard_editing |= query.has_focus();
            if !self.settings_query.is_empty()
                && icons::Icon::Clear
                    .button(ui, "検索をクリア", vec2(24.0, 24.0), true, false)
                    .clicked()
            {
                self.settings_query.clear();
                query.request_focus();
                true
            } else {
                query.changed()
            }
        })
        .inner
    }

    fn settings_category_list(&mut self, ui: &mut Ui, height: f32) {
        ui.set_width(180.0);
        egui::ScrollArea::vertical()
            .id_salt("settings-categories")
            .max_height(height)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for &(category, _) in GROUPS {
                    let active =
                        self.settings_query.trim().is_empty() && category == self.settings_category;
                    let label = RichText::new(category).color(if active {
                        accent_color()
                    } else {
                        text_ink()
                    });
                    if ui
                        .add(
                            egui::Button::new(label)
                                .min_size(vec2(171.0, 24.0))
                                .frame_when_inactive(active)
                                .selected(active),
                        )
                        .clicked()
                    {
                        self.settings_category = category;
                        self.settings_query.clear();
                    }
                }
            });
    }

    fn settings_page(
        &mut self,
        ui: &mut Ui,
        height: f32,
        reset: bool,
        updates: &mut Vec<(Feature, bool)>,
    ) {
        let searching = !self.settings_query.trim().is_empty();
        let page = if searching {
            "検索結果"
        } else {
            self.settings_category
        };
        let search = help::Search::new(&self.settings_query);
        ui.vertical(|ui| {
            ui.set_min_width(ui.available_width());
            ui.heading(page);
            ui.add_space(5.0);
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("settings-page", page))
                .max_height(height - 34.0)
                .auto_shrink([false, false]);
            if reset {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show(ui, |ui| {
                let mut found = false;
                for &(category, entries) in GROUPS {
                    if !searching && category != self.settings_category {
                        continue;
                    }
                    let mut visible = entries
                        .iter()
                        .copied()
                        .filter(|&(feature, label)| {
                            !searching
                                || search.matches(
                                    category,
                                    label,
                                    feature.help(),
                                    feature.search_name(),
                                )
                        })
                        .peekable();
                    if visible.peek().is_none() {
                        continue;
                    }
                    if searching {
                        if found {
                            ui.separator();
                        }
                        if ui
                            .link(category)
                            .on_hover_text("このカテゴリの設定を開く")
                            .clicked()
                        {
                            self.settings_category = category;
                            self.settings_query.clear();
                        }
                    }
                    found = true;
                    self.settings_values(category, searching, ui);
                    for (feature, label) in visible {
                        ui.push_id(feature.search_name(), |ui| {
                            ui.horizontal(|ui| {
                                if ui
                                    .small_button("?")
                                    .on_hover_text(format!("{label}の使い方"))
                                    .clicked()
                                {
                                    self.open_help_topic(label);
                                }
                                let mut enabled = self.enabled(feature);
                                if ui
                                    .checkbox(&mut enabled, label)
                                    .on_hover_text(feature.help())
                                    .changed()
                                {
                                    updates.push((feature, enabled));
                                }
                            });
                            ui.add_space(3.0);
                        });
                    }
                    if category == CONTROL_SETTINGS && !searching {
                        ui.separator();
                        self.control_preferences(ui);
                    }
                }
                if !found {
                    ui.label("該当する設定がありません");
                }
            });
        });
    }

    fn settings_values(&mut self, category: &str, searching: bool, ui: &mut Ui) {
        match category {
            #[cfg(windows)]
            crate::settings::STREAM_DECK_SETTINGS => {
                if let Some(error) = self.stream_deck.error() {
                    ui.colored_label(accent_color(), error);
                }
            }
            crate::settings::APPEARANCE_SETTINGS => self.appearance_preferences(ui),
            KEY_SETTINGS => {
                if ui.button("ショートカットを変更…").clicked() {
                    self.open_keymap();
                }
            }
            #[cfg(windows)]
            crate::settings::QUARANTINE_SETTINGS => self.quarantine_preferences(ui),
            CACHE_SETTINGS => self.thumbnail_cache_preferences(ui),
            STORAGE_SETTINGS => self.storage_preferences(ui),
            _ if searching => {}
            crate::settings::XMP_SETTINGS => self.xmp_sync_preferences(ui),
            FILE_SETTINGS
                if self.enabled(Feature::RelatedFiles) || self.enabled(Feature::SidecarEntries) =>
            {
                ui.label("関連ファイルの拡張子");
                let edit = ui
                    .text_edit_singleline(&mut self.settings.related_extensions)
                    .on_hover_text("コンマで区切ります。例 xmp, aae, dop");
                self.keyboard_editing |= edit.has_focus();
                if edit.changed() {
                    self.persist();
                }
                ui.separator();
            }
            VIEWER_SETTINGS => {
                let changed = self.zoom_carry_picker(ui) | self.extra_viewer_preferences(ui);
                if changed {
                    self.persist();
                }
                ui.separator();
            }
            #[cfg(windows)]
            crate::settings::REVIEW_SETTINGS if self.enabled(Feature::ReviewQueue) => {
                if self.review_advance_options(ui) {
                    self.persist();
                }
                ui.separator();
            }
            MARKS_SETTINGS => self.label_preferences(ui),
            SLIDES_SETTINGS if self.enabled(Feature::Slideshow) => {
                ui.strong("再生設定");
                let mut changed = self.slideshow_interval_slider(ui);
                if self.enabled(Feature::Repeat) {
                    changed |= ui.checkbox(&mut self.settings.repeat, "繰り返す").changed();
                }
                changed |= self.slideshow_preferences(ui);
                if changed {
                    self.persist();
                }
                ui.separator();
            }
            _ => {}
        }
    }

    pub(super) fn apply_thumbnail_cache_settings(&self, ctx: &Context) {
        self.thumbnail_cache.configure(
            crate::thumbnail_cache::Options::from_settings(&self.settings, self.state.as_deref()),
            ctx,
        );
    }

    fn storage_preferences(&mut self, ui: &mut Ui) {
        ui.strong("現在のプロファイル");
        ui.label(self.profile.as_deref().unwrap_or("標準"));
        if self.portable {
            ui.label("ポータブル起動中");
        }
        show_storage_path(ui, "設定と操作履歴の保存先", self.state.as_deref());

        if self.enabled(Feature::PortableSettings)
            && let Some(marker) = &self.portable_marker
        {
            let was_enabled = marker.is_file();
            let mut enabled = was_enabled;
            if ui
                .checkbox(&mut enabled, "引数なしの起動をポータブルにする")
                .changed()
            {
                let changed = if enabled {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(marker)
                        .map(drop)
                } else {
                    std::fs::remove_file(marker)
                };
                self.save_error = changed
                    .err()
                    .map(|error| format!("起動モードを保存できません ({error})"));
            }
            ui.label(
                RichText::new("ポータブル起動では実行ファイルの横にデータを保存します。")
                    .color(muted_text()),
            );
        }

        if self.enabled(Feature::CatalogLocation) {
            ui.separator();
            show_storage_path(ui, "現在のカタログの保存先", self.catalog_state.as_deref());
            let next = crate::launch::resolve_location(
                self.settings.catalog_location.as_deref(),
                self.state.as_deref(),
            );
            if next != self.catalog_state {
                show_storage_path(ui, "次回起動から使う保存先", next.as_deref());
            }
            if let Some(error) = &self.catalog_error {
                ui.colored_label(accent_color(), error);
            }
            let mut change = None;
            ui.horizontal_wrapped(|ui| {
                if ui.button("カタログの保存先を選ぶ…").clicked() {
                    let mut picker = rfd::FileDialog::new().set_title("カタログの保存先を選ぶ");
                    if let Some(current) = &next {
                        picker = picker.set_directory(current);
                    }
                    if let Some(folder) = picker.pick_folder() {
                        change = Some(Some(crate::launch::store_location(
                            &folder,
                            self.state.as_deref(),
                        )));
                    }
                }
                if ui
                    .add_enabled(
                        self.settings.catalog_location.is_some(),
                        egui::Button::new("標準の場所を使う"),
                    )
                    .clicked()
                {
                    change = Some(None);
                }
            });
            if let Some(choice) = change {
                self.settings.catalog_location = choice;
                self.persist();
            }
            ui.label(
                RichText::new(
                    "再起動して切り替えます。空のフォルダを選ぶと、新しいカタログで始まります。",
                )
                .color(muted_text()),
            );
        }
        if self.enabled(Feature::StartupOptions) {
            ui.separator();
            self.startup_preferences(ui);
        }
        #[cfg(windows)]
        {
            ui.separator();
            self.explorer_menu.show(
                ui,
                self.state.as_deref(),
                self.profile.as_deref(),
                self.portable,
            );
        }
        ui.separator();
    }

    fn startup_preferences(&mut self, ui: &mut Ui) {
        let previous = (self.settings.startup_location, self.settings.startup_viewer);
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("起動する場所");
            for (mode, label) in [
                (StartupFolder::Recent, "前回の場所"),
                (StartupFolder::Fixed, "指定したフォルダ"),
                (StartupFolder::Empty, "場所を開かない"),
            ] {
                ui.selectable_value(&mut self.settings.startup_location, mode, label);
            }
            if self.enabled(Feature::ViewSessions) {
                ui.selectable_value(
                    &mut self.settings.startup_location,
                    StartupFolder::Session,
                    "前回の閲覧セッション",
                );
            }
        });
        if self.settings.startup_location == StartupFolder::Fixed {
            let configured = self.settings.startup_folder.as_deref().and_then(|path| {
                crate::launch::resolve_location(Some(path), self.state.as_deref())
            });
            show_storage_path(ui, "起動時のフォルダ", configured.as_deref());
            if ui.button("起動時のフォルダを選ぶ…").clicked() {
                let mut picker = rfd::FileDialog::new().set_title("起動時に開くフォルダ");
                if let Some(folder) = configured.as_ref().or(self.folder.as_ref()) {
                    picker = picker.set_directory(folder);
                }
                if let Some(folder) = picker.pick_folder() {
                    self.settings.startup_folder = Some(crate::launch::store_location(
                        &folder,
                        self.state.as_deref(),
                    ));
                    changed = true;
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("画像ファイルからの起動");
            ui.selectable_value(
                &mut self.settings.startup_viewer,
                StartupViewer::Minimal,
                "最小ビューアー",
            );
            ui.selectable_value(
                &mut self.settings.startup_viewer,
                StartupViewer::Standard,
                "通常ビューアー",
            );
        });
        if changed || previous != (self.settings.startup_location, self.settings.startup_viewer) {
            self.persist();
        }
    }

    fn thumbnail_cache_preferences(&mut self, ui: &mut Ui) {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label("メモリ上限");
            let response = ui.add_enabled(
                self.enabled(Feature::RecentThumbnailCache),
                egui::DragValue::new(&mut self.settings.thumbnail_memory_mib)
                    .range(1..=crate::settings::MAX_THUMBNAIL_MEMORY_MIB)
                    .suffix(" MiB"),
            );
            self.keyboard_editing |= response.has_focus() && ui.ctx().egui_wants_keyboard_input();
            changed |= response.drag_stopped() || response.changed() && !response.dragged();
        });
        ui.horizontal(|ui| {
            ui.label("ディスク上限");
            let response = ui.add_enabled(
                self.enabled(Feature::DiskCache),
                egui::DragValue::new(&mut self.settings.thumbnail_disk_gib)
                    .range(1..=crate::settings::MAX_THUMBNAIL_DISK_GIB)
                    .suffix(" GiB"),
            );
            self.keyboard_editing |= response.has_focus() && ui.ctx().egui_wants_keyboard_input();
            changed |= response.drag_stopped() || response.changed() && !response.dragged();
        });
        let current = crate::launch::resolve_location(
            self.settings.thumbnail_disk_location.as_deref(),
            self.state.as_deref(),
        );
        if let Some(base) = &current {
            let path = crate::thumbnail_cache::directory(base)
                .display()
                .to_string();
            ui.add(egui::Label::new(&path).truncate())
                .on_hover_text(path);
        } else {
            ui.label("ディスクキャッシュの保存先を選んでください");
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("保存先を選ぶ…").clicked() {
                let picker = rfd::FileDialog::new().set_title("サムネイルキャッシュの保存先");
                let picker = if let Some(base) = &current {
                    picker.set_directory(base)
                } else {
                    picker
                };
                if let Some(base) = picker.pick_folder() {
                    self.settings.thumbnail_disk_location =
                        Some(crate::launch::store_location(&base, self.state.as_deref()));
                    changed = true;
                }
            }
            if ui
                .add_enabled(
                    self.settings.thumbnail_disk_location.is_some(),
                    egui::Button::new("標準の保存先に戻す"),
                )
                .clicked()
            {
                self.settings.thumbnail_disk_location = None;
                changed = true;
            }
        });
        if let Some(problem) = self.thumbnail_cache.disk_problem() {
            ui.label(RichText::new(problem).color(accent_color()));
        }
        if changed {
            self.apply_thumbnail_cache_settings(ui.ctx());
            self.persist();
        }
        ui.separator();
    }
}

fn show_storage_path(ui: &mut Ui, label: &str, path: Option<&Path>) {
    ui.label(RichText::new(label).color(muted_text()));
    if let Some(path) = path {
        let value = path.display().to_string();
        ui.add(egui::Label::new(&value).truncate().selectable(true))
            .on_hover_text(value);
    } else {
        ui.label("保存先が未指定です");
    }
}
