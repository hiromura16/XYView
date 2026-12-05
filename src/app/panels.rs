use std::time::{Duration, Instant};

use crate::controls::ContextItem;
use crate::detail_columns::Column;

use super::*;
use icons::Icon;

const LABEL_COLORS: [Color32; 6] = [
    Color32::TRANSPARENT,
    Color32::from_rgb(232, 100, 111),
    Color32::from_rgb(248, 196, 87),
    Color32::from_rgb(115, 201, 139),
    Color32::from_rgb(111, 178, 239),
    Color32::from_rgb(187, 145, 233),
];
fn detail_cell(ui: &mut Ui, width: f32, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add_sized(
        [width, 24.0],
        egui::Label::new(text)
            .halign(Align::Min)
            .truncate()
            .selectable(false)
            .sense(Sense::hover()),
    )
}

const DETAIL_ROW_HEIGHT: f32 = 25.0;
const DETAIL_INSET: f32 = 5.0;

struct DetailLayout {
    width: f32,
    image_edge: Option<f32>,
    name_width: f32,
    ratio: f32,
    columns: Vec<Column>,
}

impl DetailLayout {
    fn row_height(&self) -> f32 {
        self.image_edge
            .map_or(DETAIL_ROW_HEIGHT, |edge| edge + 2.0 * DETAIL_INSET)
    }
}

pub(super) fn detail_size(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if size < 1024.0 || unit == "TiB" {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.0;
    }
    unreachable!()
}

impl Browser {
    pub(super) fn browser_panels(&mut self, ui: &mut Ui) {
        if self.dock_enabled() {
            self.dock_panels(ui);
            return;
        }
        let layout = if self.enabled(Feature::Layouts) {
            self.settings.layout
        } else {
            LayoutMode::ThreePane
        };
        let left_preview = layout == LayoutMode::LeftPreview;
        let preview = self.inspector_visible();
        if !preview {
            self.stop_basic_properties();
        }
        let show_nav = self.navigation_available();
        let resizable = self.enabled(Feature::Resizable);
        if show_nav {
            egui::Panel::left("location-rail")
                .exact_size(44.0)
                .frame(
                    egui::Frame::new()
                        .fill(rail_fill())
                        .inner_margin(egui::Margin {
                            left: 4,
                            right: 4,
                            top: 9,
                            bottom: 6,
                        }),
                )
                .show(ui, |ui| self.navigation_rail(ui));
        }
        let side_width = (ui.available_width() * 0.28).clamp(135.0, 312.0);
        if show_nav || preview && left_preview {
            egui::Panel::left("folders-panel")
                .resizable(resizable)
                .default_size(side_width.min(185.0))
                .size_range(112.0..=side_width)
                .frame(
                    egui::Frame::new()
                        .fill(chrome_fill())
                        .inner_margin(egui::Margin::same(8)),
                )
                .show(ui, |ui| {
                    if preview && left_preview && show_nav {
                        egui::Panel::bottom("left-preview")
                            .resizable(resizable)
                            .default_size((ui.available_height() * 0.49).max(112.0))
                            .size_range(88.0..=ui.available_height().max(90.0) * 0.65)
                            .show(ui, |ui| self.inspector(ui));
                    }
                    if show_nav {
                        self.folder_panel(ui);
                    } else {
                        self.inspector(ui);
                    }
                });
        }
        if preview && !left_preview {
            egui::Panel::right("photo-inspector")
                .resizable(resizable)
                .default_size(side_width.min(278.0))
                .size_range(125.0..=side_width)
                .frame(
                    egui::Frame::new()
                        .fill(tile_fill())
                        .inner_margin(egui::Margin::same(9)),
                )
                .show(ui, |ui| self.inspector(ui));
        }
        self.gallery_pane(ui);
    }

    pub(super) fn navigation_available(&self) -> bool {
        self.enabled(Feature::FolderTree)
            || self.enabled(Feature::Favorites)
            || self.enabled(Feature::Albums)
            || self.enabled(Feature::SmartAlbums)
            || self.enabled(Feature::CatalogFolders)
            || self.category_panel_enabled()
    }

    pub(super) fn gallery_pane(&mut self, ui: &mut Ui) {
        let fill = self
            .active_appearance()
            .gallery_background
            .map_or(Color32::TRANSPARENT, |[r, g, b]| Color32::from_rgb(r, g, b));
        egui::Frame::new()
            .fill(fill)
            .inner_margin(egui::Margin::symmetric(12, 5))
            .show(ui, |ui| {
                let content = ui.available_rect_before_wrap();
                ui.set_clip_rect(ui.clip_rect().intersect(content));
                self.gallery_toolbar(ui);
                self.gallery(ui, content.width());
                if fill != Color32::TRANSPARENT {
                    ui.set_min_size(content.size());
                }
            });
    }

    pub(super) fn dock_navigation_pane(&mut self, ui: &mut Ui) {
        egui::Panel::left("dock-navigation-rail")
            .exact_size(41.0)
            .frame(
                egui::Frame::new()
                    .fill(rail_fill())
                    .inner_margin(egui::Margin::same(3)),
            )
            .show(ui, |ui| self.navigation_rail(ui));
        egui::Frame::new()
            .fill(chrome_fill())
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| self.folder_panel(ui));
    }

    fn navigation_items(&self) -> [(bool, NavigationPage, Icon, &'static str); 5] {
        let folders = self.enabled(Feature::FolderTree);
        let favorites = self.enabled(Feature::Favorites);
        let categories = self.category_panel_enabled();
        [
            (folders, NavigationPage::Folders, Icon::Folder, "フォルダ"),
            (
                favorites,
                NavigationPage::Favorites,
                Icon::Favorite,
                "お気に入り",
            ),
            (
                categories,
                NavigationPage::Categories,
                Icon::Category,
                "カテゴリ",
            ),
            (
                self.enabled(Feature::Albums) || self.enabled(Feature::SmartAlbums),
                NavigationPage::Albums,
                Icon::Album,
                "アルバム",
            ),
            (
                self.enabled(Feature::CatalogFolders),
                NavigationPage::Catalog,
                Icon::Catalog,
                "カタログ",
            ),
        ]
    }

    fn navigation_rail(&mut self, ui: &mut Ui) {
        let pages = self.navigation_items();
        if let Some((_, first, _, _)) = pages.iter().find(|(enabled, _, _, _)| *enabled) {
            if !pages
                .iter()
                .any(|(enabled, page, _, _)| *enabled && *page == self.navigation_page)
            {
                self.navigation_page = *first;
            }
        }
        ui.spacing_mut().item_spacing.y = 5.0;
        for (_, page, icon, label) in pages.into_iter().filter(|(enabled, _, _, _)| *enabled) {
            let active = self.navigation_page == page;
            let button = icon.button(ui, label, vec2(34.0, 35.0), true, active);
            if active {
                let marker = Rect::from_center_size(
                    button.rect.left_center() + vec2(1.5, 0.0),
                    vec2(2.5, 17.0),
                );
                ui.painter().rect_filled(marker, 2.0, accent_color());
            }
            if button.clicked() {
                self.select_navigation_page(page, ui.ctx());
            }
        }
    }

    pub(super) fn select_navigation_page(&mut self, page: NavigationPage, ctx: &Context) {
        self.navigation_page = page;
        if !self.enabled(Feature::CatalogScopePanel) {
            return;
        }
        match page {
            NavigationPage::Catalog
                if self.library.catalog.has_sources() && self.catalog_scope.is_none() =>
            {
                self.open_catalog_scope(self.catalog_ui.last_scope.clone(), ctx);
            }
            NavigationPage::Folders if self.catalog_scope.is_some() => {
                if !self.return_to_folder(ctx) {
                    self.reset_location(ctx);
                }
            }
            _ => {}
        }
    }

    fn folder_panel(&mut self, ui: &mut Ui) {
        if let Some((_, _, _, title)) = self
            .navigation_items()
            .into_iter()
            .find(|(enabled, page, _, _)| *enabled && *page == self.navigation_page)
        {
            ui.horizontal(|ui| {
                ui.set_min_height(25.0);
                ui.add_space(3.0);
                ui.label(RichText::new(title).size(13.5).strong());
            });
            chrome::horizontal_rule(ui);
            ui.add_space(4.0);
        }
        if self.navigation_page == NavigationPage::Catalog {
            self.catalog_panel(ui);
            return;
        }
        if self.navigation_page == NavigationPage::Albums {
            if self.enabled(Feature::SmartAlbums) {
                self.smart_album_panel(ui);
            }
            if self.enabled(Feature::Albums) {
                self.album_panel(ui);
            }
            return;
        }
        if self.navigation_page == NavigationPage::Categories {
            self.category_panel(ui);
            return;
        }
        let path = if self.navigation_page == NavigationPage::Favorites {
            let mut selected = None;
            egui::ScrollArea::vertical()
                .id_salt("favorites")
                .show(ui, |ui| {
                    for favorite in &self.settings.favorites {
                        let title = favorite
                            .file_name()
                            .unwrap_or(favorite.as_os_str())
                            .to_string_lossy();
                        let button = egui::Button::new(title.as_ref())
                            .truncate()
                            .selected(self.folder.as_ref() == Some(favorite));
                        if ui
                            .add(button)
                            .on_hover_text(favorite.display().to_string())
                            .clicked()
                        {
                            selected = Some(favorite.clone());
                        }
                    }
                    if self.settings.favorites.is_empty() {
                        ui.label(RichText::new("お気に入りはまだありません").color(muted_text()));
                    }
                });
            selected
        } else {
            let compact = self.enabled(Feature::CompactTree);
            #[cfg(windows)]
            self.tree
                .set_network(self.settings.enabled(Feature::NetworkTree));
            let feedback = self.enabled(Feature::DragFileFeedback);
            self.tree
                .show(ui, self.folder.as_deref(), compact, feedback)
        };
        #[cfg(windows)]
        if let Some(places) = self.tree.take_network_places() {
            self.settings.network_places = places;
            self.persist();
        }
        #[cfg(windows)]
        if let Some(dropped) = self.tree.take_file_drop() {
            self.open_drop_transfer(dropped, ui.ctx());
        }
        if let Some(path) = path.filter(|path| self.folder.as_ref() != Some(path)) {
            if self.navigation_page == NavigationPage::Folders {
                self.remember_target(BrowseTarget::Path(path.clone()));
                self.load_folder_with_rule(path, None, None, false, ui.ctx());
            } else {
                self.open_location(path, None, ui.ctx());
            }
        }
    }

    pub(super) fn category_panel_enabled(&self) -> bool {
        self.enabled(Feature::Categories) && self.enabled(Feature::CategoryFilter)
    }

    fn category_panel(&mut self, ui: &mut Ui) {
        self.category_management_button(ui);
        if ui
            .selectable_label(self.category_filter.is_none(), "すべてのカテゴリ")
            .clicked()
        {
            self.category_filter = None;
            self.sort_and_filter();
        }
        if self.enabled(Feature::Uncategorized)
            && ui
                .selectable_label(
                    self.category_filter == Some(CategoryChoice::Uncategorized),
                    "未分類",
                )
                .clicked()
        {
            self.category_filter = Some(CategoryChoice::Uncategorized);
            self.sort_and_filter();
        }
        let counts = self.enabled(Feature::CategoryCounts);
        let empty = self.enabled(Feature::EmptyCategories);
        if empty {
            ui.checkbox(&mut self.empty_categories_only, "登録なしのみ");
        }
        let empty_only = empty && self.empty_categories_only;
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .id_salt("categories")
            .show(ui, |ui| {
                for path in self.library.category_paths() {
                    if empty_only && self.library.category_count(path) != 0 {
                        continue;
                    }
                    let depth = path.bytes().filter(|byte| *byte == b'/').count();
                    let name = path.rsplit('/').next().unwrap_or(path);
                    ui.horizontal(|ui| {
                        ui.add_space((depth.min(10) * 9) as f32);
                        let selected = matches!(&self.category_filter, Some(CategoryChoice::Named(current)) if current == path);
                        let label = if counts { format!("{name} ({})", self.library.category_count(path)) } else { name.to_owned() };
                        if ui
                            .add(
                                egui::Button::new(label)
                                    .truncate()
                                    .selected(selected)
                                    .frame(selected),
                            )
                            .on_hover_text(path)
                            .clicked()
                        {
                            chosen = Some(path.to_owned());
                        }
                    });
                }
            });
        if let Some(path) = chosen {
            self.category_filter = Some(CategoryChoice::Named(path));
            self.sort_and_filter();
        }
    }

    fn inspector(&mut self, ui: &mut Ui) {
        let info = self.enabled(Feature::Info);
        let preview = self.preview_visible()
            && !self.filmstrip_preview_visible()
            && self
                .preview
                .is_none_or(|index| self.photos[index].is_visual());
        let mut close = false;
        ui.horizontal(|ui| {
            ui.strong(if preview {
                "プレビュー"
            } else if info {
                "ファイル情報"
            } else {
                "整理"
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = ui.small_button("閉じる").clicked();
            });
        });
        if close {
            self.stop_basic_properties();
            self.settings.histogram_visible = false;
            self.update_features(
                &ui.ctx().clone(),
                &[
                    (Feature::Preview, false),
                    (Feature::Info, false),
                    (Feature::InspectorMarks, false),
                ],
            );
            return;
        }
        self.inspector_content(ui, None);
    }

    pub(super) fn inspector_content(&mut self, ui: &mut Ui, only: Option<Pane>) {
        let pane = |part| only.is_none_or(|only| only == part);
        let info = pane(Pane::Information) && self.enabled(Feature::Info);
        let preview = pane(Pane::Preview)
            && if only.is_some() {
                self.enabled(Feature::Preview)
            } else {
                self.preview_visible() && !self.filmstrip_preview_visible()
            }
            && self
                .preview
                .is_none_or(|index| self.photos[index].is_visual());
        let histogram = pane(Pane::Histogram) && self.histogram_visible();
        let marks = pane(Pane::Marks) && self.can_mark();
        let Some(index) = self.preview else {
            if info || only.is_none() {
                self.stop_basic_properties();
            }
            ui.label(RichText::new("一覧でファイルを選択").color(muted_text()));
            return;
        };
        let path = Arc::clone(&self.photos[index].path);
        let is_video = self.photos[index].video;
        let extra = self.photos[index].extra;
        let histogram = histogram && self.photos[index].is_still();
        #[cfg(windows)]
        let photo_set = (preview || info || only.is_none()) && self.can_open_photo_set(index);
        #[cfg(not(windows))]
        let photo_set = false;
        if self.photos[index].is_still() && (histogram || preview && self.clip_visible()) {
            self.inspect_photo(ui.ctx(), index);
        }
        let docked_histogram = histogram && only.is_none() && ui.available_height() >= 340.0;
        if docked_histogram {
            let height = (ui.available_height() * 0.29).clamp(115.0, 180.0);
            egui::Panel::bottom("inspector-histogram")
                .exact_size(height)
                .show(ui, |ui| self.histogram_ui(ui, index));
        }
        if preview {
            let available = ui.available_height();
            let height = if docked_histogram && info {
                (available * 0.36).max(64.0)
            } else if info || histogram || marks || is_video || photo_set {
                (available * 0.52).max(64.0)
            } else {
                available.max(64.0)
            };
            let response =
                self.draw_browser_preview(ui, vec2(ui.available_width(), height), Some(index));
            if response.double_clicked() {
                self.open_browser_preview(index);
            }
            if is_video && self.enabled(Feature::VideoPlayback) && ui.button("動画を再生").clicked()
            {
                self.open_browser_preview(index);
            }
        }
        #[cfg(windows)]
        if photo_set && !(info && preview) && ui.small_button("写真の組…").clicked() {
            self.open_photo_set(index, ui.ctx());
        }
        if info || histogram || marks {
            if info {
                if preview {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.strong("ファイル情報");
                        #[cfg(windows)]
                        if photo_set {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("写真の組…").clicked() {
                                    self.open_photo_set(index, ui.ctx());
                                }
                            });
                        }
                    });
                }
                self.info_tabs(
                    ui,
                    is_video,
                    extra == Some(crate::catalog::ExtraFile::Audio),
                );
            }
            if (info || only.is_none()) && (!info || self.metadata_panel.tab != info::Tab::Basic) {
                self.stop_basic_properties();
            }
            egui::ScrollArea::vertical()
                .id_salt((
                    "selected-photo-info",
                    only.map(|pane| pane as u8),
                    self.metadata_panel.tab as u8,
                ))
                .show(ui, |ui| {
                    if info && self.metadata_panel.tab == info::Tab::Basic {
                        self.basic_file_info(ui, index);
                    } else if info {
                        self.show_metadata(ui, &path);
                    }
                    if histogram && !docked_histogram {
                        self.histogram_ui(ui, index);
                    }
                    if marks {
                        self.mark_editor(ui, &path);
                    }
                });
        }
    }

    pub(super) fn can_mark(&self) -> bool {
        self.enabled(Feature::InspectorMarks)
            && [
                Feature::Rating,
                Feature::ColorLabel,
                Feature::Check,
                Feature::Notes,
                Feature::Categories,
            ]
            .into_iter()
            .any(|feature| self.enabled(feature))
    }

    fn mark_editor(&mut self, ui: &mut Ui, path: &Path) {
        if !self.can_mark() {
            return;
        }
        ui.separator();
        let before = self.library.marks(path).cloned().unwrap_or_default();
        let mut marks = before.clone();
        let batch = self.enabled(Feature::BatchMarks)
            && self.selected.len() > 1
            && self
                .preview
                .is_some_and(|index| self.selected.contains(&index));
        if batch {
            ui.checkbox(&mut self.batch_marks, "選択したファイルにも適用");
        }
        let mut clear_categories = false;
        let mut assign_categories = BTreeSet::new();
        if self.enabled(Feature::Rating) {
            self.rating_editor(ui, &mut marks.stars);
        }
        if self.enabled(Feature::Check) {
            ui.checkbox(&mut marks.checked, "チェック");
        }
        if self.enabled(Feature::ColorLabel) {
            egui::ComboBox::from_id_salt("photo-label")
                .selected_text(self.settings.color_name(marks.color))
                .show_ui(ui, |ui| {
                    for value in 0..=5 {
                        ui.selectable_value(
                            &mut marks.color,
                            value,
                            self.settings.color_name(value),
                        );
                    }
                });
        }
        if self.enabled(Feature::Notes) {
            let note = ui.add(
                egui::TextEdit::multiline(&mut marks.note)
                    .desired_rows(2)
                    .desired_width(ui.available_width())
                    .hint_text("メモ"),
            );
            self.keyboard_editing |= note.has_focus();
        }
        if self.enabled(Feature::Categories) {
            ui.horizontal_wrapped(|ui| {
                for existing in marks.categories.clone() {
                    if ui
                        .small_button(format!("{existing} ×"))
                        .on_hover_text("写真からカテゴリを外す")
                        .clicked()
                    {
                        marks.categories.remove(&existing);
                    }
                }
            });
            ui.horizontal(|ui| {
                let entry = ui.add(
                    egui::TextEdit::singleline(&mut self.category_input)
                        .desired_width((ui.available_width() - 58.0).max(55.0))
                        .hint_text("カテゴリ / 子カテゴリ"),
                );
                self.keyboard_editing |= entry.has_focus();
                if ui.small_button("追加").clicked()
                    || entry.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
                {
                    let cleaned = crate::settings::normalize_category(&self.category_input);
                    if !cleaned.is_empty() {
                        assign_categories.insert(cleaned);
                        self.category_input.clear();
                    }
                }
            });
            if self.enabled(Feature::CategorySets) && !self.library.category_sets().is_empty() {
                ui.menu_button("セットを適用", |ui| {
                    for (name, categories) in self.library.category_sets() {
                        if ui
                            .add_enabled(!categories.is_empty(), egui::Button::new(name))
                            .clicked()
                        {
                            assign_categories.extend(categories.iter().cloned());
                            ui.close();
                        }
                    }
                });
            }
            marks.categories.extend(assign_categories.iter().cloned());
            if !marks.categories.is_empty() || batch && self.batch_marks {
                if ui.small_button("カテゴリをすべて外す").clicked() {
                    marks.categories.clear();
                    clear_categories = true;
                }
            }
        }
        if marks != before
            || clear_categories
            || batch && self.batch_marks && !assign_categories.is_empty()
        {
            if batch && self.batch_marks {
                let paths = self
                    .order
                    .iter()
                    .copied()
                    .filter(|index| self.selected.contains(index))
                    .map(|index| &self.photos[index].path)
                    .filter(|item| item.as_ref() != path);
                for target in paths {
                    let mut entry = self.library.marks(target).cloned().unwrap_or_default();
                    if before.stars != marks.stars {
                        entry.stars = marks.stars;
                    }
                    if before.color != marks.color {
                        entry.color = marks.color;
                    }
                    if before.checked != marks.checked {
                        entry.checked = marks.checked;
                    }
                    if before.note != marks.note {
                        entry.note.clone_from(&marks.note);
                    }
                    if clear_categories {
                        entry.categories.clear();
                    } else {
                        for category in before.categories.difference(&marks.categories) {
                            entry.categories.remove(category);
                        }
                        entry
                            .categories
                            .extend(marks.categories.difference(&before.categories).cloned());
                        entry.categories.extend(assign_categories.iter().cloned());
                    }
                    self.library.update(target, entry);
                }
            }
            self.library.update(path, marks);
            self.marks_changed();
        }
    }

    pub(super) fn rating_editor(&self, ui: &mut Ui, stars: &mut u8) {
        ui.horizontal_wrapped(|ui| {
            for value in 1..=5 {
                let hint = self.settings.rating_name(value).map_or_else(
                    || format!("{value}つ星"),
                    |name| format!("{value}つ星 · {name}"),
                );
                if ui
                    .selectable_label(*stars >= value, "★")
                    .on_hover_text(hint)
                    .clicked()
                {
                    *stars = if *stars == value { 0 } else { value };
                }
            }
        });
    }

    pub(super) fn marks_changed(&mut self) {
        self.invalidate_mark_sort();
        self.write_marks_at = Some(Instant::now() + Duration::from_millis(450));
        if let Some((name, rule)) = &mut self.smart_album
            && let Some(updated) = self.library.smart_albums().get(name)
        {
            *rule = updated.clone();
            rule.filename = rule.filename.trim().to_lowercase();
        }
        if self.checked_only
            || self.minimum_stars > 0
            || self.category_filter.is_some()
            || self.color_filter.is_some()
            || self.smart_album.is_some()
            || !self.filter_key.is_empty() && self.enabled(Feature::LabelQuickSearch)
        {
            self.sort_and_filter();
        }
    }

    pub(super) fn flush_marks(&mut self, ctx: &Context) {
        let Some(when) = self.write_marks_at else {
            return;
        };
        let now = Instant::now();
        if when <= now {
            self.write_marks_at = None;
            self.save_error = self.save_library().err().map(|error| error.to_string());
        } else {
            ctx.request_repaint_after(when - now);
        }
    }

    pub(super) fn details_list(&mut self, ui: &mut Ui, thumbnails: bool) {
        if thumbnails {
            self.grid_selection
                .begin(self.enabled(Feature::Selection) && self.enabled(Feature::DragSelection));
        } else {
            self.pause_photo_thumbnails();
            self.pause_large_thumbnails();
            if self.thumbs.len() > 350 {
                self.thumbs.retain(|&index, _| self.preview == Some(index));
            }
        }
        let columns = self.active_detail_columns();
        self.detail_columns.require_tags(&columns);
        let pane_width = (ui.available_width() - 14.0).max(1.0);
        let image_edge =
            thumbnails.then(|| self.settings.detail_thumbnail_edge.min(pane_width * 0.25));
        let spacing = ui.spacing().item_spacing;
        let desired: f32 = columns.iter().map(Column::width).sum();
        let extra_columns = columns.len() > 4
            || columns
                .iter()
                .any(|column| matches!(column, Column::Tag { .. }));
        let width = if extra_columns {
            pane_width.max(
                165.0
                    + desired
                    + spacing.x * columns.len() as f32
                    + image_edge.map_or(0.0, |edge| edge + spacing.x + 2.0 * DETAIL_INSET),
            )
        } else {
            pane_width
        };
        let available = image_edge.map_or(width, |edge| {
            (width - edge - spacing.x - 2.0 * DETAIL_INSET).max(1.0)
        });
        let column_spacing = spacing.x.min(available / (columns.len() + 1) as f32);
        let total_spacing = column_spacing * columns.len() as f32;
        let ratio = if extra_columns {
            1.0
        } else {
            ((available * 0.70 - total_spacing).max(0.0) / desired.max(1.0)).min(1.0)
        };
        let layout = DetailLayout {
            width,
            image_edge,
            name_width: (available - desired * ratio - total_spacing).max(1.0),
            ratio,
            columns,
        };
        if width > pane_width {
            egui::ScrollArea::horizontal()
                .id_salt(("details-horizontal", thumbnails, self.folder_ticket))
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    ui.set_min_width(layout.width + 14.0);
                    self.detail_table(ui, &layout, column_spacing);
                });
        } else {
            self.detail_table(ui, &layout, column_spacing);
        }
    }

    fn detail_table(&mut self, ui: &mut Ui, layout: &DetailLayout, column_spacing: f32) {
        let thumbnails = layout.image_edge.is_some();
        let folder_count = self.folder_count();
        let spacing = ui.spacing().item_spacing;
        ui.horizontal(|ui| {
            if let Some(edge) = layout.image_edge {
                ui.allocate_space(vec2(DETAIL_INSET + edge, 24.0));
            }
            ui.spacing_mut().item_spacing.x = column_spacing;
            detail_cell(ui, layout.name_width, RichText::new("ファイル名").strong());
            for column in &layout.columns {
                let cell = detail_cell(
                    ui,
                    column.width() * layout.ratio,
                    RichText::new(column.label()).strong(),
                );
                if let Column::Tag { name, .. } = column {
                    cell.on_hover_text(name.as_str());
                } else if let Some(feature) = column.feature() {
                    cell.on_hover_text(feature.help());
                }
            }
        });
        let mut visible = 0..0;
        let mut open_folder = None;
        let grouped_rows = self.grouping.rows(folder_count, self.order.len(), 1);
        let row_height = layout.row_height();
        let top = |row: usize| {
            let compact = row.min(folder_count) + grouped_rows.headings_before(row);
            (row - compact) as f32 * (row_height + spacing.y)
                + compact as f32 * (DETAIL_ROW_HEIGHT + spacing.y)
        };
        let row_count = grouped_rows.len();
        let mut area = egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .id_salt(("details", thumbnails, self.folder_ticket));
        if let Some((position, inset)) = self.scroll_anchor.restore(&self.order) {
            let row = grouped_rows.row_for_file(position);
            area = area.vertical_scroll_offset((top(row) - inset).max(0.0));
        }
        let output = area.show_viewport(ui, |ui, viewport| {
            if thumbnails {
                self.grid_selection.scroll(ui);
            }
            let (mut first, mut end) = (0, row_count);
            while first < end {
                let mid = first + (end - first) / 2;
                if top(mid + 1) <= viewport.min.y {
                    first = mid + 1;
                } else {
                    end = mid;
                }
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(top(first));
            for row in first..row_count {
                if top(row) > viewport.max.y + spacing.y {
                    break;
                }
                let position = match grouped_rows.row(row) {
                    grouping::Row::Heading(section) => {
                        grouping::heading(ui, section, layout.width, DETAIL_ROW_HEIGHT);
                        ui.add_space(spacing.y);
                        continue;
                    }
                    grouping::Row::Items(items) => {
                        grouping::include_files(&mut visible, &items, folder_count);
                        items.start
                    }
                };
                if position < folder_count {
                    if self
                        .folder_card(
                            ui,
                            position,
                            vec2(layout.width, DETAIL_ROW_HEIGHT),
                            grid::TilePaint::default(),
                        )
                        .clicked()
                    {
                        open_folder = Some(position);
                    }
                    ui.add_space(spacing.y);
                    continue;
                }
                let position = position - folder_count;
                let index = self.order[position];
                let row_rect =
                    Rect::from_min_size(ui.next_widget_position(), vec2(layout.width, row_height));
                self.scroll_anchor.record(index, row_rect, ui.clip_rect());
                let name = format!(
                    "{}   {}",
                    self.list_filename(index),
                    self.mark_summary(index)
                );
                let path = Arc::clone(&self.photos[index].path);
                let response = if let Some(edge) = layout.image_edge {
                    self.thumbnail_detail_row(ui, index, &name, layout, edge, column_spacing)
                } else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = column_spacing;
                        let button = egui::Button::new(name)
                            .truncate()
                            .selected(self.selected.contains(&index));
                        let response = ui.add_sized([layout.name_width, 24.0], button);
                        self.detail_values(ui, index, layout);
                        response
                    })
                    .inner
                };
                if response.double_clicked() {
                    self.open_photo(position);
                } else if response.clicked() {
                    self.pick(position, ui.input(|input| input.modifiers));
                }
                self.file_context(response, &path);
                ui.add_space(
                    spacing.y
                        + if thumbnails {
                            0.0
                        } else {
                            DETAIL_ROW_HEIGHT - 24.0
                        },
                );
            }
            ui.set_min_height(top(row_count));
        });
        if thumbnails {
            let clipped = output.inner_rect.intersect(ui.clip_rect());
            let offset = output.state.unclamped_offset() + (clipped.min - output.inner_rect.min);
            self.finish_grid_selection(ui, clipped, offset);
        }
        if let Some(position) = open_folder {
            self.open(self.subfolders[position].path.clone(), ui.ctx());
            return;
        }
        let in_browser = self.viewer.is_none();
        if in_browser {
            if let Some(edge) = layout.image_edge {
                self.request_thumbnails(visible.clone(), 1, ui.ctx());
                self.request_large_thumbnails(ui.ctx(), edge, visible.clone());
            } else {
                self.request_media_thumbnails(0..0);
            }
            self.request_detail_tags(ui.ctx(), visible.clone());
        }
        #[cfg(feature = "qa")]
        self.verify_details(ui.ctx(), thumbnails, visible.clone());
        if in_browser
            && !visible.is_empty()
            && layout.columns.iter().any(Column::uses_file_properties)
        {
            let included = visible.start.saturating_sub(8)..(visible.end + 8).min(self.order.len());
            if self.detail_info.len() > 520 {
                let retained: BTreeSet<_> = self.order[included.clone()].iter().copied().collect();
                self.detail_info.retain(|index, _| retained.contains(index));
            }
            let jobs: Vec<_> = visible
                .clone()
                .chain(visible.end..included.end)
                .chain(included.start..visible.start)
                .map(|position| self.order[position])
                .filter(|index| !self.detail_info.contains_key(index))
                .map(|index| Job {
                    info_only: true,
                    ..self.job(index)
                })
                .collect();
            if !jobs.is_empty() {
                self.detail_decode
                    .get_or_insert_with(|| Pool::new(1, PoolKind::Properties, None, ui.ctx()));
            }
            if let Some(pool) = &self.detail_decode {
                pool.prioritize(jobs);
            }
        } else if let Some(pool) = &self.detail_decode {
            pool.prioritize([]);
        }
    }

    fn thumbnail_detail_row(
        &mut self,
        ui: &mut Ui,
        index: usize,
        name: &str,
        layout: &DetailLayout,
        edge: f32,
        column_spacing: f32,
    ) -> egui::Response {
        let selected = self.selected.contains(&index);
        #[cfg(windows)]
        let drag_files =
            selected && self.enabled(Feature::DragFileTransfer) && self.file_action_ready();
        #[cfg(not(windows))]
        let drag_files = false;
        let sense = if drag_files {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let (rect, response) =
            ui.allocate_exact_size(vec2(layout.width, layout.row_height()), sense);
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
        self.grid_selection.record(Some(index), rect);
        #[cfg(windows)]
        if drag_files
            && response.drag_started_by(egui::PointerButton::Primary)
            && !self.grid_selection.selecting()
            && !ui.input(|input| input.modifiers.command || input.modifiers.shift)
        {
            self.start_file_drag(index, ui.ctx());
        }
        let painter = ui.painter();
        if selected || response.hovered() {
            let fill = if selected {
                accent_color().gamma_multiply(0.14)
            } else {
                tile_fill()
            };
            painter.rect_filled(rect, 5.0, fill);
        }
        if selected || response.has_focus() {
            painter.rect_stroke(
                rect,
                5.0,
                Stroke::new(1.0, accent_color()),
                StrokeKind::Inside,
            );
        } else {
            painter.hline(
                rect.x_range(),
                rect.bottom(),
                Stroke::new(1.0, divider_color()),
            );
        }
        let content = rect.shrink(DETAIL_INSET);
        let image = Rect::from_min_size(content.min, Vec2::splat(edge));
        painter.rect_filled(image, 3.0, surface_fill());
        let texture = self
            .large_thumbs
            .get(&index)
            .and_then(Option::as_ref)
            .or_else(|| self.thumbs.get(&index).and_then(Option::as_ref));
        if let Some(extra) = self.photos[index].extra {
            let label = if edge < 52.0 {
                if extra == crate::catalog::ExtraFile::Audio {
                    "音声"
                } else {
                    "関連"
                }
            } else {
                extra.label()
            };
            painter.text(
                image.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(10.5),
                muted_text(),
            );
        } else if let Some(texture) = texture {
            draw_photo(ui, image, texture);
        } else {
            Icon::Photo.paint_scaled(
                painter,
                image.center(),
                muted_text(),
                (edge / 36.0).min(1.0),
            );
        }
        if self.photos[index].video {
            let mark = Rect::from_center_size(image.center(), Vec2::splat(edge.min(22.0)));
            painter.rect_filled(mark, 4.0, surface_fill());
            Icon::Play.paint_scaled(painter, mark.center(), text_ink(), (edge / 24.0).min(0.8));
        }
        let mut cells = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    pos2(image.right() + column_spacing, content.top()),
                    content.max,
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        cells.spacing_mut().item_spacing.x = column_spacing;
        detail_cell(&mut cells, layout.name_width, name);
        self.detail_values(&mut cells, index, layout);
        response
    }

    fn detail_values(&self, ui: &mut Ui, index: usize, layout: &DetailLayout) {
        let properties = self.detail_info.get(&index);
        let path = &self.photos[index].path;
        for column in &layout.columns {
            let info = properties.and_then(Option::as_ref);
            let value: Option<std::borrow::Cow<'_, str>> = match column {
                Column::Format => path
                    .extension()
                    .map(|extension| extension.to_string_lossy().to_uppercase().into()),
                Column::Size => info.map(|value| detail_size(value.bytes).into()),
                Column::Modified => info
                    .and_then(|value| value.modified.as_deref())
                    .map(Into::into),
                Column::Created => info
                    .and_then(|value| value.created.as_deref())
                    .map(Into::into),
                Column::Dimensions => info
                    .and_then(|value| value.dimensions)
                    .map(|(width, height)| format!("{width} × {height}").into()),
                Column::Tag { name, .. } => Some(self.detail_columns.cell(index, name)),
            };
            let shown = if column.uses_file_properties() && properties.is_none() {
                "…"
            } else {
                "—"
            };
            let cell = detail_cell(
                ui,
                column.width() * layout.ratio,
                value.as_deref().unwrap_or(shown),
            );
            if let Some(value) = value {
                cell.on_hover_text(value.as_ref());
            }
        }
    }

    #[cfg(feature = "qa")]
    fn verify_details(&mut self, ctx: &Context, thumbnails: bool, visible: std::ops::Range<usize>) {
        let files = &self.order[visible];
        let stills = files.iter().filter(|&&index| self.photos[index].is_still());
        let still_count = stills.clone().count();
        let has_video = files.iter().any(|&index| self.photos[index].video);
        let loaded = stills
            .filter(|index| self.thumbs.get(index).is_some_and(Option::is_some))
            .count();
        let video_ready = files.iter().any(|&index| {
            self.photos[index].video && self.thumbs.get(&index).is_some_and(Option::is_some)
        });
        let tag_ready = crate::qa::detail_tag().is_none_or(|expected| {
            files
                .iter()
                .any(|&index| self.detail_columns.has_value(index, &expected))
        });
        self.verify_group_surface(ctx, !thumbnails || loaded > 0);
        if !crate::qa::details() && !thumbnails {
            return;
        }
        let details_ready = self
            .detail_info
            .values()
            .flatten()
            .any(|p| p.bytes > 0 && p.modified.is_some() && p.dimensions.is_some());
        if let Some(probe) = &mut self.probe {
            if crate::qa::details() {
                let media_ready = loaded == still_count && (!has_video || video_ready);
                if details_ready && tag_ready && (!thumbnails || media_ready) {
                    probe.details_ready(ctx);
                }
            } else {
                probe.gallery(ctx, loaded, still_count, details_ready, video_ready);
            }
        }
    }

    fn draw_browser_preview(
        &self,
        ui: &mut Ui,
        size: Vec2,
        index: Option<usize>,
    ) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        ui.painter().rect_filled(rect, 4.0, surface_fill());
        let message = if let Some(index) = index {
            let video = self.photos[index].video;
            let texture = self
                .full
                .get(&index)
                .and_then(Option::as_ref)
                .or_else(|| self.thumbs.get(&index).and_then(Option::as_ref));
            if let Some(texture) = texture {
                let drawn = draw_photo(ui, rect.shrink(5.0), texture);
                if !video {
                    self.draw_clipping(ui, index, drawn);
                }
                return response;
            }
            if video {
                "動画"
            } else if self.full.contains_key(&index) {
                "表示できません"
            } else {
                "読み込み中…"
            }
        } else {
            "サムネイルを選ぶとここにプレビューします"
        };
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            message,
            FontId::proportional(13.0),
            muted_text(),
        );
        response
    }

    fn open_browser_preview(&mut self, index: usize) {
        if (!self.photos[index].video || self.enabled(Feature::VideoPlayback))
            && let Some(position) = self.order.iter().position(|&item| item == index)
        {
            self.open_photo(position);
        }
    }

    pub(super) fn vertical_filmstrip(&self) -> bool {
        self.settings.filmstrip_direction == FilmstripDirection::Vertical
            && self.enabled(Feature::FilmstripOrientation)
    }

    pub(super) fn filmstrip(&mut self, ui: &mut Ui) {
        #[cfg(feature = "qa")]
        if crate::qa::filmstrip()
            && self.preview.is_none()
            && let Some(position) = self
                .order
                .iter()
                .position(|&index| self.photos[index].is_still())
        {
            self.pick(position, egui::Modifiers::NONE);
        }
        let vertical = self.vertical_filmstrip();
        let preview = self.filmstrip_preview_visible();
        let max_width = if vertical && preview {
            ui.available_width() * 0.36 - 18.0
        } else if !vertical && preview {
            ui.available_height() * 0.46
        } else {
            ui.available_width() - 18.0
        };
        let width = self.settings.tile_width.min(max_width.max(48.0));
        let labels = self.tile_content(vec2(width, width)).caption_height();
        let height = width * 0.76 + 6.0 + labels;
        let item = vec2(width, height);
        if !preview {
            self.filmstrip_thumbnails(ui, item, vertical);
            return;
        }
        let panel = if vertical {
            egui::Panel::left("vertical-filmstrip").exact_size(width + 20.0)
        } else {
            egui::Panel::bottom("horizontal-filmstrip").exact_size(height + 20.0)
        };
        panel
            .frame(
                egui::Frame::new()
                    .fill(tile_fill())
                    .inner_margin(egui::Margin::symmetric(3, 4)),
            )
            .show(ui, |ui| self.filmstrip_thumbnails(ui, item, vertical));
        let selected = self.preview.filter(|&index| self.photos[index].is_visual());
        if self.clip_visible()
            && let Some(index) = selected.filter(|&index| self.photos[index].is_still())
        {
            self.inspect_photo(ui.ctx(), index);
        }
        let size = ui.available_size().max(Vec2::splat(1.0));
        let response = self.draw_browser_preview(ui, size, selected);
        if let Some(index) = selected
            && response.double_clicked()
        {
            self.open_browser_preview(index);
        }
        #[cfg(feature = "qa")]
        if crate::qa::filmstrip()
            && selected.is_some_and(|index| self.full.get(&index).is_some_and(Option::is_some))
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ui.ctx(), "filmstrip.png");
        }
    }

    fn filmstrip_thumbnails(&mut self, ui: &mut Ui, item: Vec2, vertical: bool) {
        let mut visible = 0..0;
        let folder_count = self.folder_count();
        let grouped_rows = self.grouping.rows(folder_count, self.order.len(), 1);
        let count = grouped_rows.len();
        let mut open_folder = None;
        let axis = usize::from(vertical);
        let step = item[axis] + 8.0;
        let mut area = if vertical {
            egui::ScrollArea::vertical()
        } else {
            egui::ScrollArea::horizontal()
        }
        .id_salt(("filmstrip", vertical, self.folder_ticket));
        if let Some((position, inset)) = self.scroll_anchor.restore(&self.order) {
            let row = grouped_rows.row_for_file(position);
            let offset = (row as f32 * step - inset).max(0.0);
            area = if vertical {
                area.vertical_scroll_offset(offset)
            } else {
                area.horizontal_scroll_offset(offset)
            };
        }
        area.show_viewport(ui, |ui, viewport| {
            let start = (viewport.min[axis].max(0.0) / step) as usize;
            let end = (((viewport.max[axis] / step).ceil() as usize) + 1).min(count);
            let positions = start.min(end)..end;
            let layout = if vertical {
                ui.set_min_height(step * count as f32);
                Layout::top_down(Align::Min)
            } else {
                ui.set_min_width(step * count as f32);
                Layout::left_to_right(Align::Min)
            };
            ui.spacing_mut().item_spacing[axis] = 8.0;
            ui.with_layout(layout, |ui| {
                ui.add_space((positions.start as f32 * step - 8.0).max(0.0));
                for row in positions {
                    let position = match grouped_rows.row(row) {
                        grouping::Row::Heading(section) => {
                            grouping::filmstrip_heading(ui, section, item);
                            continue;
                        }
                        grouping::Row::Items(items) => {
                            grouping::include_files(&mut visible, &items, folder_count);
                            items.start
                        }
                    };
                    if position < folder_count {
                        if self
                            .folder_card(ui, position, item, grid::TilePaint::default())
                            .clicked()
                        {
                            open_folder = Some(position);
                        }
                    } else {
                        self.card(
                            ui,
                            position - folder_count,
                            item,
                            grid::TilePaint::default(),
                        );
                    }
                }
            });
        });
        if let Some(position) = open_folder {
            self.open(self.subfolders[position].path.clone(), ui.ctx());
            return;
        }
        self.request_thumbnails(visible.clone(), 8, ui.ctx());
        self.request_large_thumbnails(ui.ctx(), item.x, visible);
    }

    pub(super) fn mark_summary(&self, index: usize) -> String {
        let Some(Marks {
            stars,
            checked,
            color,
            ..
        }) = self.library.marks(&self.photos[index].path)
        else {
            return String::new();
        };
        let rating = if self.enabled(Feature::Rating) && *stars > 0 {
            format!("★{stars}")
        } else {
            String::new()
        };
        let check = if self.enabled(Feature::Check) && *checked {
            " ✓"
        } else {
            ""
        };
        let label = if self.enabled(Feature::ColorLabel) && *color > 0 {
            self.settings.color_name(*color)
        } else {
            ""
        };
        [rating.as_str(), check, label].join(" ")
    }

    pub(super) fn color_label(&self, index: usize) -> Option<Color32> {
        self.library
            .marks(&self.photos[index].path)
            .filter(|mark| mark.color > 0 && self.enabled(Feature::ColorLabel))
            .and_then(|mark| LABEL_COLORS.get(usize::from(mark.color)).copied())
    }

    pub(super) fn file_context(&mut self, response: egui::Response, path: &Path) {
        let reveal = self.enabled(Feature::Reveal);
        let external = cfg!(windows) && self.enabled(Feature::ExternalOpen);
        let quick_marks = self.enabled(Feature::ThumbnailMarks)
            && (self.enabled(Feature::Rating) || self.enabled(Feature::ColorLabel));
        let rebuild_thumbnail = self.enabled(Feature::RefreshThumbnails);
        if reveal
            || external
            || quick_marks
            || cfg!(windows) && self.enabled(Feature::PhotoSets)
            || cfg!(windows)
                && (self.enabled(Feature::FileMove)
                    || self.enabled(Feature::Quarantine)
                    || self.enabled(Feature::FileRename)
                    || self.enabled(Feature::FileCopy))
            || rebuild_thumbnail && crate::catalog::supported(path)
        {
            response.context_menu(|ui| {
                let custom = self.enabled(Feature::CustomContextMenu);
                let controls = &self.settings.controls;
                let order = if custom {
                    controls.context_order()
                } else {
                    ContextItem::ALL
                };
                let shown = order.map(|item| !custom || !controls.context_hidden.contains(&item));
                #[cfg(windows)]
                let paths = [path.to_owned()];
                for (item, shown) in order.into_iter().zip(shown) {
                    if !shown {
                        continue;
                    }
                    match item {
                        #[cfg(windows)]
                        ContextItem::PhotoSet
                            if self.enabled(Feature::PhotoSets)
                                && crate::file_ops::photo_set_key(path).is_some() =>
                        {
                            if ui.button(item.label()).clicked()
                                && let Some(index) = self
                                    .photos
                                    .iter()
                                    .position(|photo| photo.path.as_ref() == path)
                            {
                                self.open_photo_set(index, ui.ctx());
                                ui.close();
                            }
                        }
                        ContextItem::Marks if quick_marks => self.quick_mark_commands(ui, path),
                        ContextItem::RefreshThumbnail
                            if rebuild_thumbnail && crate::catalog::supported(path) =>
                        {
                            if ui.button(item.label()).clicked() {
                                self.rebuild_thumbnail_paths([Arc::from(path)].into(), ui.ctx());
                                ui.close();
                            }
                        }
                        #[cfg(windows)]
                        ContextItem::Reveal if reveal => {
                            if ui.button(item.label()).clicked() {
                                let _ = std::process::Command::new("explorer.exe")
                                    .arg(format!("/select,{}", path.display()))
                                    .spawn();
                                ui.close();
                            }
                        }
                        #[cfg(windows)]
                        ContextItem::OpenDefault if external => {
                            if ui.button(item.label()).clicked() {
                                self.open_default_app(path);
                                ui.close();
                            }
                        }
                        #[cfg(windows)]
                        ContextItem::Rename
                        | ContextItem::Move
                        | ContextItem::Copy
                        | ContextItem::Quarantine => {
                            self.organize_file_command(ui, item, &paths);
                        }
                        _ => {}
                    }
                }
            });
        }
    }

    fn quick_mark_commands(&mut self, ui: &mut Ui, path: &Path) {
        let mut marks = self.library.marks(path).cloned().unwrap_or_default();
        let previous = (marks.stars, marks.color);
        if self.enabled(Feature::Rating) {
            ui.menu_button("星の評価", |ui| {
                if ui.selectable_value(&mut marks.stars, 0, "星なし").clicked() {
                    ui.close();
                }
                for stars in 1..=5 {
                    let label = self
                        .settings
                        .rating_name(stars)
                        .map_or_else(|| format!("★{stars}"), |name| format!("★{stars}  {name}"));
                    if ui
                        .selectable_value(&mut marks.stars, stars, label)
                        .clicked()
                    {
                        ui.close();
                    }
                }
            });
        }
        if self.enabled(Feature::ColorLabel) {
            ui.menu_button("色ラベル", |ui| {
                for color in 0..=5 {
                    if ui
                        .selectable_value(&mut marks.color, color, self.settings.color_name(color))
                        .clicked()
                    {
                        ui.close();
                    }
                }
            });
        }
        if (marks.stars, marks.color) != previous {
            self.library.update(path, marks);
            self.marks_changed();
        }
    }

    pub(super) fn label_preferences(&mut self, ui: &mut Ui) {
        let mut changed = false;
        if self.enabled(Feature::ColorNames) {
            ui.collapsing("色ラベルの名前", |ui| {
                for (index, name) in crate::settings::LABEL_NAMES.into_iter().enumerate() {
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.settings.color_names[index])
                            .hint_text(name)
                            .char_limit(32),
                    );
                    changed |= response.changed();
                    self.keyboard_editing |= response.has_focus();
                }
            });
        }
        if self.enabled(Feature::RatingNames) {
            ui.collapsing("星の表示名", |ui| {
                for (index, name) in self.settings.rating_names.iter_mut().enumerate() {
                    let response = ui.add(
                        egui::TextEdit::singleline(name)
                            .hint_text(format!("{}つ星", index + 1))
                            .char_limit(32),
                    );
                    changed |= response.changed();
                    self.keyboard_editing |= response.has_focus();
                }
            });
        }
        if changed {
            self.persist();
            if self.smart_album.is_some()
                || !self.filter_key.is_empty() && self.enabled(Feature::LabelQuickSearch)
            {
                self.sort_and_filter();
            }
        }
    }

    pub(super) fn update_features(&mut self, ctx: &Context, updates: &[(Feature, bool)]) {
        if updates.is_empty() {
            return;
        }
        let was_recursive = self.enabled(Feature::Recursive) && self.settings.recursive;
        let was_hidden = self.enabled(Feature::HiddenEntries);
        let file_types_changed = updates.iter().any(|(feature, _)| {
            matches!(
                feature,
                Feature::ImageFiles
                    | Feature::RawFiles
                    | Feature::OpenExrFiles
                    | Feature::RadianceHdrFiles
                    | Feature::VideoFiles
                    | Feature::PdfFiles
                    | Feature::AudioEntries
                    | Feature::SidecarEntries
            )
        });
        let format_changed = updates
            .iter()
            .any(|(feature, _)| *feature == Feature::FormatPresets);
        let show_tree_changed = updates
            .iter()
            .any(|&(feature, on)| feature == Feature::FolderTree && on);
        let filtering_changed = updates.iter().any(|(feature, _)| {
            matches!(
                feature,
                Feature::RatingFilter
                    | Feature::Rating
                    | Feature::Check
                    | Feature::ColorFilter
                    | Feature::ColorLabel
                    | Feature::Categories
                    | Feature::CategoryFilter
                    | Feature::Uncategorized
                    | Feature::FilenameFilter
                    | Feature::LabelQuickSearch
                    | Feature::ColorNames
                    | Feature::RatingNames
                    | Feature::MediaFilter
                    | Feature::Sort
                    | Feature::GroupFiles
                    | Feature::SortProperties
                    | Feature::SortCapture
                    | Feature::SortMarks
                    | Feature::VideoFiles
                    | Feature::ImageFiles
                    | Feature::OpenExrFiles
                    | Feature::RadianceHdrFiles
                    | Feature::SidecarEntries
                    | Feature::AudioEntries
                    | Feature::PdfFiles
                    | Feature::RawFiles
                    | Feature::PhotoSets
            )
        });
        for &(feature, enabled) in updates {
            self.settings.set(feature, enabled);
            if enabled && self.dock_enabled() {
                if let Some(pane) = match feature {
                    Feature::Preview => Some(Pane::Preview),
                    Feature::Info => Some(Pane::Information),
                    Feature::InspectorMarks => Some(Pane::Marks),
                    Feature::FolderTree => Some(Pane::Navigation),
                    _ => None,
                } {
                    self.dock_focus = Some(pane);
                }
            }
        }
        if updates
            .iter()
            .any(|(feature, _)| *feature == Feature::AppearanceOptions)
        {
            appearance::apply(ctx, self.active_appearance());
        }
        if format_changed && !self.custom_controls.format_suspended {
            self.format_extensions = custom_controls::active_extensions(&self.settings);
        }
        if updates
            .iter()
            .any(|(feature, _)| *feature == Feature::EmbeddedThumbnails)
        {
            for pool in [&self.grid_decode, &self.raw_thumbs]
                .into_iter()
                .chain(&self.hdr_thumbs)
            {
                pool.discard_thumbnail_jobs();
            }
            self.thumbs.retain(|&index, _| self.photos[index].video);
            if let Some(pool) = &self.large_thumb_decode {
                pool.discard_thumbnail_jobs();
            }
            self.large_thumbs.clear();
            self.photo_rows.clear();
        }
        if updates.iter().any(|(feature, _)| {
            matches!(
                feature,
                Feature::FolderThumbnails
                    | Feature::FolderEntries
                    | Feature::EmbeddedThumbnails
                    | Feature::RawFiles
                    | Feature::RawThumbnails
                    | Feature::VideoFiles
                    | Feature::VideoThumbs
                    | Feature::PdfFiles
                    | Feature::OpenExrFiles
                    | Feature::RadianceHdrFiles
                    | Feature::HiddenEntries
            )
        }) {
            self.folder_covers.clear();
        }
        if let Some(path) = self.folder.clone().filter(|_| show_tree_changed) {
            self.tree.reveal(&path);
        }
        if !self.enabled(Feature::FilenameFilter) {
            self.filter.clear();
            self.filter_key.clear();
        }
        if !self.enabled(Feature::MediaFilter) || !self.enabled(Feature::VideoFiles) {
            self.media_filter = MediaFilter::All;
        }
        if !self.enabled(Feature::RatingFilter) || !self.enabled(Feature::Rating) {
            self.minimum_stars = 0;
        }
        if !self.enabled(Feature::RatingFilter) || !self.enabled(Feature::Check) {
            self.checked_only = false;
        }
        if !self.enabled(Feature::ColorFilter) || !self.enabled(Feature::ColorLabel) {
            self.color_filter = None;
        }
        if !self.category_panel_enabled() {
            self.category_filter = None;
        }
        if !self.enabled(Feature::Uncategorized)
            && self.category_filter == Some(CategoryChoice::Uncategorized)
        {
            self.category_filter = None;
        }
        if !self.enabled(Feature::Selection) && self.selected.len() > 1 {
            self.selected = self.preview.into_iter().collect();
        }
        if updates.iter().any(|(feature, _)| {
            matches!(feature, Feature::DiskCache | Feature::RecentThumbnailCache)
        }) {
            self.apply_thumbnail_cache_settings(ctx);
        }
        if updates
            .iter()
            .any(|(feature, _)| matches!(feature, Feature::RawFiles | Feature::RawThumbnails))
            && (!self.enabled(Feature::RawThumbnails) || !self.enabled(Feature::RawFiles))
        {
            self.raw_thumbs.prioritize([]);
            self.thumbs.retain(|&index, _| !self.photos[index].raw);
        }
        if updates.contains(&(Feature::RawDisplay, false)) {
            self.raw_view.prioritize([]);
            self.full.retain(|&index, _| !self.photos[index].raw);
        }
        if !self.enabled(Feature::VideoThumbs) || !self.enabled(Feature::VideoFiles) {
            self.video_thumbs.prioritize([]);
            self.thumbs.retain(|&index, _| !self.photos[index].video);
        }
        let is_recursive = self.enabled(Feature::Recursive) && self.settings.recursive;
        let regular_list = self.list_path.is_some();
        #[cfg(windows)]
        let regular_list = regular_list && self.archive_view.is_none();
        #[cfg(windows)]
        let archive_disabled = self.archive_view.is_some() && !self.enabled(Feature::ArchiveBrowse);
        #[cfg(not(windows))]
        let archive_disabled = false;
        if is_recursive != was_recursive
            || self.enabled(Feature::HiddenEntries) != was_hidden
            || updates.iter().any(|&(feature, enabled)| {
                enabled && matches!(feature, Feature::SidecarEntries | Feature::AudioEntries)
            })
            || (regular_list && !self.enabled(Feature::OpenFileList))
            || archive_disabled
            || (self.active_album.is_some() && !self.enabled(Feature::Albums))
            || (self.smart_album.is_some() && !self.enabled(Feature::SmartAlbums))
            || (self.catalog_scope.is_some()
                && (updates
                    .iter()
                    .any(|(feature, _)| *feature == Feature::CatalogExclusions)
                    || !self.enabled(Feature::CatalogFolders)
                    || matches!(self.catalog_scope, Some(catalog_view::Scope::Folder(_)))
                        && !self.enabled(Feature::CatalogScopePanel)))
        {
            self.refresh(ctx);
        } else {
            if filtering_changed || format_changed {
                self.sort_and_filter();
                if (file_types_changed || format_changed) && !self.selected.is_empty() {
                    self.selected = self
                        .order
                        .iter()
                        .copied()
                        .filter(|index| self.selected.contains(index))
                        .collect();
                }
            }
            self.prioritize_view();
        }
        self.persist();
        ctx.request_repaint();
    }
}
