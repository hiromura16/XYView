use super::*;
use crate::shortcuts::Action;
use icons::Icon;

const CONTROL: Vec2 = vec2(32.0, 32.0);

impl Browser {
    pub(super) fn gallery_toolbar(&mut self, ui: &mut Ui) {
        let mut changed_filter = false;
        let command_width = ui.available_width();
        let inline = command_width >= 480.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if self.enabled(Feature::FilenameFilter) {
                let (search_icon, _) = ui.allocate_exact_size(vec2(15.0, 28.0), Sense::hover());
                Icon::Search.paint(ui.painter(), search_icon.center(), muted_text());
                let search = ui.add_sized(
                    vec2((command_width - 42.0).clamp(72.0, 148.0), 28.0),
                    egui::TextEdit::singleline(&mut self.filter)
                        .id(egui::Id::unique("browser-filter"))
                        .hint_text("ファイル名で検索"),
                );
                self.keyboard_editing |= search.has_focus();
                if !self.filter.is_empty()
                    && Icon::Clear
                        .button(ui, "検索文字を消す", vec2(25.0, 28.0), true, false)
                        .clicked()
                {
                    self.filter.clear();
                    changed_filter = true;
                }
                if search.changed() || changed_filter {
                    self.filter_key = self.filter.to_lowercase();
                    changed_filter = true;
                }
            }
            changed_filter |= self.sort_picker(ui);
            changed_filter |= self.group_picker(ui);
            let filters = self.active_gallery_filters();
            let show_filters = filters > 0
                || self.enabled(Feature::MediaFilter)
                || self.enabled(Feature::FormatPresets)
                    && !self.settings.controls.format_presets.is_empty()
                || self.enabled(Feature::RatingFilter)
                    && (self.enabled(Feature::Rating) || self.enabled(Feature::Check))
                || self.enabled(Feature::ColorFilter) && self.enabled(Feature::ColorLabel)
                || self.enabled(Feature::Recursive)
                    && !self.collection_open()
                    && self.smart_album.is_none();
            if show_filters {
                let label = if filters == 0 {
                    "絞り込み".to_owned()
                } else {
                    format!("絞り込み（{filters}）")
                };
                let button = Icon::Filter.button(ui, &label, vec2(31.0, 30.0), true, filters > 0);
                egui::Popup::menu(&button)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        changed_filter |= self.gallery_filters(ui);
                    });
            }
            if inline {
                self.gallery_display_controls(ui);
            }
        });
        if !inline {
            ui.horizontal(|ui| self.gallery_display_controls(ui));
        }
        if changed_filter {
            self.sort_and_filter();
        }
        ui.add_space(6.0);
    }

    fn gallery_display_controls(&mut self, ui: &mut Ui) {
        if self.effective_mode().is_some() {
            ui.add_space(4.0);
            egui::Frame::new()
                .fill(chrome_fill())
                .corner_radius(7)
                .inner_margin(egui::Margin::same(2))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 1.0;
                        let mode = self.effective_mode();
                        for (item, icon, name, available) in [
                            (
                                ViewMode::Grid,
                                Icon::Grid,
                                "サムネイル",
                                self.enabled(Feature::Thumbnails),
                            ),
                            (
                                ViewMode::Filmstrip,
                                Icon::Filmstrip,
                                "フィルムストリップ",
                                self.enabled(Feature::Thumbnails),
                            ),
                            (
                                ViewMode::Details,
                                Icon::Details,
                                "詳細リスト",
                                self.enabled(Feature::Details),
                            ),
                            (
                                ViewMode::ThumbnailDetails,
                                Icon::ThumbnailDetails,
                                "サムネイル付き詳細リスト",
                                self.enabled(Feature::ThumbnailDetails),
                            ),
                        ] {
                            if available
                                && icon
                                    .button(ui, name, vec2(30.0, 28.0), true, mode == Some(item))
                                    .clicked()
                            {
                                self.settings.mode = item;
                                self.prioritize_view();
                                self.persist();
                            }
                        }
                    });
                });
        }
        let mode = self.effective_mode();
        if mode.is_some_and(ViewMode::is_details)
            && self.enabled(Feature::DetailColumns)
            && Icon::Columns
                .button(
                    ui,
                    "詳細リストの列を編集",
                    vec2(31.0, 30.0),
                    true,
                    self.detail_columns.open,
                )
                .clicked()
        {
            self.detail_columns.open = !self.detail_columns.open;
        }
        let show_size = match mode {
            Some(ViewMode::ThumbnailDetails) => self.enabled(Feature::TileSize),
            Some(ViewMode::Grid | ViewMode::Filmstrip) => {
                self.enabled(Feature::TileSize)
                    || self.enabled(Feature::TileColumns)
                    || self.enabled(Feature::GridStyles)
                    || self.enabled(Feature::TileCaptions)
                    || mode == Some(ViewMode::Filmstrip)
                        && self.enabled(Feature::FilmstripOrientation)
                    || mode == Some(ViewMode::Grid)
                        && (self.enabled(Feature::GridAlignment)
                            || self.enabled(Feature::GridFrames)
                            || self.enabled(Feature::GridBackground))
            }
            _ => false,
        };
        if show_size {
            let options = Icon::Size.button(
                ui,
                if mode == Some(ViewMode::ThumbnailDetails) {
                    "詳細リストの画像サイズ"
                } else if mode == Some(ViewMode::Filmstrip) {
                    "フィルムストリップの向きと大きさ"
                } else {
                    "サムネイルの大きさと写真グリッド"
                },
                vec2(31.0, 30.0),
                true,
                false,
            );
            egui::Popup::menu(&options)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_min_width(195.0);
                    self.thumbnail_options(ui);
                });
        }
    }

    fn active_gallery_filters(&self) -> usize {
        usize::from(self.media_filter != MediaFilter::All)
            + usize::from(self.minimum_stars > 0)
            + usize::from(self.checked_only)
            + usize::from(self.color_filter.is_some())
            + usize::from(self.category_filter.is_some())
            + usize::from(!self.format_extensions.is_empty())
    }

    fn gallery_filters(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        ui.set_min_width(175.0);
        self.format_filter_menu(ui);
        if self.enabled(Feature::MediaFilter) {
            let mut updates = Vec::new();
            ui.menu_button("表示する種類", |ui| {
                for (feature, label) in [
                    (Feature::ImageFiles, "画像"),
                    (Feature::OpenExrFiles, "OpenEXR"),
                    (Feature::RadianceHdrFiles, "Radiance HDR"),
                    (Feature::RawFiles, "カメラRAW"),
                    (Feature::VideoFiles, "動画"),
                    (Feature::PdfFiles, "PDF"),
                    (Feature::FolderEntries, "フォルダ"),
                    (Feature::SidecarEntries, "関連ファイル"),
                    (Feature::AudioEntries, "音声ファイル"),
                ] {
                    let mut visible = self.enabled(feature);
                    if ui.checkbox(&mut visible, label).changed() {
                        updates.push((feature, visible));
                    }
                }
            });
            self.update_features(ui.ctx(), &updates);
        }
        if self.enabled(Feature::MediaFilter) && self.enabled(Feature::VideoFiles) {
            egui::ComboBox::from_id_salt("media_filter")
                .selected_text(self.media_filter.label())
                .show_ui(ui, |ui| {
                    for choice in [MediaFilter::All, MediaFilter::Photos, MediaFilter::Videos] {
                        changed |= ui
                            .selectable_value(&mut self.media_filter, choice, choice.label())
                            .changed();
                    }
                });
        }
        if self.enabled(Feature::RatingFilter) && self.enabled(Feature::Rating) {
            let label = if self.minimum_stars == 0 {
                "すべての評価".into()
            } else {
                format!("★{} 以上", self.minimum_stars)
            };
            egui::ComboBox::from_id_salt("rating_filter")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut self.minimum_stars, 0, "すべての評価")
                        .changed();
                    for stars in 1..=5 {
                        changed |= ui
                            .selectable_value(
                                &mut self.minimum_stars,
                                stars,
                                format!("★{stars} 以上"),
                            )
                            .changed();
                    }
                });
        }
        if self.enabled(Feature::RatingFilter) && self.enabled(Feature::Check) {
            changed |= ui
                .checkbox(&mut self.checked_only, "チェック済み")
                .changed();
        }
        if self.enabled(Feature::ColorFilter) && self.enabled(Feature::ColorLabel) {
            let previous = self.color_filter;
            let label = previous.map_or("すべての色", |color| self.settings.color_name(color));
            egui::ComboBox::from_id_salt("color-filter")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.color_filter, None, "すべての色");
                    for color in 0..=5 {
                        ui.selectable_value(
                            &mut self.color_filter,
                            Some(color),
                            self.settings.color_name(color),
                        );
                    }
                });
            changed |= self.color_filter != previous;
        }
        if self.enabled(Feature::Recursive)
            && !self.collection_open()
            && self.smart_album.is_none()
            && ui
                .checkbox(&mut self.settings.recursive, "サブフォルダを含める")
                .changed()
        {
            self.persist();
            self.refresh(ui.ctx());
            ui.close();
        }
        if let Some(category) = &self.category_filter {
            ui.label(category.label());
        }
        if self.active_gallery_filters() > 0 {
            ui.separator();
            if ui.button("絞り込みを解除").clicked() {
                self.media_filter = MediaFilter::All;
                self.minimum_stars = 0;
                self.checked_only = false;
                self.color_filter = None;
                self.category_filter = None;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        egui::Frame::new()
            .fill(rail_fill())
            .inner_margin(egui::Margin::symmetric(13, 3))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::MenuBar::new().ui(ui, |ui| {
                    let (brand, _) = ui.allocate_exact_size(vec2(23.0, 23.0), Sense::hover());
                    ui.painter().image(
                        self.brand_icon.id(),
                        brand,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.label(RichText::new("XYView").size(14.0).strong());
                    ui.add_space(12.0);
                    ui.menu_button("ファイル", |ui| self.file_menu(ui, &ctx));
                    ui.menu_button("編集", |ui| self.edit_menu(ui));
                    ui.menu_button("表示", |ui| self.view_menu(ui));
                    #[cfg(windows)]
                    self.creation_menu(ui);
                    let _tools = ui.menu_button("ツール", |ui| {
                        self.tools_menu(ui);
                        #[cfg(feature = "qa")]
                        if crate::qa::chrome_menu()
                            && !self.thumbs.is_empty()
                            && let Some(probe) = &mut self.probe
                        {
                            probe.capture_stable_surface(ui.ctx(), "tools-menu.png");
                        }
                    });
                    #[cfg(feature = "qa")]
                    if crate::qa::chrome_menu() && !self.thumbs.is_empty() {
                        ctx.data_mut(|data| {
                            data.insert_temp(
                                egui::Id::unique("verify-tools-position"),
                                _tools.response.rect.center(),
                            )
                        });
                    }
                    ui.menu_button("ヘルプ", |ui| {
                        if ui
                            .button("ヘルプを開く")
                            .on_hover_text(self.shortcut_hint(Action::Help))
                            .clicked()
                        {
                            self.help_open = true;
                            ui.close();
                        }
                    });
                });
            });
        egui::Frame::new()
            .fill(chrome_fill())
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if self.enabled(Feature::Navigation) {
                        if Icon::Back
                            .button(ui, "戻る", CONTROL, self.history_index > 0, false)
                            .clicked()
                        {
                            self.go_history(-1, &ctx);
                        }
                        let forward = self.history_index + 1 < self.history.len();
                        if Icon::Forward
                            .button(ui, "進む", CONTROL, forward, false)
                            .clicked()
                        {
                            self.go_history(1, &ctx);
                        }
                        let parent = self
                            .list_path
                            .as_deref()
                            .or(self.folder.as_deref())
                            .and_then(Path::parent)
                            .map(Path::to_owned);
                        if Icon::Up
                            .button(ui, "親フォルダを開く", CONTROL, parent.is_some(), false)
                            .clicked()
                            && let Some(parent) = parent
                        {
                            self.open(parent, &ctx);
                        }
                    }
                    if Icon::Folder
                        .button(ui, "フォルダを開く", CONTROL, true, false)
                        .clicked()
                    {
                        self.choose_folder(&ctx);
                    }
                    ui.add_space(5.0);
                    let favorite = self.enabled(Feature::Favorites) && self.folder.is_some();
                    let compact = ui.available_width() < 385.0;
                    let play_width = if self.enabled(Feature::Slideshow) {
                        if compact { 68.0 } else { 150.0 }
                    } else {
                        0.0
                    };
                    let reserve = play_width + if favorite { 37.0 } else { 0.0 };
                    self.location_field(ui, &ctx, (ui.available_width() - reserve - 9.0).max(68.0));
                    if favorite && let Some(folder) = self.folder.clone() {
                        let marked = self.settings.favorites.contains(&folder);
                        let label = if marked {
                            "お気に入りから外す"
                        } else {
                            "お気に入りに追加"
                        };
                        if Icon::Favorite
                            .button(ui, label, CONTROL, true, marked)
                            .clicked()
                        {
                            if marked {
                                self.settings.favorites.retain(|item| item != &folder);
                            } else {
                                self.settings.favorites.push(folder);
                            }
                            self.persist();
                        }
                    }
                    if self.enabled(Feature::Slideshow) {
                        ui.add_space(4.0);
                        self.play_split_button(ui, compact);
                    }
                });
            });
        self.custom_toolbar(ui);
        horizontal_rule(ui);
    }

    fn location_field(&mut self, ui: &mut Ui, ctx: &Context, width: f32) {
        if self.enabled(Feature::Address) {
            let show_history = self.enabled(Feature::AddressHistory);
            let editor_width = if show_history {
                (width - 31.0).max(37.0)
            } else {
                width
            };
            let editor = ui.add_sized(
                vec2(editor_width, CONTROL.y),
                egui::TextEdit::singleline(&mut self.address)
                    .id(egui::Id::unique("browser-address"))
                    .desired_width(editor_width)
                    .hint_text("フォルダのパス"),
            );
            self.keyboard_editing |= editor.has_focus();
            if editor.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                let path = self.address.trim().trim_matches('"');
                if !path.is_empty() {
                    self.open(PathBuf::from(path), ctx);
                }
            }
            if show_history {
                let history =
                    Icon::Down.button(ui, "アドレス履歴", vec2(27.0, CONTROL.y), true, false);
                egui::Popup::menu(&history).show(|ui| {
                    ui.set_width(320.0);
                    if self.settings.address_history.is_empty() {
                        ui.label("アドレス履歴はまだありません");
                    }
                    for path in self.settings.address_history.clone() {
                        if ui
                            .add(egui::Button::new(path.display().to_string()).truncate())
                            .on_hover_text(path.display().to_string())
                            .clicked()
                        {
                            self.open(path, ctx);
                            ui.close();
                        }
                    }
                });
            }
        } else {
            ui.add_sized(
                vec2(width, CONTROL.y),
                egui::Label::new(&self.address).truncate(),
            );
        }
    }

    fn play_split_button(&mut self, ui: &mut Ui, compact: bool) {
        let enabled = !self.order.is_empty() || self.changes.is_some();
        let waiting = self.waiting_slideshow.is_some();
        let scope = if self.selected.is_empty()
            || self.enabled(Feature::SlideshowScope)
                && self.settings.slideshow_scope == SlideshowScope::All
        {
            SlideshowScope::All
        } else {
            SlideshowScope::Selected
        };
        let label = match (waiting, self.selected.is_empty(), scope) {
            (true, _, _) => "読み込み中…",
            (false, true, _) => "スライドショー",
            (false, false, SlideshowScope::Selected) => "選択を再生",
            (false, false, SlideshowScope::All) => "一覧を再生",
        };
        let split = self.enabled(Feature::Fullscreen)
            || self.enabled(Feature::SlideshowOrder)
            || self.enabled(Feature::SlideshowInterval)
            || self.enabled(Feature::SlideshowScope) && !self.selected.is_empty();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let width = if compact { 34.0 } else { 119.0 };
            let (rect, play) = ui
                .add_enabled_ui(enabled, |ui| {
                    ui.allocate_exact_size(vec2(width, 32.0), Sense::click())
                })
                .inner;
            play.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
            let visuals = ui.visuals();
            let background = if !enabled && !visuals.dark_mode {
                visuals.widgets.inactive.weak_bg_fill
            } else if !enabled {
                Color32::from_rgb(73, 61, 44)
            } else if play.hovered() {
                Color32::from_rgb(255, 212, 138)
            } else {
                Color32::from_rgb(247, 194, 99)
            };
            let corners = if split {
                egui::CornerRadius {
                    nw: 6,
                    sw: 6,
                    ne: 0,
                    se: 0,
                }
            } else {
                egui::CornerRadius::same(6)
            };
            ui.painter().rect_filled(rect, corners, background);
            let ink = if enabled {
                Color32::from_rgb(17, 20, 26)
            } else if !ui.visuals().dark_mode {
                muted_text()
            } else {
                text_ink().gamma_multiply(0.55)
            };
            Icon::Play.paint(
                ui.painter(),
                if compact {
                    rect.center()
                } else {
                    rect.left_center() + vec2(16.0, 0.0)
                },
                ink,
            );
            if !compact {
                ui.painter().text(
                    rect.left_center() + vec2(29.0, 0.0),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.0),
                    ink,
                );
            }
            if play.has_focus() {
                ui.painter().rect_stroke(
                    rect,
                    corners,
                    Stroke::new(1.0, text_ink()),
                    StrokeKind::Inside,
                );
            }
            if play
                .on_hover_text(format!(
                    "{} · {}",
                    scope.label(),
                    self.shortcut_hint(Action::Play)
                ))
                .clicked()
            {
                self.start_slideshow(ui.ctx());
            }
            if split {
                let (options, response) = ui.allocate_exact_size(vec2(26.0, 32.0), Sense::click());
                let name = "スライドショーの設定";
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                ui.painter().rect_filled(
                    options,
                    egui::CornerRadius {
                        nw: 0,
                        sw: 0,
                        ne: 6,
                        se: 6,
                    },
                    if response.hovered() {
                        Color32::from_rgb(92, 69, 39)
                    } else {
                        Color32::from_rgb(66, 50, 30)
                    },
                );
                let ink = Color32::from_rgb(247, 194, 99);
                Icon::Down.paint(ui.painter(), options.center(), ink);
                if response.has_focus() {
                    ui.painter().rect_stroke(
                        options,
                        4.0,
                        Stroke::new(1.0, ink),
                        StrokeKind::Inside,
                    );
                }
                let response = response.on_hover_text(name);
                egui::Popup::menu(&response).show(|ui| self.slideshow_options(ui));
            }
        });
    }

    fn file_menu(&mut self, ui: &mut Ui, ctx: &Context) {
        if ui
            .button("フォルダを開く…")
            .on_hover_text(self.shortcut_hint(Action::OpenFolder))
            .clicked()
        {
            self.choose_folder(ctx);
            ui.close();
        }
        self.session_menu(ui);
        if self.enabled(Feature::Refresh)
            && ui
                .button("フォルダを更新")
                .on_hover_text(self.shortcut_hint(Action::Refresh))
                .clicked()
        {
            self.refresh(ctx);
            ui.close();
        }
        if self.enabled(Feature::Recent) {
            ui.menu_button("最近の場所", |ui| {
                for path in self.settings.recent.clone() {
                    if ui.button(path.display().to_string()).clicked() {
                        self.open(path, ctx);
                        ui.close();
                    }
                }
            });
        }
        if self.enabled(Feature::RecentFiles) {
            ui.menu_button("最近開いたファイル", |ui| {
                ui.set_width(320.0);
                if self.settings.recent_files.is_empty() {
                    ui.label("最近開いた写真・動画はありません");
                }
                egui::ScrollArea::vertical()
                    .max_height(365.0)
                    .show(ui, |ui| {
                        for path in self.settings.recent_files.clone() {
                            let label = path
                                .file_name()
                                .unwrap_or(path.as_os_str())
                                .to_string_lossy();
                            if ui
                                .add(egui::Button::new(label).truncate())
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                self.open_recent_file(path, ctx);
                                ui.close();
                            }
                        }
                    });
            });
        }
        if self.enabled(Feature::Export)
            && ui
                .add_enabled(!self.selected.is_empty(), egui::Button::new("書き出し…"))
                .on_hover_text(self.shortcut_hint(Action::Export))
                .clicked()
        {
            self.export_dialog = true;
            ui.close();
        }
        #[cfg(windows)]
        {
            ui.separator();
            if self.enabled(Feature::OpenFileList) || self.enabled(Feature::SaveFileList) {
                ui.menu_button("一覧ファイル", |ui| self.file_list_commands(ui));
            }
            if self.enabled(Feature::ArchiveBrowse) || self.enabled(Feature::ArchiveCompress) {
                ui.menu_button("圧縮ファイル", |ui| self.archive_commands(ui));
            }
            if self.enabled(Feature::MediaImport)
                && ui
                    .button("写真を取り込む…")
                    .on_hover_text(self.shortcut_hint(Action::MediaImport))
                    .clicked()
            {
                self.open_media_import();
                ui.close();
            }
            ui.menu_button("ファイルの整理", |ui| self.organize_commands(ui));
        }
    }

    fn edit_menu(&mut self, ui: &mut Ui) {
        self.selection_commands(ui);
        ui.separator();
        self.editor_command(ui, None);
        #[cfg(windows)]
        self.jpeg_transform_entry(ui);
        #[cfg(windows)]
        self.embedded_preview_entry(ui);
        if self.enabled(Feature::Compare)
            && ui
                .add_enabled(self.selected.len() >= 2, egui::Button::new("画像を比較…"))
                .on_hover_text(self.shortcut_hint(Action::Compare))
                .clicked()
        {
            self.open_comparison();
            ui.close();
        }
        if self.enabled(Feature::MetadataWrite)
            && ui
                .add_enabled(!self.selected.is_empty(), egui::Button::new("タグを編集…"))
                .clicked()
        {
            self.tag_editor.open = true;
            ui.close();
        }
    }

    fn tools_menu(&mut self, ui: &mut Ui) {
        #[cfg(windows)]
        if self.enabled(Feature::ReservedMoves)
            && self.enabled(Feature::FileMove)
            && ui
                .button("移動予約を確認…")
                .on_hover_text(self.shortcut_hint(Action::ReviewReservedMoves))
                .clicked()
        {
            self.open_reserved_moves(ui.ctx());
            ui.close();
        }
        #[cfg(windows)]
        if self.enabled(Feature::ReviewQueue)
            && ui
                .button("レビューで仕分け…")
                .on_hover_text(self.shortcut_hint(Action::ReviewStart))
                .clicked()
        {
            self.start_review(ui.ctx());
            ui.close();
        }
        #[cfg(windows)]
        if self.enabled(Feature::ReviewQueue)
            && self.enabled(Feature::ReviewProjects)
            && ui
                .button("保存したレビューを開く…")
                .on_hover_text(self.shortcut_hint(Action::ReviewProjects))
                .clicked()
        {
            self.open_review_projects(ui.ctx());
            ui.close();
        }
        if self.enabled(Feature::AdvancedSearch) && ui.button("高度検索…").clicked() {
            self.advanced.open = true;
            ui.close();
        }
        if self.enabled(Feature::CatalogXmpExchange) && ui.button("カタログとXMPを同期…").clicked()
        {
            self.open_xmp_sync();
            ui.close();
        }
        #[cfg(windows)]
        if self.enabled(Feature::IntakeCheck) && ui.button("取り込み後の検査…").clicked()
        {
            self.open_intake_check();
            ui.close();
        }
        #[cfg(windows)]
        if self.enabled(Feature::SortingRules) && ui.button("仕分けルール…").clicked() {
            self.open_sorting_rules();
            ui.close();
        }
        #[cfg(windows)]
        if self.enabled(Feature::OcrSearch) && ui.button("画像の文字検索…").clicked() {
            self.ocr.open = true;
            ui.close();
        }
        if self.enabled(Feature::Duplicates) && ui.button("重複ファイルを検索…").clicked()
        {
            self.duplicate_dialog = true;
            ui.close();
        }
        if self.enabled(Feature::SimilarImages) && ui.button("似ている画像を検索…").clicked()
        {
            self.similar.open = true;
            ui.close();
        }
        if self.enabled(Feature::GenerationGrouping) && ui.button("生成画像をまとめる…").clicked()
        {
            self.generation_groups.open = true;
            ui.close();
        }
        ui.separator();
        if ui
            .button("機能設定…")
            .on_hover_text(self.shortcut_hint(Action::Preferences))
            .clicked()
        {
            self.settings_open = !self.settings_open;
            ui.close();
        }
        if self.enabled(Feature::Keyboard) && ui.button("ショートカットキー…").clicked()
        {
            self.open_keymap();
            ui.close();
        }
        if ui.button("ツールバーとメニュー…").clicked() {
            self.open_control_preferences();
            ui.close();
        }
    }
}

pub(super) fn horizontal_rule(ui: &mut Ui) {
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line, 0.0, divider_color());
}
