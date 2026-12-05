use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, Context, FontId, Key, Layout, Rect, RichText, Sense, Stroke,
    StrokeKind, TextureHandle, Ui, Vec2, ViewportCommand, pos2, vec2,
};

use crate::catalog::{Change, Orders, Photo, Scanner, Subfolder};
use crate::panel_layout::{Pane, PanelLayout, VisiblePanes};
use crate::photos::{self, Job, Pool, PoolKind, Rendered};
use crate::settings::{
    CategoryChoice, Feature, FilmstripDirection, FitMode, GROUPS, GroupBy, LayoutMode,
    LayoutSnapshot, Library, Marks, MediaFilter, Settings, SlideshowOrder, SlideshowScope,
    SmartRule, SortBy, ViewMode, ViewerBackground, ZoomCarry, ZoomStep, accepts_marks,
};
#[cfg(windows)]
use crate::tree;
use crate::tree::FolderTree;
use crate::{animation, duplicates, export, video};

mod advanced;
mod albums;
mod appearance;
#[cfg(windows)]
mod archive_browser;
#[cfg(windows)]
mod batch_converter;
#[cfg(windows)]
mod batch_renamer;
mod catalog_view;
mod categories;
mod chrome;
#[cfg(windows)]
mod contact_sheet;
mod custom_controls;
mod detail_columns;
mod dock_panels;
#[cfg(windows)]
mod document_creator;
#[cfg(windows)]
mod document_viewer;
mod duplicate_details;
mod editor;
#[cfg(windows)]
mod embedded_preview;
#[cfg(windows)]
mod explorer_preferences;
mod export_preview;
mod folder_covers;
mod generation_compare;
mod generation_groups;
mod grid;
mod grid_selection;
mod grouping;
mod help;
mod icons;
mod info;
mod inspection;
#[cfg(windows)]
mod intake_check;
#[cfg(windows)]
mod jpeg_transform;
mod keymap;
mod lists;
#[cfg(windows)]
mod live_slides;
#[cfg(windows)]
mod media_importer;
mod metadata_editor;
mod natural_grid;
#[cfg(windows)]
mod organize;
mod panels;
#[cfg(windows)]
mod photo_sets;
mod preferences;
#[cfg(windows)]
mod printing;
#[cfg(windows)]
mod quarantine_history;
#[cfg(windows)]
mod reserved_moves;
#[cfg(windows)]
mod review;
#[cfg(windows)]
mod review_projects;
mod scroll_anchor;
mod sessions;
mod similar;
mod slides;
mod smart_albums;
mod sorting;
#[cfg(windows)]
mod sorting_rules;
#[cfg(windows)]
mod stream_deck;
mod studio;
#[cfg(windows)]
mod text_search;
mod thumbnail_refresh;
#[cfg(windows)]
mod timestamp_editor;
#[cfg(windows)]
mod video_frame_dialog;
mod viewer;
mod xmp_sync;

pub(crate) use appearance::accent_color;
use appearance::{
    chrome_fill, divider_color, muted_text, panel_border, rail_fill, surface_fill, text_ink,
    tile_fill,
};
const SLIDE_FADE: Duration = Duration::from_millis(160);

type Images = HashMap<usize, Option<TextureHandle>>;

struct Viewer {
    sequence: Vec<usize>,
    position: usize,
    follows_scan: bool,
    playing: bool,
    slideshow_mode: bool,
    deadline: Option<Instant>,
    finished: bool,
    zoom: f32,
    pan: Vec2,
    wheel_remainder: f32,
    quarter_turns: u8,
    fit: FitMode,
    slideshow_order: SlideshowOrder,
    frame_at: Option<Instant>,
    delete_frame: Option<TextureHandle>,
    first_raw_grace: bool,
    whole_folder: bool,
}

struct FileLaunch {
    path: PathBuf,
    minimal: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum NavigationPage {
    Folders,
    Favorites,
    Categories,
    Albums,
    Catalog,
}

#[derive(Clone, Eq, PartialEq)]
enum BrowseTarget {
    Path(PathBuf),
    #[cfg(windows)]
    Archive(Arc<crate::archives::Gallery>),
    Album(String),
    SmartAlbum(String),
    Catalog(catalog_view::Scope),
}

pub struct Browser {
    #[cfg(windows)]
    stream_deck: stream_deck::Bridge,
    #[cfg(windows)]
    gallery_drop_area: Option<(u64, Rect)>,
    brand_icon: TextureHandle,
    dock_layout: Option<PanelLayout>,
    dock_visible: VisiblePanes,
    dock_focus: Option<Pane>,
    dock_save_at: Option<Instant>,
    scanner: Scanner,
    changes: Option<Receiver<Change>>,
    folder: Option<PathBuf>,
    list_path: Option<PathBuf>,
    #[cfg(windows)]
    archive_view: Option<Arc<crate::archives::Gallery>>,
    #[cfg(windows)]
    archive_panel: archive_browser::Panel,
    active_album: Option<String>,
    album_editor: albums::Editor,
    smart_album: Option<(String, SmartRule)>,
    smart_editor: smart_albums::Editor,
    catalog_scope: Option<catalog_view::Scope>,
    catalog_ui: catalog_view::Panel,
    list_sort: SortBy,
    list_sort_descending: bool,
    sorting: sorting::Sorting,
    list_skipped: usize,
    file_lists: lists::FileLists,
    problem: Option<String>,
    folder_ticket: u64,
    photos: Vec<Photo>,
    subfolders: Vec<Subfolder>,
    folder_covers: folder_covers::Covers,
    order: Vec<usize>,
    grouping: grouping::Groups,
    orders: Option<Orders>,
    selected: BTreeSet<usize>,
    grid_selection: grid_selection::Selection,
    scroll_anchor: scroll_anchor::ViewportAnchor,
    #[cfg(windows)]
    removed_from_view: BTreeSet<usize>,
    anchor: Option<usize>,
    preview: Option<usize>,
    thumbs: Images,
    thumbnail_refresh: thumbnail_refresh::ThumbnailRefresh,
    large_thumbs: Images,
    large_thumb_decode: Option<Pool>,
    photo_rows: natural_grid::Rows,
    full: Images,
    original_pixels: Images,
    originals_decode: Option<Pool>,
    checkerboard: Option<TextureHandle>,
    file_info: HashMap<usize, Option<u64>>,
    detail_info: HashMap<usize, Option<photos::Properties>>,
    detail_decode: Option<Pool>,
    detail_columns: detail_columns::Panel,
    metadata_panel: info::Panel,
    tag_editor: metadata_editor::Panel,
    xmp_sync: xmp_sync::Panel,
    generation_groups: generation_groups::Panel,
    #[cfg(windows)]
    contact_sheet: contact_sheet::Panel,
    #[cfg(windows)]
    document_creator: document_creator::Panel,
    #[cfg(windows)]
    video_frames: video_frame_dialog::Panel,
    #[cfg(windows)]
    printing: printing::Panel,
    #[cfg(windows)]
    batch_rename: batch_renamer::Panel,
    #[cfg(windows)]
    media_import: media_importer::Panel,
    #[cfg(windows)]
    intake_check: intake_check::Panel,
    #[cfg(windows)]
    sorting_rules: sorting_rules::Panel,
    #[cfg(windows)]
    timestamp_editor: timestamp_editor::Panel,
    #[cfg(windows)]
    batch_convert: batch_converter::Panel,
    inspection: inspection::Inspection,
    keymap: keymap::Panel,
    editor: editor::Panel,
    #[cfg(windows)]
    embedded_preview: embedded_preview::Panel,
    #[cfg(windows)]
    jpeg_transform: jpeg_transform::Panel,
    grid_decode: Pool,
    hdr_thumbs: Option<Pool>,
    thumbnail_cache: Arc<crate::thumbnail_cache::Cache>,
    raw_thumbs: Pool,
    raw_view: Pool,
    video_thumbs: Pool,
    view_decode: Pool,
    viewer: Option<Viewer>,
    minimal_viewer: bool,
    starting_viewer: Option<FileLaunch>,
    session_view: Option<sessions::OpenView>,
    slideshow_window: slides::SlideshowWindow,
    video_player: Option<(usize, video::Player)>,
    animation_worker: Option<animation::Worker>,
    animation_player: Option<(photos::Key, animation::Playback)>,
    #[cfg(windows)]
    document_viewer: document_viewer::Panel,
    soundtrack: Option<video::Soundtrack>,
    #[cfg(windows)]
    live_slides: Option<live_slides::LiveSlides>,
    #[cfg(windows)]
    live_dirty: Option<u64>,
    #[cfg(windows)]
    live_error: Option<String>,
    comparison: Option<studio::Comparison>,
    export_dialog: bool,
    export_recipe: export::Recipe,
    export_preview: export_preview::Panel,
    export_job: Option<Receiver<export::Progress>>,
    export_progress: Option<export::Progress>,
    duplicate_dialog: bool,
    duplicate_details: duplicate_details::Panel,
    duplicate_job: Option<duplicates::Search>,
    duplicate_report: Option<duplicates::Report>,
    similar: similar::SimilarSearch,
    advanced: advanced::Panel,
    #[cfg(windows)]
    file_actions: organize::FileActions,
    #[cfg(windows)]
    review: review::Review,
    #[cfg(windows)]
    review_projects: review_projects::ReviewProjects,
    #[cfg(windows)]
    reserved_moves: reserved_moves::ReservedMoves,
    #[cfg(windows)]
    photo_sets: photo_sets::PhotoSets,
    #[cfg(windows)]
    ocr: text_search::TextSearch,
    waiting_slideshow: Option<slides::StartRequest>,
    slideshow_no_items: bool,
    tree: FolderTree,
    navigation_page: NavigationPage,
    history: Vec<BrowseTarget>,
    history_index: usize,
    address: String,
    filter: String,
    filter_key: String,
    format_extensions: Vec<String>,
    media_filter: MediaFilter,
    minimum_stars: u8,
    checked_only: bool,
    color_filter: Option<u8>,
    category_filter: Option<CategoryChoice>,
    batch_marks: bool,
    category_input: String,
    category_manager: categories::Manager,
    empty_categories_only: bool,
    settings_open: bool,
    settings_category: &'static str,
    settings_query: String,
    custom_controls: custom_controls::Editor,
    help_open: bool,
    help_query: String,
    help_group: Option<&'static str>,
    help_scroll_reset: bool,
    keyboard_editing: bool,
    settings: Settings,
    library: Library,
    write_marks_at: Option<Instant>,
    save_video_volume_at: Option<Instant>,
    save_error: Option<String>,
    state: Option<PathBuf>,
    catalog_state: Option<PathBuf>,
    catalog_error: Option<String>,
    profile: Option<String>,
    portable: bool,
    portable_marker: Option<PathBuf>,
    #[cfg(windows)]
    explorer_menu: explorer_preferences::Panel,
    #[cfg(feature = "qa")]
    probe: Option<crate::qa::Probe>,
}

impl Browser {
    #[cfg(test)]
    fn with_state(ctx: &Context, folder: Option<PathBuf>, state: Option<PathBuf>) -> Self {
        Self::new(
            ctx,
            crate::launch::Launch {
                target: folder,
                state,
                profile: None,
                portable: false,
                portable_marker: None,
            },
        )
    }

    pub fn new(ctx: &Context, launch: crate::launch::Launch) -> Self {
        use crate::settings::{StartupFolder, StartupViewer};
        let crate::launch::Launch {
            target,
            state,
            profile,
            portable,
            portable_marker,
        } = launch;
        let settings = Settings::load(state.as_deref());
        let appearance = settings
            .enabled(Feature::AppearanceOptions)
            .then_some(settings.appearance)
            .unwrap_or_default();
        appearance::apply(ctx, appearance);
        #[cfg(windows)]
        load_fonts(ctx);
        let catalog_state =
            crate::launch::resolve_location(settings.catalog_location.as_deref(), state.as_deref());
        let open_catalog = || {
            if settings.catalog_location.is_some() {
                let folder = catalog_state
                    .as_deref()
                    .ok_or_else(|| std::io::Error::other("保存先を取得できません"))?;
                if !std::fs::metadata(folder)?.is_dir() {
                    return Err(std::io::Error::other(
                        "カタログの保存先はフォルダを指定してください",
                    ));
                }
            }
            Library::load_checked(catalog_state.as_deref())
        };
        let (library, catalog_error) = match open_catalog() {
            Ok(library) => (library, None),
            Err(error) => (
                Library::default(),
                Some(format!("カタログを開けませんでした ({error})")),
            ),
        };
        let customize_start = settings.enabled(Feature::StartupOptions);
        let explicit_target = target.is_some();
        let start_folder = target.or_else(|| {
            match if customize_start {
                settings.startup_location
            } else {
                StartupFolder::Recent
            } {
                StartupFolder::Fixed => settings
                    .startup_folder
                    .as_deref()
                    .and_then(|path| crate::launch::resolve_location(Some(path), state.as_deref())),
                StartupFolder::Empty => None,
                StartupFolder::Recent | StartupFolder::Session => settings
                    .enabled(Feature::Recent)
                    .then(|| settings.recent.first().cloned())
                    .flatten(),
            }
        });
        let minimal_start = !customize_start || settings.startup_viewer == StartupViewer::Minimal;
        let workers = std::thread::available_parallelism().map_or(2, |cpus| cpus.get().clamp(2, 6));
        let thumbnail_cache = Arc::new(crate::thumbnail_cache::Cache::new(
            crate::thumbnail_cache::Options::from_settings(&settings, state.as_deref()),
            ctx,
        ));
        let grid_decode = Pool::new(
            workers,
            PoolKind::Photos,
            Some(Arc::clone(&thumbnail_cache)),
            ctx,
        );
        let video_thumbs = Pool::new(
            1,
            PoolKind::VideoThumbnails,
            Some(Arc::clone(&thumbnail_cache)),
            ctx,
        );
        let raw_thumbs = Pool::new(
            1,
            PoolKind::RawThumbnails,
            Some(Arc::clone(&thumbnail_cache)),
            ctx,
        );
        let mut app = Self {
            #[cfg(windows)]
            stream_deck: stream_deck::Bridge::default(),
            #[cfg(windows)]
            gallery_drop_area: None,
            dock_layout: None,
            dock_visible: VisiblePanes::default(),
            dock_focus: None,
            dock_save_at: None,
            brand_icon: {
                let icon = crate::app_icon();
                ctx.load_texture(
                    "XYView icon",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [icon.width as usize, icon.height as usize],
                        &icon.rgba,
                    ),
                    egui::TextureOptions::LINEAR,
                )
            },
            scanner: Scanner::new(),
            changes: None,
            folder: None,
            list_path: None,
            #[cfg(windows)]
            archive_view: None,
            #[cfg(windows)]
            archive_panel: archive_browser::Panel::default(),
            active_album: None,
            album_editor: albums::Editor::default(),
            smart_album: None,
            smart_editor: smart_albums::Editor::default(),
            catalog_scope: None,
            catalog_ui: catalog_view::Panel::default(),
            list_sort: SortBy::Discovery,
            list_sort_descending: false,
            sorting: sorting::Sorting::default(),
            list_skipped: 0,
            file_lists: lists::FileLists::default(),
            problem: None,
            folder_ticket: 0,
            photos: Vec::new(),
            subfolders: Vec::new(),
            folder_covers: folder_covers::Covers::default(),
            order: Vec::new(),
            grouping: Default::default(),
            orders: None,
            selected: BTreeSet::new(),
            grid_selection: grid_selection::Selection::default(),
            scroll_anchor: scroll_anchor::ViewportAnchor::default(),
            #[cfg(windows)]
            removed_from_view: BTreeSet::new(),
            anchor: None,
            preview: None,
            thumbs: HashMap::new(),
            thumbnail_refresh: Default::default(),
            large_thumbs: HashMap::new(),
            large_thumb_decode: None,
            photo_rows: natural_grid::Rows::default(),
            full: HashMap::new(),
            original_pixels: HashMap::new(),
            originals_decode: None,
            checkerboard: None,
            file_info: HashMap::new(),
            detail_info: HashMap::new(),
            detail_decode: None,
            detail_columns: detail_columns::Panel::default(),
            metadata_panel: info::Panel::default(),
            tag_editor: metadata_editor::Panel::default(),
            xmp_sync: Default::default(),
            generation_groups: generation_groups::Panel::default(),
            #[cfg(windows)]
            contact_sheet: contact_sheet::Panel::default(),
            #[cfg(windows)]
            document_creator: document_creator::Panel::default(),
            #[cfg(windows)]
            video_frames: video_frame_dialog::Panel::default(),
            #[cfg(windows)]
            printing: printing::Panel::default(),
            #[cfg(windows)]
            batch_rename: batch_renamer::Panel::default(),
            #[cfg(windows)]
            media_import: media_importer::Panel::default(),
            #[cfg(windows)]
            intake_check: Default::default(),
            #[cfg(windows)]
            sorting_rules: Default::default(),
            #[cfg(windows)]
            timestamp_editor: timestamp_editor::Panel::default(),
            #[cfg(windows)]
            batch_convert: batch_converter::Panel::default(),
            inspection: inspection::Inspection::default(),
            keymap: keymap::Panel::default(),
            editor: editor::Panel::default(),
            #[cfg(windows)]
            embedded_preview: embedded_preview::Panel::default(),
            #[cfg(windows)]
            jpeg_transform: jpeg_transform::Panel::default(),
            grid_decode,
            hdr_thumbs: None,
            thumbnail_cache,
            raw_thumbs,
            raw_view: Pool::new(1, PoolKind::RawViewer, None, ctx),
            video_thumbs,
            view_decode: Pool::new(2, PoolKind::Viewer, None, ctx),
            viewer: None,
            minimal_viewer: false,
            starting_viewer: None,
            session_view: None,
            slideshow_window: slides::SlideshowWindow::default(),
            video_player: None,
            animation_worker: None,
            animation_player: None,
            #[cfg(windows)]
            document_viewer: document_viewer::Panel::default(),
            soundtrack: None,
            #[cfg(windows)]
            live_slides: None,
            #[cfg(windows)]
            live_dirty: None,
            #[cfg(windows)]
            live_error: None,
            comparison: None,
            export_dialog: false,
            export_recipe: export::Recipe::default(),
            export_preview: export_preview::Panel::default(),
            export_job: None,
            export_progress: None,
            duplicate_dialog: false,
            duplicate_details: duplicate_details::Panel::default(),
            duplicate_job: None,
            duplicate_report: None,
            similar: similar::SimilarSearch::default(),
            advanced: advanced::Panel::default(),
            #[cfg(windows)]
            file_actions: organize::FileActions::default(),
            #[cfg(windows)]
            review: review::Review::default(),
            #[cfg(windows)]
            review_projects: review_projects::ReviewProjects::default(),
            #[cfg(windows)]
            reserved_moves: reserved_moves::ReservedMoves::default(),
            #[cfg(windows)]
            photo_sets: photo_sets::PhotoSets::default(),
            #[cfg(windows)]
            ocr: text_search::TextSearch::default(),
            waiting_slideshow: None,
            slideshow_no_items: false,
            tree: FolderTree::new(ctx),
            navigation_page: NavigationPage::Folders,
            history: Vec::new(),
            history_index: 0,
            address: String::new(),
            filter: String::new(),
            filter_key: String::new(),
            format_extensions: custom_controls::active_extensions(&settings),
            media_filter: MediaFilter::All,
            minimum_stars: 0,
            checked_only: false,
            color_filter: None,
            category_filter: None,
            batch_marks: false,
            category_input: String::new(),
            category_manager: categories::Manager::default(),
            empty_categories_only: false,
            settings_open: false,
            settings_category: GROUPS[0].0,
            settings_query: String::new(),
            custom_controls: Default::default(),
            help_open: false,
            help_query: String::new(),
            help_group: None,
            help_scroll_reset: false,
            keyboard_editing: false,
            settings,
            library,
            write_marks_at: None,
            save_video_volume_at: None,
            save_error: None,
            state,
            catalog_state,
            catalog_error,
            profile,
            portable,
            portable_marker,
            #[cfg(windows)]
            explorer_menu: explorer_preferences::Panel::default(),
            #[cfg(feature = "qa")]
            probe: crate::qa::Probe::new(),
        };
        #[cfg(windows)]
        app.tree.restore_network(
            app.enabled(Feature::NetworkTree),
            app.settings.network_places.clone(),
        );
        #[cfg(feature = "qa")]
        if let Some(query) = crate::qa::help_query() {
            app.open_help_topic(&query);
        }
        #[cfg(feature = "qa")]
        if crate::qa::keymap() {
            app.open_keymap();
        }
        #[cfg(feature = "qa")]
        if crate::qa::histogram() || crate::qa::basic_properties().is_some() {
            app.settings.histogram_visible = true;
            app.settings.clip_visible = true;
        }
        #[cfg(feature = "qa")]
        if let Some(mode) = crate::qa::settings_page() {
            app.settings_open = true;
            app.settings_category = match mode.as_str() {
                "storage" => crate::settings::STORAGE_SETTINGS,
                "controls" => crate::settings::CONTROL_SETTINGS,
                "viewer" => crate::settings::VIEWER_SETTINGS,
                "appearance" => crate::settings::APPEARANCE_SETTINGS,
                _ => crate::settings::QUARANTINE_SETTINGS,
            };
            if mode == "search" {
                app.settings_query = "音量".to_owned();
            }
        }
        let restore = if explicit_target {
            Ok(false)
        } else {
            app.restore_startup_session(ctx)
        };
        if !matches!(restore, Ok(true)) {
            if let Some(path) = start_folder {
                app.open_requested_path(path, minimal_start, ctx);
            }
            if let Err(error) = restore {
                app.problem = Some(format!("前回の閲覧セッションを開けませんでした ({error})"));
            }
        }
        app
    }

    fn open_requested_path(&mut self, path: PathBuf, minimal: bool, ctx: &Context) {
        if self.enabled(Feature::FileViewer)
            && crate::catalog::supported(&path)
            && (!crate::catalog::is_pdf(&path) || self.enabled(Feature::PdfFiles))
            && path.is_file()
        {
            let file = std::path::absolute(&path).unwrap_or(path);
            if let Some(parent) = file.parent().map(Path::to_owned) {
                self.open_location(
                    parent,
                    Some(FileLaunch {
                        path: file,
                        minimal,
                    }),
                    ctx,
                );
            }
        } else {
            self.open(path, ctx);
        }
    }

    fn open(&mut self, path: PathBuf, ctx: &Context) {
        #[cfg(windows)]
        if self.enabled(Feature::ArchiveBrowse)
            && crate::archives::recognized(&path)
            && path.is_file()
        {
            self.open_archive(path, ctx);
            return;
        }
        #[cfg(windows)]
        if self.enabled(Feature::NetworkTree)
            && self.enabled(Feature::FolderTree)
            && crate::network::is_server(&path)
        {
            self.navigation_page = NavigationPage::Folders;
            self.tree.reveal_server(path);
            return;
        }
        let folder = if crate::catalog::supported(&path) && path.is_file() {
            path.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
                .to_owned()
        } else {
            path
        };
        let folder = std::path::absolute(&folder).unwrap_or(folder);
        self.open_location(folder, None, ctx);
    }

    fn open_location(&mut self, folder: PathBuf, preferred: Option<FileLaunch>, ctx: &Context) {
        self.remember_target(BrowseTarget::Path(folder.clone()));
        self.load_folder(folder, preferred, ctx);
    }

    fn remember_target(&mut self, target: BrowseTarget) {
        if self.enabled(Feature::Navigation)
            && self.history.get(self.history_index) != Some(&target)
        {
            self.history.truncate(self.history_index + 1);
            self.history.push(target);
            self.history_index = self.history.len() - 1;
        }
    }

    fn load_folder(&mut self, folder: PathBuf, preferred: Option<FileLaunch>, ctx: &Context) {
        self.load_folder_with_rule(folder, preferred, None, true, ctx);
    }

    fn load_folder_with_rule(
        &mut self,
        folder: PathBuf,
        preferred: Option<FileLaunch>,
        smart: Option<(String, SmartRule)>,
        scroll_tree: bool,
        ctx: &Context,
    ) {
        let playlist = smart.is_none()
            && preferred.is_none()
            && self.enabled(Feature::OpenFileList)
            && crate::file_list::recognized(&folder)
            && folder.is_file();
        if self.catalog_scope.is_some() && self.navigation_page == NavigationPage::Catalog {
            self.navigation_page = NavigationPage::Folders;
        }
        self.reset_location(ctx);
        self.smart_album = smart;
        self.list_path = playlist.then(|| folder.clone());
        let folder = self
            .list_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .unwrap_or(folder);
        if self.smart_album.is_none() && !playlist {
            self.catalog_ui.last_folder = Some(folder.clone());
        }
        self.folder = Some(folder.clone());
        self.address = self
            .list_path
            .as_deref()
            .unwrap_or(&folder)
            .display()
            .to_string();
        if let Some((name, _)) = &self.smart_album {
            self.address = format!("スマートアルバム / {name}");
        }
        let hidden = self.enabled(Feature::HiddenEntries);
        self.tree.set_hidden(hidden);
        if self.enabled(Feature::FolderTree) {
            if scroll_tree {
                self.tree.reveal(&folder);
            } else {
                self.tree.select_in_place(&folder);
            }
        }
        let preferred_path = preferred.as_ref().map(|launch| launch.path.clone());
        if preferred.is_some() {
            self.custom_controls.format_suspended = true;
            self.format_extensions.clear();
        }
        self.starting_viewer = preferred;
        let recursive = self.smart_album.as_ref().map_or_else(
            || {
                self.starting_viewer.is_none()
                    && self.enabled(Feature::Recursive)
                    && self.settings.recursive
            },
            |(_, rule)| rule.recursive,
        );
        self.changes = Some(if let Some(path) = self.list_path.clone() {
            self.scanner
                .open_list(path, hidden, self.browser_extra_files(), ctx.clone())
        } else {
            self.scanner.open(
                folder,
                recursive,
                hidden,
                preferred_path,
                self.browser_extra_files(),
                ctx.clone(),
            )
        });
    }

    fn browser_extra_files(&self) -> crate::catalog::ExtraFiles {
        crate::catalog::ExtraFiles::new(
            self.enabled(Feature::SidecarEntries)
                .then_some(self.settings.related_extensions.as_str()),
            self.enabled(Feature::AudioEntries),
        )
    }

    fn reset_location(&mut self, ctx: &Context) {
        if std::mem::take(&mut self.custom_controls.format_suspended) {
            self.format_extensions = custom_controls::active_extensions(&self.settings);
        }
        self.close_viewer(ctx);
        #[cfg(windows)]
        {
            self.review_projects.leave_location();
            self.photo_sets = photo_sets::PhotoSets::default();
            self.live_dirty = None;
        }
        #[cfg(windows)]
        self.text_search_reset();
        self.duplicate_dialog = false;
        self.duplicate_details = duplicate_details::Panel::default();
        self.duplicate_job = None;
        self.duplicate_report = None;
        self.similar_reset();
        self.advanced.filter = None;
        self.generation_groups_reset();
        self.folder_ticket += 1;
        self.folder = None;
        self.active_album = None;
        self.smart_album = None;
        self.catalog_scope = None;
        self.list_path = None;
        #[cfg(windows)]
        {
            self.archive_view = None;
        }
        self.list_sort = SortBy::Discovery;
        self.list_sort_descending = false;
        self.sorting.clear();
        self.list_skipped = 0;
        self.address.clear();
        self.changes = None;
        self.problem = None;
        self.photos.clear();
        self.subfolders.clear();
        self.folder_covers.clear();
        self.order.clear();
        self.grouping.clear();
        self.orders = None;
        self.selected.clear();
        self.grid_selection = grid_selection::Selection::default();
        self.scroll_anchor = scroll_anchor::ViewportAnchor::default();
        #[cfg(windows)]
        self.removed_from_view.clear();
        self.anchor = None;
        self.preview = None;
        self.category_input.clear();
        self.thumbs.clear();
        self.thumbnail_refresh.scanning_from = None;
        self.large_thumbs.clear();
        self.photo_rows.clear();
        if let Some(pool) = &self.large_thumb_decode {
            pool.prioritize([]);
        }
        self.detail_info.clear();
        self.detail_columns.reset_values();
        if let Some(pool) = &self.detail_decode {
            pool.prioritize([]);
        }
        self.waiting_slideshow = None;
        self.slideshow_no_items = false;
        self.pause_photo_thumbnails();
        self.raw_thumbs.prioritize([]);
        self.video_thumbs.prioritize([]);
    }

    fn collection_open(&self) -> bool {
        #[cfg(windows)]
        if self.review_projects.collection {
            return true;
        }
        self.list_path.is_some() || self.active_album.is_some() || self.catalog_scope.is_some()
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.order
            .iter()
            .copied()
            .filter(|index| self.selected.contains(index))
            .map(|index| self.photos[index].path.to_path_buf())
            .collect()
    }

    fn load_album(&mut self, name: String, ctx: &Context) {
        let Some(paths) = self.library.albums().get(&name).cloned() else {
            return;
        };
        self.reset_location(ctx);
        self.address = format!("アルバム / {name}");
        self.active_album = Some(name);
        let hidden = self.enabled(Feature::HiddenEntries);
        self.changes =
            Some(
                self.scanner
                    .open_album(paths, hidden, self.browser_extra_files(), ctx.clone()),
            );
    }

    fn go_history(&mut self, step: isize, ctx: &Context) {
        let mut current = self.history_index;
        loop {
            let Some(index) = current
                .checked_add_signed(step)
                .filter(|index| *index != current)
            else {
                break;
            };
            let Some(target) = self.history.get(index).cloned() else {
                break;
            };
            current = index;
            match target {
                BrowseTarget::Path(path) => self.load_folder(path, None, ctx),
                #[cfg(windows)]
                BrowseTarget::Archive(gallery) if self.enabled(Feature::ArchiveBrowse) => {
                    self.load_archive_gallery(gallery, ctx)
                }
                #[cfg(windows)]
                BrowseTarget::Archive(_) => continue,
                BrowseTarget::Album(name)
                    if self.enabled(Feature::Albums)
                        && self.library.albums().contains_key(&name) =>
                {
                    self.load_album(name, ctx)
                }
                BrowseTarget::Album(_) => continue,
                BrowseTarget::SmartAlbum(name)
                    if self.enabled(Feature::SmartAlbums)
                        && self.library.smart_albums().contains_key(&name) =>
                {
                    self.load_smart_album(&name, ctx)
                }
                BrowseTarget::SmartAlbum(_) => continue,
                BrowseTarget::Catalog(scope) if self.enabled(Feature::CatalogFolders) => {
                    if self.navigation_page == NavigationPage::Folders {
                        self.navigation_page = NavigationPage::Catalog;
                    }
                    self.load_catalog(scope, ctx);
                }
                BrowseTarget::Catalog(_) => continue,
            }
            self.history_index = index;
            break;
        }
    }

    fn refresh(&mut self, ctx: &Context) {
        #[cfg(windows)]
        if let Some(gallery) = self.archive_view.clone() {
            if self.enabled(Feature::ArchiveBrowse) {
                self.load_archive_gallery(gallery, ctx);
            } else {
                self.reset_location(ctx);
            }
            return;
        }
        if let Some(scope) = self.catalog_scope.clone() {
            if self.enabled(Feature::CatalogFolders) {
                self.load_catalog(scope, ctx);
            } else if !self.return_to_folder(ctx) {
                self.reset_location(ctx);
            }
            return;
        }
        if let Some((name, rule)) = self.smart_album.clone() {
            if self.enabled(Feature::SmartAlbums) && self.library.smart_albums().contains_key(&name)
            {
                self.load_smart_album(&name, ctx);
            } else {
                self.load_folder(rule.folder, None, ctx);
            }
            return;
        }
        if let Some(album) = self.active_album.clone() {
            if self.enabled(Feature::Albums) && self.library.albums().contains_key(&album) {
                self.load_album(album, ctx);
            } else {
                let last = self
                    .history
                    .iter()
                    .take(self.history_index)
                    .enumerate()
                    .rev()
                    .find_map(|(index, target)| match target {
                        BrowseTarget::Path(path) => Some((index, path.clone())),
                        #[cfg(windows)]
                        BrowseTarget::Archive(_) => None,
                        BrowseTarget::Album(_)
                        | BrowseTarget::SmartAlbum(_)
                        | BrowseTarget::Catalog(_) => None,
                    });
                if let Some((index, path)) = last {
                    self.history_index = index;
                    self.load_folder(path, None, ctx);
                } else {
                    self.reset_location(ctx);
                }
            }
            return;
        }
        if let Some(folder) = self.folder.clone() {
            if self.enabled(Feature::FolderTree) {
                self.tree.refresh(&folder);
            }
            let target = self
                .list_path
                .clone()
                .filter(|_| self.enabled(Feature::OpenFileList))
                .unwrap_or(folder);
            self.load_folder(target, None, ctx);
        }
    }

    fn enabled(&self, feature: Feature) -> bool {
        self.settings.enabled(feature)
    }

    fn persist(&mut self) {
        self.dock_save_at = None;
        self.save_error = self
            .settings
            .save(self.state.as_deref())
            .err()
            .map(|error| error.to_string());
    }

    fn save_library(&self) -> std::io::Result<()> {
        if let Some(error) = &self.catalog_error {
            return Err(std::io::Error::other(error.clone()));
        }
        self.library.save(self.catalog_state.as_deref())
    }

    fn choose_folder(&mut self, ctx: &Context) {
        let mut picker = rfd::FileDialog::new().set_title("写真のフォルダを開く");
        if let Some(folder) = &self.folder {
            picker = picker.set_directory(folder);
        }
        if let Some(folder) = picker.pick_folder() {
            self.open(folder, ctx);
        }
    }

    fn open_recent_file(&mut self, path: PathBuf, ctx: &Context) {
        if let Some(position) = self
            .order
            .iter()
            .position(|&index| self.photos[index].path.as_ref() == path)
        {
            self.open_photo(position);
            return;
        }
        if !crate::catalog::supported(&path) || !path.is_file() {
            self.problem = Some(format!(
                "最近開いたファイルにアクセスできません ({})",
                path.display()
            ));
            return;
        }
        if let Some(parent) = path.parent().map(Path::to_owned) {
            self.open_location(
                parent,
                Some(FileLaunch {
                    path,
                    minimal: false,
                }),
                ctx,
            );
        }
    }

    fn remember_open_location(&mut self) {
        if self.smart_album.is_some() || self.active_album.is_some() || self.catalog_scope.is_some()
        {
            return;
        }
        let mut changed = false;
        if self.enabled(Feature::Recent)
            && self.list_path.is_none()
            && let Some(folder) = &self.folder
        {
            changed = self.settings.remember(folder);
        }
        if self.enabled(Feature::AddressHistory) {
            #[cfg(windows)]
            let archive = self.archive_view.as_ref().map(|gallery| &gallery.source);
            #[cfg(not(windows))]
            let archive: Option<&PathBuf> = None;
            if let Some(address) = archive.or(self.list_path.as_ref()).or(self.folder.as_ref()) {
                changed |= self.settings.remember_address(address);
            }
        }
        if changed {
            self.persist();
        }
    }

    fn scan_updates(&mut self, ctx: &Context) {
        for _ in 0..5 {
            let Some(changes) = &self.changes else { break };
            match changes.try_recv() {
                Ok(Change::Batch(batch)) => {
                    let indices = self.photos.len()..self.photos.len() + batch.len();
                    self.photos.extend(batch);
                    let matched: Vec<_> = indices
                        .clone()
                        .filter(|&index| self.matches(index))
                        .collect();
                    #[cfg(windows)]
                    let matched = {
                        let mut matched = matched;
                        self.fold_photo_sets(&mut matched, false);
                        matched
                    };
                    self.order.extend(matched.iter().copied());
                    if let Some(launch) = self.starting_viewer.take() {
                        // The scanner delivers the requested file before the rest of the folder.
                        if self
                            .photos
                            .first()
                            .is_some_and(|photo| photo.path.as_ref() == launch.path)
                        {
                            let sequence = std::iter::once(0)
                                .chain(self.order.iter().copied().filter(|&index| index != 0))
                                .collect();
                            self.open_viewer(0, sequence);
                            self.minimal_viewer = launch.minimal && self.viewer.is_some();
                        }
                        if self.viewer.is_none() {
                            self.restore_format_after_file_launch();
                        }
                    } else if !self.restore_session_view_in(indices) {
                        self.append_to_viewer(matched, false);
                    }
                    if let Some(request) = self.waiting_slideshow.take() {
                        self.start_slideshow_with(ctx, request);
                    }
                }
                Ok(Change::Sorted(orders)) => {
                    if self.session_view.take().is_some() {
                        self.problem =
                            Some("セッションで表示していたファイルが見つかりません".into());
                    }
                    #[cfg(feature = "qa")]
                    let order_time = orders.elapsed;
                    self.orders = Some(orders);
                    self.changes = None;
                    let restore_format = self.starting_viewer.take().is_some();
                    if restore_format {
                        self.custom_controls.format_suspended = false;
                        self.format_extensions = custom_controls::active_extensions(&self.settings);
                    }
                    if restore_format || !self.extension_order_pending() {
                        self.sort_and_filter();
                        self.sort_open_viewer();
                    }
                    #[cfg(feature = "qa")]
                    if let Some(probe) = &mut self.probe {
                        probe.scan_finished(order_time, self.photos.len());
                    }
                    if let Some(start) = self.thumbnail_refresh.scanning_from.take() {
                        self.rebuild_thumbnail_tail(start, ctx);
                    }
                    if let Some(request) = self.waiting_slideshow.take() {
                        self.start_slideshow_with(ctx, request);
                    }
                    self.remember_open_location();
                }
                Ok(Change::Subfolders(folders)) => self.subfolders = folders,
                Ok(Change::Skipped(count)) => self.list_skipped = count,
                Ok(Change::Failed(error)) => {
                    self.starting_viewer = None;
                    self.session_view = None;
                    self.restore_format_after_file_launch();
                    let source = if self.active_album.is_some() {
                        "アルバム"
                    } else if self.catalog_scope.is_some() {
                        "カタログ"
                    } else if self.list_path.is_some() {
                        "ファイル一覧"
                    } else {
                        "フォルダ"
                    };
                    self.problem = Some(format!("{source}を読み込めませんでした ({error})"));
                    self.changes = None;
                    if let Some(start) = self.thumbnail_refresh.scanning_from.take() {
                        self.rebuild_thumbnail_tail(start, ctx);
                    }
                    self.waiting_slideshow = None;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.session_view = None;
                    self.changes = None;
                    if let Some(start) = self.thumbnail_refresh.scanning_from.take() {
                        self.rebuild_thumbnail_tail(start, ctx);
                    }
                    self.waiting_slideshow = None;
                }
            }
            ctx.request_repaint();
        }
    }

    fn append_to_viewer(&mut self, matched: Vec<usize>, live: bool) {
        let Some(viewer) = self
            .viewer
            .as_mut()
            .filter(|viewer| viewer.follows_scan || live)
        else {
            return;
        };
        let include_video = self.settings.enabled(Feature::VideoPlayback)
            && (!viewer.slideshow_mode || self.settings.enabled(Feature::VideoSlides));
        let include_raw = self.settings.enabled(Feature::RawDisplay);
        let additions = matched.into_iter().filter(|&index| {
            let photo = &self.photos[index];
            photo.is_visual() && (include_video || !photo.video) && (include_raw || !photo.raw)
        });
        if viewer.slideshow_order == SlideshowOrder::Random {
            let start = viewer.position + 1;
            for index in additions {
                viewer.sequence.push(index);
                let end = viewer.sequence.len() - 1;
                let position = fastrand::usize(start..=end);
                viewer.sequence.swap(position, end);
            }
        } else {
            let previous_len = viewer.sequence.len();
            viewer.sequence.extend(additions);
            let start = viewer.position + 1;
            match viewer.slideshow_order {
                SlideshowOrder::Listed | SlideshowOrder::Random => {}
                SlideshowOrder::Reverse => {
                    viewer.sequence[previous_len..].reverse();
                    let added = viewer.sequence.len() - previous_len;
                    viewer.sequence[start..].rotate_right(added);
                }
                order => slides::sort_by_name(&self.photos, &mut viewer.sequence[start..], order),
            }
        }
    }

    fn matches(&self, index: usize) -> bool {
        #[cfg(windows)]
        if self.removed_from_view.contains(&index) {
            return false;
        }
        #[cfg(windows)]
        if self
            .ocr
            .filter
            .as_ref()
            .is_some_and(|filter| !filter.contains(&index))
        {
            return false;
        }
        let photo = &self.photos[index];
        if !self.format_extensions.is_empty()
            && !photo.path.extension().is_some_and(|extension| {
                self.format_extensions
                    .iter()
                    .any(|allowed| extension.eq_ignore_ascii_case(allowed))
            })
        {
            return false;
        }
        if self
            .advanced
            .filter
            .as_ref()
            .is_some_and(|filter| !filter.contains(photo.path.as_ref()))
        {
            return false;
        }
        if photo.video && !self.enabled(Feature::VideoFiles) {
            return false;
        }
        if photo.raw && !self.enabled(Feature::RawFiles) {
            return false;
        }
        if photo.pdf && !self.enabled(Feature::PdfFiles) {
            return false;
        }
        if photo
            .hdr
            .is_some_and(|format| !self.settings.hdr_enabled(format))
        {
            return false;
        }
        if let Some(extra) = photo.extra {
            let enabled = match extra {
                crate::catalog::ExtraFile::Sidecar => self.settings.show_sidecars,
                crate::catalog::ExtraFile::Audio => self.settings.show_audio,
            };
            if !enabled || self.media_filter != MediaFilter::All {
                return false;
            }
        } else if (!photo.video && !photo.raw && !photo.pdf && !self.settings.show_images)
            || !self.media_filter.accepts(photo.video)
        {
            return false;
        }
        if !self.filter_key.is_empty() && !photo.search_name.contains(&self.filter_key) {
            let label_matches = self.enabled(Feature::LabelQuickSearch)
                && self
                    .settings
                    .label_contains(self.library.marks(&photo.path), &self.filter_key);
            if !label_matches {
                return false;
            }
        }
        if self.category_filter.is_none()
            && self.minimum_stars == 0
            && !self.checked_only
            && self.color_filter.is_none()
            && self.smart_album.is_none()
        {
            return true;
        }
        let marks = self.library.marks(&photo.path);
        self.category_filter
            .as_ref()
            .is_none_or(|category| category.accepts(marks))
            && accepts_marks(
                marks,
                self.minimum_stars,
                self.checked_only,
                self.color_filter,
            )
            && self.smart_album.as_ref().is_none_or(|(_, rule)| {
                rule.accepts(&photo.search_name, photo.video, marks, &self.settings)
            })
    }

    fn sort_and_filter(&mut self) {
        self.photo_rows.clear_layout();
        let (choice, descending) = self.sort_choice();
        let names = self.orders.as_ref().filter(|_| choice != SortBy::Discovery);
        let filter = |&i: &usize| self.matches(i);
        self.order = if let Some(order) = self.current_background_order(choice, descending) {
            order.iter().copied().filter(filter).collect()
        } else if let Some(orders) = names {
            if descending && !choice.background() {
                orders.names.iter().rev().copied().filter(filter).collect()
            } else {
                orders.names.iter().copied().filter(filter).collect()
            }
        } else if descending && choice == SortBy::Discovery {
            (0..self.photos.len()).rev().filter(filter).collect()
        } else {
            (0..self.photos.len()).filter(filter).collect()
        };
        #[cfg(windows)]
        {
            let mut order = std::mem::take(&mut self.order);
            self.fold_photo_sets(&mut order, true);
            self.order = order;
        }
        self.apply_group_order();
        if self.preview.is_some_and(|id| !self.matches(id)) {
            self.preview = None;
            self.prioritize_view();
        }
    }

    fn job(&self, index: usize) -> Job {
        Job {
            key: photos::Key {
                folder: self.folder_ticket,
                index,
            },
            path: Arc::clone(&self.photos[index].path),
            info_only: false,
            bypass_cache: false,
            use_embedded: self.enabled(Feature::EmbeddedThumbnails),
        }
    }

    fn start_slideshow(&mut self, ctx: &Context) {
        self.start_slideshow_in(ctx, slides::StartMode::Current);
    }

    fn start_slideshow_in(&mut self, ctx: &Context, mode: slides::StartMode) {
        let all = self.selected.is_empty()
            || self.enabled(Feature::SlideshowScope)
                && self.settings.slideshow_scope == SlideshowScope::All;
        self.start_slideshow_with(ctx, slides::StartRequest { mode, all });
    }

    fn start_slideshow_with(&mut self, ctx: &Context, request: slides::StartRequest) {
        if !self.enabled(Feature::Slideshow) || self.comparison.is_some() {
            return;
        }
        #[cfg(windows)]
        {
            if self.review.active {
                return;
            }
            self.review.cancel_preparation();
        }
        let slides::StartRequest { mode, all } = request;
        self.slideshow_no_items = false;
        let include_video = self.slides_include_video();
        let include_raw = self.enabled(Feature::RawDisplay);
        let order = self.configured_slideshow_order();
        if !include_video && self.current_video_index().is_some() {
            self.close_viewer(ctx);
        }
        if let Some(viewer) = &mut self.viewer {
            let entering_slideshow = !viewer.slideshow_mode;
            if !viewer.slideshow_mode && !include_video {
                let current = viewer.sequence[viewer.position];
                viewer.sequence.retain(|&index| !self.photos[index].video);
                viewer.position = viewer
                    .sequence
                    .iter()
                    .position(|&index| index == current)
                    .unwrap_or(0);
            }
            viewer.slideshow_mode = true;
            viewer.playing = !viewer.playing;
            viewer.deadline = None;
            if let Some((_, player)) = &self.video_player {
                player.set_playing(viewer.playing);
            }
            let restart = viewer.finished;
            if restart {
                viewer.finished = false;
                viewer.position = 0;
                viewer.frame_at = None;
            }
            if entering_slideshow {
                viewer.frame_at = None;
            }
            if restart || entering_slideshow {
                viewer.first_raw_grace = false;
                self.prioritize_view();
            }
            if entering_slideshow {
                self.apply_slideshow_order(order);
                self.enter_slideshow(ctx, mode);
            }
            ctx.request_repaint();
            return;
        }
        self.waiting_slideshow = None;
        let eligible = self.order.iter().copied().filter(|&index| {
            let photo = &self.photos[index];
            photo.is_visual() && (include_video || !photo.video) && (include_raw || !photo.raw)
        });
        let mut sequence: Vec<_> = eligible
            .filter(|index| all || self.selected.contains(index))
            .collect();
        if sequence.is_empty() {
            self.waiting_slideshow = (all && self.changes.is_some()).then_some(request);
            self.slideshow_no_items = self.waiting_slideshow.is_none();
            return;
        }
        match order {
            SlideshowOrder::Listed => {}
            SlideshowOrder::Reverse => sequence.reverse(),
            SlideshowOrder::NameAscending | SlideshowOrder::NameDescending => {
                slides::sort_by_name(&self.photos, &mut sequence, order);
            }
            SlideshowOrder::Random => fastrand::shuffle(&mut sequence),
        }
        let follows_scan = all
            && (self.changes.is_some()
                || matches!(order, SlideshowOrder::Listed | SlideshowOrder::Reverse)
                    && self.background_order_pending());
        self.stop_basic_properties();
        self.viewer = Some(Viewer {
            sequence,
            position: 0,
            follows_scan,
            playing: true,
            slideshow_mode: true,
            deadline: None,
            finished: false,
            zoom: 1.0,
            pan: Vec2::ZERO,
            wheel_remainder: 0.0,
            quarter_turns: 0,
            fit: FitMode::Window,
            slideshow_order: order,
            frame_at: None,
            delete_frame: None,
            first_raw_grace: false,
            whole_folder: all,
        });
        self.pause_photo_thumbnails();
        self.raw_thumbs.prioritize([]);
        self.video_thumbs.prioritize([]);
        self.prioritize_view();
        self.enter_slideshow(ctx, mode);
        ctx.request_repaint();
    }

    fn open_photo(&mut self, position: usize) {
        let index = self.order[position];
        if !self.photos[index].is_visual() {
            self.pick(position, egui::Modifiers::NONE);
            return;
        }
        self.open_viewer(index, self.order.clone());
    }

    fn open_viewer(&mut self, index: usize, mut sequence: Vec<usize>) {
        self.session_view = None;
        let feature = if self.photos[index].video {
            Feature::VideoPlayback
        } else {
            Feature::Viewer
        };
        if !self.photos[index].is_visual()
            || !self.enabled(feature)
            || self.photos[index].raw
                && (!self.enabled(Feature::RawDisplay) || !self.enabled(Feature::RawFiles))
            || self.photos[index].video && !self.enabled(Feature::VideoFiles)
            || self.photos[index].pdf && !self.enabled(Feature::PdfFiles)
            || self.photos[index]
                .hdr
                .is_some_and(|format| !self.settings.hdr_enabled(format))
        {
            self.problem = Some("ファイルの表示に必要な機能がオフです".to_owned());
            return;
        }
        #[cfg(windows)]
        {
            self.review = review::Review::default();
        }
        let raw = self.enabled(Feature::RawDisplay);
        let videos = self.enabled(Feature::VideoPlayback);
        sequence.retain(|&index| {
            let photo = &self.photos[index];
            photo.is_visual() && (raw || !photo.raw) && (videos || !photo.video)
        });
        let position = sequence
            .iter()
            .position(|&item| item == index)
            .expect("selected item can be opened");
        self.stop_basic_properties();
        self.problem = None;
        self.viewer = Some(Viewer {
            sequence,
            position,
            follows_scan: self.changes.is_some() || self.extension_order_pending(),
            playing: false,
            slideshow_mode: false,
            deadline: None,
            finished: false,
            zoom: 1.0,
            pan: Vec2::ZERO,
            wheel_remainder: 0.0,
            quarter_turns: 0,
            fit: FitMode::Window,
            slideshow_order: SlideshowOrder::Listed,
            frame_at: None,
            delete_frame: None,
            first_raw_grace: false,
            whole_folder: true,
        });
        self.pause_photo_thumbnails();
        self.raw_thumbs.prioritize([]);
        self.video_thumbs.prioritize([]);
        self.prioritize_view();
        #[cfg(windows)]
        let persistent_file = self.archive_view.is_none();
        #[cfg(not(windows))]
        let persistent_file = true;
        if persistent_file
            && self.enabled(Feature::RecentFiles)
            && self.settings.remember_file(&self.photos[index].path)
        {
            self.persist();
        }
    }

    fn close_viewer(&mut self, ctx: &Context) {
        #[cfg(windows)]
        self.review_projects.finish(
            self.viewer
                .as_ref()
                .and_then(|viewer| viewer.sequence.get(viewer.position).copied()),
        );
        self.comparison = None;
        self.video_player = None;
        self.animation_player = None;
        self.soundtrack = None;
        #[cfg(windows)]
        {
            self.live_slides = None;
            self.live_error = None;
            self.document_viewer.clear();
            self.review = review::Review::default();
        }
        self.viewer = None;
        self.minimal_viewer = false;
        self.starting_viewer = None;
        self.session_view = None;
        self.slideshow_window.leave(ctx);
        self.full.clear();
        self.original_pixels.clear();
        if let Some(pool) = &self.originals_decode {
            pool.prioritize([]);
        }
        self.file_info.clear();
        self.view_decode.prioritize([]);
        self.raw_view.prioritize([]);
        self.restore_format_after_file_launch();
    }

    fn restore_format_after_file_launch(&mut self) {
        if std::mem::take(&mut self.custom_controls.format_suspended) {
            self.apply_format_preset();
        }
    }

    fn step(&mut self, direction: isize, wrap: bool) {
        #[cfg(windows)]
        if self.review.waiting_after_removal && direction != 0 {
            self.review.waiting_after_removal = false;
            if let Some(viewer) = &mut self.viewer {
                viewer.delete_frame = None;
            }
            if direction > 0 {
                return;
            }
        }
        let carry = if self.enabled(Feature::ZoomCarry) {
            self.settings.zoom_carry
        } else {
            ZoomCarry::Fit
        };
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let count = viewer.sequence.len() as isize;
        let position = viewer.position as isize + direction;
        if wrap || (0..count).contains(&position) {
            viewer.position = position.rem_euclid(count) as usize;
            viewer.frame_at = None;
            viewer.delete_frame = None;
            viewer.quarter_turns = 0;
            viewer.deadline = None;
            viewer.finished = false;
            if carry == ZoomCarry::Fit {
                viewer.zoom = 1.0;
                viewer.fit = FitMode::Window;
            }
            if carry != ZoomCarry::ScaleAndPosition {
                viewer.pan = Vec2::ZERO;
            }
            self.prioritize_view();
        }
    }

    fn prioritize_view(&mut self) {
        let preview = self.preview_visible();
        let preview_or_info = preview || self.enabled(Feature::Info) && self.inspector_visible();
        let in_browser = self.viewer.is_none() && self.comparison.is_none();
        if !in_browser {
            self.folder_covers.pause();
            self.pause_large_thumbnails();
        }
        let target = if let Some(comparison) = &self.comparison {
            [Some(comparison.ids[0]), Some(comparison.ids[1]), None]
        } else if let Some(viewer) = &self.viewer {
            let at = viewer.position;
            let prefetch = self.enabled(Feature::Prefetch);
            let repeat = self.settings.repeat && self.enabled(Feature::Repeat);
            [
                Some(viewer.sequence[at]),
                prefetch
                    .then(|| {
                        viewer
                            .sequence
                            .get(at + 1)
                            .copied()
                            .or_else(|| repeat.then_some(viewer.sequence[0]))
                    })
                    .flatten(),
                at.checked_sub(1)
                    .filter(|_| prefetch)
                    .map(|index| viewer.sequence[index]),
            ]
        } else {
            [self.preview.filter(|_| preview_or_info), None, None]
        };
        self.full.retain(|index, _| target.contains(&Some(*index)));
        self.file_info
            .retain(|index, _| target.contains(&Some(*index)));
        let jobs = target.into_iter().flatten().filter_map(|index| {
            if !in_browser && self.photos[index].video {
                return None;
            }
            let raw = self.photos[index].raw;
            let display_raw = !raw || self.enabled(Feature::RawDisplay);
            let metadata_only = in_browser
                && (!preview
                    || self.photos[index].video
                    || !display_raw
                    || !self.photos[index].is_visual());
            let already_loaded = if metadata_only {
                self.file_info.contains_key(&index)
            } else {
                self.full.contains_key(&index)
            };
            (!already_loaded).then(|| Job {
                info_only: metadata_only,
                ..self.job(index)
            })
        });
        self.view_decode.prioritize(
            jobs.clone()
                .filter(|job| job.info_only || !self.photos[job.key.index].raw),
        );
        self.raw_view
            .prioritize(jobs.filter(|job| !job.info_only && self.photos[job.key.index].raw));
        if !in_browser && self.enabled(Feature::RawThumbnails) {
            let current = target[0].filter(|&index| {
                self.photos[index].raw
                    && !self.thumbs.contains_key(&index)
                    && !self.full.contains_key(&index)
            });
            self.raw_thumbs
                .prioritize(current.map(|index| self.thumbnail_job(index)));
        }
    }

    fn preview_visible(&self) -> bool {
        if self.dock_enabled() {
            return self.filmstrip_preview_visible() && self.dock_visible.contains(Pane::Gallery)
                || self.enabled(Feature::Preview) && self.dock_visible.contains(Pane::Preview);
        }
        self.enabled(Feature::Preview)
            && (self.filmstrip_preview_visible()
                || !self.enabled(Feature::Layouts)
                || self.settings.layout != LayoutMode::Gallery)
    }

    fn filmstrip_preview_visible(&self) -> bool {
        self.settings.mode == ViewMode::Filmstrip
            && self.enabled(Feature::Thumbnails)
            && self.enabled(Feature::Preview)
            && self.enabled(Feature::FilmstripPreview)
    }

    fn inspector_visible(&self) -> bool {
        if self.dock_enabled() {
            return [
                Pane::Preview,
                Pane::Information,
                Pane::Histogram,
                Pane::Marks,
            ]
            .into_iter()
            .any(|pane| self.dock_visible.contains(pane));
        }
        (!self.enabled(Feature::Layouts) || self.settings.layout != LayoutMode::Gallery)
            && (self.enabled(Feature::Preview) && !self.filmstrip_preview_visible()
                || self.enabled(Feature::Info)
                || self.histogram_visible()
                || self.enabled(Feature::InspectorMarks)
                    && [
                        Feature::Rating,
                        Feature::ColorLabel,
                        Feature::Check,
                        Feature::Notes,
                        Feature::Categories,
                    ]
                    .into_iter()
                    .any(|feature| self.enabled(feature)))
    }

    fn slideshow_clock(&mut self, ctx: &Context) {
        #[cfg(windows)]
        if self.viewer_delete_pending() {
            return;
        }
        let repeat = self.settings.repeat && self.enabled(Feature::Repeat);
        #[cfg(windows)]
        let wait_for_additions = self.live_slides.is_some();
        #[cfg(not(windows))]
        let wait_for_additions = false;
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if !viewer.playing {
            return;
        }
        let now = Instant::now();
        let index = viewer.sequence[viewer.position];
        if self.photos[index].video {
            if self
                .video_player
                .as_ref()
                .is_some_and(|(_, player)| !player.done())
            {
                return;
            }
            if viewer.position + 1 < viewer.sequence.len() || repeat {
                self.step(1, repeat);
                ctx.request_repaint();
            } else if !wait_for_additions && (self.changes.is_none() || !viewer.follows_scan) {
                viewer.playing = false;
                viewer.finished = true;
            }
            return;
        }
        let Some(deadline) = viewer.deadline else {
            let animated_ready = self.animation_player.as_ref().is_some_and(|(key, player)| {
                key.folder == self.folder_ticket && key.index == index && player.texture.is_some()
            });
            if self.full.contains_key(&index)
                || self.thumbs.get(&index).is_some_and(Option::is_some)
                || animated_ready
            {
                let delay = Duration::from_secs(self.settings.interval);
                viewer.deadline = Some(now + delay);
                ctx.request_repaint_after(delay);
            }
            return;
        };
        if now < deadline {
            ctx.request_repaint_after(deadline - now);
        } else if viewer.position == 0
            && self.photos[index].raw
            && !viewer.first_raw_grace
            && !self.full.contains_key(&index)
        {
            let grace = Duration::from_millis(800);
            viewer.first_raw_grace = true;
            viewer.deadline = Some(now + grace);
            ctx.request_repaint_after(grace);
        } else if viewer.position + 1 < viewer.sequence.len() || repeat {
            self.step(1, repeat);
            ctx.request_repaint();
        } else if !wait_for_additions && (self.changes.is_none() || !viewer.follows_scan) {
            viewer.playing = false;
            viewer.deadline = None;
            viewer.finished = true;
        }
    }

    fn slides_include_video(&self) -> bool {
        self.enabled(Feature::VideoSlides) && self.enabled(Feature::VideoPlayback)
    }

    fn current_video_index(&self) -> Option<usize> {
        self.viewer
            .as_ref()
            .and_then(|viewer| viewer.sequence.get(viewer.position).copied())
            .filter(|&index| self.photos[index].video)
    }

    fn sync_video(&mut self, ctx: &Context) {
        #[cfg(windows)]
        if self.viewer_delete_pending() || self.review.waiting_after_removal {
            return;
        }
        let index = self
            .current_video_index()
            .filter(|_| self.comparison.is_none() && self.enabled(Feature::VideoPlayback));
        match (&mut self.video_player, index) {
            (Some((current, player)), Some(index)) if *current == index => player.update(ctx),
            (_, Some(index)) => {
                let audio = self.enabled(Feature::VideoAudio);
                let volume = if self.enabled(Feature::VideoVolumeCarry) {
                    self.settings.video_volume
                } else {
                    100
                };
                self.video_player = Some((
                    index,
                    video::Player::open(self.photos[index].path.to_path_buf(), audio, volume, ctx),
                ));
            }
            (_, None) => self.video_player = None,
        }
    }

    fn pick(&mut self, position: usize, modifiers: egui::Modifiers) {
        let index = self.order[position];
        let previous = self.preview;
        let modifiers = if self.enabled(Feature::Selection) {
            modifiers
        } else {
            egui::Modifiers::NONE
        };
        if modifiers.shift {
            let anchor = self
                .anchor
                .and_then(|id| self.order.iter().position(|item| *item == id))
                .unwrap_or(position);
            if !modifiers.command {
                self.selected.clear();
            }
            self.selected.extend(
                self.order[anchor.min(position)..=anchor.max(position)]
                    .iter()
                    .copied(),
            );
        } else {
            if modifiers.command {
                if !self.selected.remove(&index) {
                    self.selected.insert(index);
                }
            } else {
                self.selected.clear();
                self.selected.insert(index);
            }
            self.anchor = Some(index);
        }
        self.preview = self
            .selected
            .contains(&index)
            .then_some(index)
            .or_else(|| self.selected.last().copied());
        if self.preview != previous {
            self.category_input.clear();
        }
        self.prioritize_view();
    }

    fn accept_dropped_files(&mut self, ctx: &Context) {
        if !ctx.input(|input| !input.raw.dropped_files.is_empty()) {
            return;
        }
        #[cfg(windows)]
        if let Some(destination) = self.external_drop_destination(ctx) {
            let files = ctx.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
            self.open_external_drop_transfer(
                files.iter().map(|file| file.path().to_owned()).collect(),
                destination,
                ctx,
            );
            return;
        }
        if self.enabled(Feature::Drop)
            && let Some(path) = ctx
                .input_mut(|input| std::mem::take(&mut input.raw.dropped_files))
                .first()
                .map(|file| file.path().to_owned())
        {
            self.open_requested_path(path, false, ctx);
        }
    }

    #[cfg(windows)]
    fn external_drop_destination(&self, ctx: &Context) -> Option<PathBuf> {
        if !self.enabled(Feature::TransferIntoGallery)
            || self.viewer.is_some()
            || self.comparison.is_some()
            || self.archive_view.is_some()
        {
            return None;
        }
        let (folder, area) = self.gallery_drop_area?;
        if folder != self.folder_ticket {
            return None;
        }
        let position = crate::shell_drag::client_cursor(self.slideshow_window.hwnd()?)?;
        let scale = ctx.pixels_per_point();
        area.contains(pos2(position.x as f32 / scale, position.y as f32 / scale))
            .then(|| self.folder.clone())
            .flatten()
    }

    fn select_from_list(&mut self, invert: bool) {
        self.selected = self
            .order
            .iter()
            .copied()
            .filter(|index| !invert || !self.selected.contains(index))
            .collect();
        self.preview = self
            .preview
            .filter(|index| self.selected.contains(index))
            .or_else(|| {
                self.order
                    .iter()
                    .copied()
                    .find(|index| self.selected.contains(index))
            });
        self.anchor = self.preview;
        self.prioritize_view();
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
        self.preview = None;
        self.anchor = None;
        self.prioritize_view();
    }

    fn selection_commands(&mut self, ui: &mut Ui) {
        use crate::shortcuts::Action;
        if !self.enabled(Feature::Selection) {
            return;
        }
        if self.enabled(Feature::SelectAll)
            && ui
                .button("すべて選択")
                .on_hover_text(self.shortcut_hint(Action::All))
                .clicked()
        {
            self.select_from_list(false);
            ui.close();
        }
        if self.enabled(Feature::InvertSelection)
            && ui
                .button("選択を反転")
                .on_hover_text(self.shortcut_hint(Action::Invert))
                .clicked()
        {
            self.select_from_list(true);
            ui.close();
        }
        if ui
            .add_enabled(!self.selected.is_empty(), egui::Button::new("選択を解除"))
            .on_hover_text(self.shortcut_hint(Action::Close))
            .clicked()
        {
            self.clear_selection();
            ui.close();
        }
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        let mut changes = Vec::new();
        for (feature, label) in [
            (Feature::FolderTree, "フォルダツリー"),
            (Feature::CompactTree, "ツリーの行間を詰める"),
            (Feature::FolderEntries, "一覧にサブフォルダを表示"),
            (Feature::HiddenEntries, "隠し項目を表示"),
            (Feature::ShowExtensions, "拡張子を表示"),
            (Feature::Preview, "プレビュー"),
            (Feature::Info, "ファイル情報"),
            (Feature::InspectorMarks, "評価・カテゴリ・メモ"),
        ] {
            let mut visible = self.enabled(feature);
            if ui.checkbox(&mut visible, label).changed() {
                changes.push((feature, visible));
            }
        }
        if self.settings.layout == LayoutMode::Gallery
            && changes.iter().any(|&(feature, on)| {
                on && matches!(
                    feature,
                    Feature::Preview | Feature::Info | Feature::InspectorMarks
                )
            })
        {
            self.settings.layout = LayoutMode::ThreePane;
        }
        self.update_features(&ui.ctx().clone(), &changes);
        #[cfg(windows)]
        if self.enabled(Feature::PhotoSets) {
            let mut collapsed = self.settings.collapse_photo_sets;
            if ui
                .checkbox(&mut collapsed, "RAW・JPEGを1枚にまとめる")
                .changed()
            {
                self.set_photo_sets_collapsed(collapsed, ui.ctx());
            }
        }
        let mut save_inspection = false;
        if self.enabled(Feature::Histogram)
            && ui
                .checkbox(&mut self.settings.histogram_visible, "ヒストグラム")
                .changed()
        {
            if self.settings.histogram_visible && self.settings.layout == LayoutMode::Gallery {
                self.settings.layout = LayoutMode::ThreePane;
            }
            if self.settings.histogram_visible && self.dock_enabled() {
                self.dock_focus = Some(Pane::Histogram);
            }
            save_inspection = true;
        }
        if self.enabled(Feature::ClippingWarnings) {
            save_inspection |= ui
                .checkbox(&mut self.settings.clip_visible, "白飛び・黒つぶれの警告")
                .changed();
        }
        if save_inspection {
            self.persist();
        }
        ui.separator();
        let initial = self.settings.mode;
        if self.enabled(Feature::Thumbnails) {
            ui.selectable_value(&mut self.settings.mode, ViewMode::Grid, "サムネイル");
            ui.selectable_value(
                &mut self.settings.mode,
                ViewMode::Filmstrip,
                "フィルムストリップ",
            );
        }
        if self.enabled(Feature::Details) {
            ui.selectable_value(&mut self.settings.mode, ViewMode::Details, "詳細リスト");
        }
        if self.enabled(Feature::ThumbnailDetails) {
            ui.selectable_value(
                &mut self.settings.mode,
                ViewMode::ThumbnailDetails,
                "サムネイル付き詳細リスト",
            );
        }
        if self.enabled(Feature::DetailColumns)
            && self.effective_mode().is_some_and(ViewMode::is_details)
            && ui.button("詳細リストの列を編集").clicked()
        {
            self.detail_columns.open = true;
            ui.close();
        }
        self.thumbnail_refresh_menu(ui);
        let initial_layout = self.settings.layout;
        if self.enabled(Feature::Layouts) {
            ui.separator();
            ui.selectable_value(
                &mut self.settings.layout,
                LayoutMode::ThreePane,
                "ツリー・一覧・右プレビュー",
            );
            ui.selectable_value(
                &mut self.settings.layout,
                LayoutMode::LeftPreview,
                "ツリーとプレビューを左に配置",
            );
            ui.selectable_value(&mut self.settings.layout, LayoutMode::Gallery, "一覧を優先");
            if self.enabled(Feature::DockPanels) {
                ui.selectable_value(
                    &mut self.settings.layout,
                    LayoutMode::Custom,
                    "パネルを自由に配置",
                )
                .on_hover_text(
                    "タブをパネルの中央へドラッグするとまとめられ、端へドラッグすると分割できます",
                );
                if self.dock_enabled() {
                    let mut navigation = !self.settings.dock_navigation_hidden;
                    if ui
                        .checkbox(&mut navigation, "ナビゲーションパネル")
                        .changed()
                    {
                        self.settings.dock_navigation_hidden = !navigation;
                        if navigation {
                            self.dock_focus = Some(Pane::Navigation);
                        }
                        self.persist();
                    }
                    if ui.button("自由配置を初期状態に戻す").clicked() {
                        self.dock_layout = None;
                        self.settings.panel_layout = None;
                        self.settings.dock_navigation_hidden = false;
                        self.persist();
                    }
                }
            }
            if ui.button("現在のレイアウトを保存").clicked() {
                self.settings.custom_layout = Some(LayoutSnapshot {
                    mode: self.settings.mode,
                    layout: self.settings.layout,
                    tile_width: self.settings.tile_width,
                    detail_thumbnail_edge: self.settings.detail_thumbnail_edge,
                    grid: self.settings.grid,
                    panels: self
                        .dock_enabled()
                        .then(|| self.dock_layout.clone())
                        .flatten(),
                    dock_navigation_hidden: self.settings.dock_navigation_hidden,
                });
                self.persist();
            }
            if self.settings.custom_layout.is_some()
                && ui.button("保存したレイアウトを復元").clicked()
                && let Some(saved) = self.settings.custom_layout.clone()
            {
                self.settings.layout = saved.layout;
                self.settings.mode = saved.mode;
                self.settings.tile_width = saved.tile_width;
                self.settings.detail_thumbnail_edge = saved.detail_thumbnail_edge;
                self.settings.grid = saved.grid;
                if saved.layout == LayoutMode::Custom {
                    self.settings.panel_layout = saved.panels;
                    self.settings.dock_navigation_hidden = saved.dock_navigation_hidden;
                    self.dock_layout = None;
                }
                self.persist();
            }
        }
        if initial != self.settings.mode || initial_layout != self.settings.layout {
            self.prioritize_view();
            self.persist();
        }
    }

    fn effective_mode(&self) -> Option<ViewMode> {
        use ViewMode::{Details, Filmstrip, Grid, ThumbnailDetails};
        let grid = self.enabled(Feature::Thumbnails);
        let details = self.enabled(Feature::Details);
        let thumbnail_details = self.enabled(Feature::ThumbnailDetails);
        match self.settings.mode {
            Details if details => Some(Details),
            ThumbnailDetails if thumbnail_details => Some(ThumbnailDetails),
            ThumbnailDetails if details => Some(Details),
            Filmstrip if grid => Some(Filmstrip),
            _ if grid => Some(Grid),
            _ if details => Some(Details),
            _ if thumbnail_details => Some(ThumbnailDetails),
            _ => None,
        }
    }

    fn gallery(&mut self, ui: &mut Ui, pane_width: f32) {
        let Some(mode) = self.effective_mode() else {
            ui.label("機能設定で一覧の表示形式を有効にしてください");
            self.pause_photo_thumbnails();
            self.raw_thumbs.prioritize([]);
            self.video_thumbs.prioritize([]);
            self.folder_covers.pause();
            return;
        };
        #[cfg(windows)]
        {
            self.gallery_drop_area = Some((
                self.folder_ticket,
                ui.available_rect_before_wrap().intersect(ui.clip_rect()),
            ));
        }
        self.folder_covers
            .begin(mode != ViewMode::Details && self.enabled(Feature::FolderThumbnails));
        let scrolls_horizontally = mode == ViewMode::Filmstrip && !self.vertical_filmstrip();
        self.scroll_anchor.begin(mode, scrolls_horizontally);
        self.gallery_content(ui, pane_width, mode);
        self.request_folder_covers(ui.ctx());
        #[cfg(feature = "qa")]
        self.verify_folder_covers(ui.ctx());
    }

    fn gallery_content(&mut self, ui: &mut Ui, pane_width: f32, mode: ViewMode) {
        let folder_count = self.folder_count();
        let count = folder_count + self.order.len();
        if count == 0 {
            ui.centered_and_justified(|ui| {
                if let Some(problem) = &self.problem {
                    ui.label(problem);
                } else if self.changes.is_some() {
                    ui.label("フォルダを読み込み中…");
                } else if self.catalog_scope.is_some() {
                    ui.label("この条件に一致する写真・動画がありません");
                } else if self.active_album.is_some() {
                    ui.label("表示できる写真・動画がありません。フォルダの一覧から登録できます。");
                } else if self.folder.is_some() {
                    ui.label("表示できる写真・動画がありません");
                } else {
                    ui.vertical_centered(|ui| {
                        ui.heading("写真のフォルダを開く");
                        ui.label(
                            RichText::new("ここにフォルダをドロップできます").color(muted_text()),
                        );
                        ui.add_space(12.0);
                        if ui.button("フォルダを選択").clicked() {
                            self.choose_folder(&ui.ctx().clone());
                        }
                    });
                }
            });
            return;
        }
        if mode.is_details() {
            self.details_list(ui, mode == ViewMode::ThumbnailDetails);
            return;
        }
        if mode == ViewMode::Filmstrip {
            self.filmstrip(ui);
            #[cfg(feature = "qa")]
            self.verify_group_surface(ui.ctx(), self.thumbs.values().any(Option::is_some));
            return;
        }
        let available = (ui.available_width().min(pane_width) - 17.0).max(1.0);
        let layout = self.thumbnail_grid(available);
        let (columns, gap, width, height) =
            (layout.columns, layout.gap, layout.width, layout.height);
        self.grid_selection
            .begin(self.enabled(Feature::Selection) && self.enabled(Feature::DragSelection));
        let proportional = self.grid_style().proportional();
        let paint = self.grid_paint();
        let (visible, open_folder, viewport, offset) = if proportional || self.grouping.active() {
            self.measured_grid(ui, available, &layout, proportional, paint)
        } else {
            let mut visible = 0..0;
            let mut open_folder = None;
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            let mut area = egui::ScrollArea::vertical()
                .auto_shrink([false; 2])
                .id_salt(self.folder_ticket);
            if let Some((position, inset)) = self.scroll_anchor.restore(&self.order) {
                let row = (folder_count + position) / columns;
                area = area.vertical_scroll_offset((row as f32 * (height + gap) - inset).max(0.0));
            }
            let output = area.show_rows(ui, height, count.div_ceil(columns), |ui, rows| {
                self.grid_selection.scroll(ui);
                visible = (rows.start * columns).saturating_sub(folder_count)
                    ..(rows.end * columns).min(count).saturating_sub(folder_count);
                for row in rows {
                    ui.horizontal(|ui| {
                        let start = row * columns;
                        let end = ((row + 1) * columns).min(count);
                        let length = end - start;
                        let left = layout.row_offset(available, width * length as f32, length);
                        if left > 0.0 {
                            ui.add_space(left);
                        }
                        for position in start..end {
                            if position < folder_count {
                                if self
                                    .folder_card(ui, position, vec2(width, height), paint)
                                    .clicked()
                                {
                                    open_folder = Some(position);
                                }
                            } else {
                                self.card(ui, position - folder_count, vec2(width, height), paint);
                            }
                        }
                    });
                }
            });
            (
                visible,
                open_folder,
                output.inner_rect,
                output.state.unclamped_offset(),
            )
        };
        self.finish_grid_selection(ui, viewport, offset);
        if let Some(position) = open_folder {
            self.open(self.subfolders[position].path.clone(), ui.ctx());
            return;
        }
        if self.viewer.is_some() {
            return;
        }
        #[cfg(all(windows, feature = "qa"))]
        let text_search_ready = crate::qa::text_search().is_none() || self.text_search_ready();
        #[cfg(feature = "qa")]
        let similarity_ready = !crate::qa::similar() || self.similar_ready();
        #[cfg(feature = "qa")]
        let histogram_ready = !crate::qa::histogram() || self.histogram_ready();
        #[cfg(feature = "qa")]
        if let Some(probe) = &mut self.probe {
            let stills = self.order[visible.clone()]
                .iter()
                .filter(|&&index| self.photos[index].is_still());
            let visible_count = stills.clone().count();
            let loaded = stills
                .filter(|index| self.thumbs.get(index).is_some_and(Option::is_some))
                .count();
            let video_thumbnail = self.order[visible.clone()].iter().any(|&index| {
                self.photos[index].video && self.thumbs.get(&index).is_some_and(Option::is_some)
            });
            let preview_ready = if crate::qa::metadata() {
                self.metadata_panel.exif_ready()
            } else {
                !crate::qa::selection()
                    || self
                        .preview
                        .is_some_and(|index| self.full.get(&index).is_some_and(Option::is_some))
            };
            let preview_ready = preview_ready
                && (!crate::qa::large_thumbs()
                    || self
                        .large_thumbs
                        .values()
                        .flatten()
                        .any(|texture| texture.size()[0].max(texture.size()[1]) > 192));
            #[cfg(windows)]
            let preview_ready = preview_ready && text_search_ready;
            probe.gallery(
                ui.ctx(),
                loaded,
                visible_count,
                preview_ready && similarity_ready && histogram_ready,
                video_thumbnail,
            );
            if probe.measures_scroll() {
                probe.scroll_frame(
                    ui.ctx(),
                    crate::qa::GridFrame {
                        viewport,
                        offset: offset.y,
                        first_position: visible.start,
                        full: visible_count > 0 && loaded == visible_count,
                        large_count: self.order[visible.clone()]
                            .iter()
                            .filter(|index| {
                                self.large_thumbs.get(index).is_some_and(Option::is_some)
                            })
                            .count(),
                        cover_count: self.folder_covers.visible_texture_count(),
                    },
                );
            }
        }
        self.request_thumbnails(visible.clone(), columns, ui.ctx());
        self.request_large_thumbnails(ui.ctx(), width, visible);
        #[cfg(feature = "qa")]
        self.verify_group_surface(ui.ctx(), self.thumbs.values().any(Option::is_some));
    }

    fn folder_count(&self) -> usize {
        if self.enabled(Feature::FolderEntries) {
            self.subfolders.len()
        } else {
            0
        }
    }

    fn folder_card(
        &mut self,
        ui: &mut Ui,
        position: usize,
        size: Vec2,
        paint: grid::TilePaint,
    ) -> egui::Response {
        let folder = &self.subfolders[position];
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &folder.name));
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        painter.rect_filled(
            rect,
            7.0,
            if response.hovered() {
                Color32::from_rgb(42, 49, 61)
            } else {
                tile_fill()
            },
        );
        if response.has_focus() || paint.framed(true) {
            painter.rect_stroke(
                rect,
                7.0,
                Stroke::new(
                    1.0,
                    if response.has_focus() {
                        accent_color()
                    } else {
                        panel_border()
                    },
                ),
                StrokeKind::Inside,
            );
        }
        let stacked = rect.height() >= 65.0;
        if ui.is_rect_visible(rect) {
            self.folder_covers.record(position);
        }
        let cover = self.folder_covers.texture(position);
        if let Some(texture) = cover {
            let image_rect = if stacked {
                Rect::from_min_max(rect.min + vec2(5.0, 5.0), rect.max - vec2(5.0, 24.0))
            } else {
                Rect::from_center_size(
                    rect.left_center() + vec2(15.0, 0.0),
                    vec2(23.0, (rect.height() - 4.0).max(1.0)),
                )
            };
            painter.rect_filled(image_rect, 3.0, paint.background.unwrap_or(surface_fill()));
            draw_photo(ui, image_rect, texture);
            if stacked {
                icons::Icon::Folder.paint_scaled(
                    &painter,
                    rect.left_bottom() + vec2(13.0, -12.0),
                    accent_color(),
                    0.8,
                );
            }
        } else {
            let icon_center = if stacked {
                rect.center() - vec2(0.0, 10.0)
            } else {
                rect.left_center() + vec2(13.0, 0.0)
            };
            icons::Icon::Folder.paint_scaled(
                &painter,
                icon_center,
                accent_color(),
                if stacked { 1.6 } else { 1.0 },
            );
        }
        let text_width = if stacked && cover.is_some() {
            rect.width() - 34.0
        } else if stacked {
            rect.width() - 12.0
        } else {
            rect.width() - 35.0
        };
        let mut label = egui::text::LayoutJob::simple(
            folder.name.clone(),
            FontId::proportional(13.0),
            text_ink(),
            text_width.max(1.0),
        );
        label.wrap.max_rows = 1;
        label.wrap.break_anywhere = true;
        let text = painter.layout_job(label);
        let text_origin = if stacked && cover.is_some() {
            rect.left_bottom() + vec2(25.0, -12.0 - text.size().y / 2.0)
        } else if stacked {
            rect.center() + vec2(-text.size().x / 2.0, 8.0)
        } else {
            rect.left_center() + vec2(29.0, -text.size().y / 2.0)
        };
        painter.galley(text_origin, text, text_ink());
        let response = response.on_hover_text(folder.path.display().to_string());
        self.grid_selection.record(None, response.rect);
        #[cfg(all(windows, feature = "qa"))]
        if crate::qa::drag_feedback() && position == 0 {
            ui.ctx().data_mut(|data| {
                data.insert_temp(crate::qa::drag_target(), response.rect.center())
            });
        }
        #[cfg(windows)]
        if let Some(files) = tree::file_drop(
            &response,
            &folder.path,
            self.enabled(Feature::DragFileFeedback),
        ) {
            self.open_drop_transfer(files, ui.ctx());
        }
        response
    }

    fn pause_photo_thumbnails(&self) {
        self.grid_decode.prioritize([]);
        if let Some(pool) = &self.hdr_thumbs {
            pool.prioritize([]);
        }
    }

    fn request_thumbnails(
        &mut self,
        visible: std::ops::Range<usize>,
        columns: usize,
        ctx: &Context,
    ) {
        let margin = if self.enabled(Feature::Prefetch) {
            (columns * 2).clamp(8, 48)
        } else {
            0
        };
        let nearby =
            visible.start.saturating_sub(margin)..(visible.end + margin).min(self.order.len());
        if self.thumbs.len() > nearby.len().saturating_add(64).max(350) {
            let retained: BTreeSet<_> = self.order[nearby.clone()].iter().copied().collect();
            self.thumbs.retain(|index, _| {
                retained.contains(index)
                    || self.selected.contains(index) && self.selected.len() <= 24
            });
        }
        let priorities = visible
            .clone()
            .chain(visible.end..nearby.end)
            .chain(nearby.start..visible.start);
        let stills = priorities.filter_map(|position| {
            let index = self.order[position];
            (self.photos[index].is_still()
                && !self.photos[index].raw
                && !self.thumbs.contains_key(&index))
            .then(|| self.thumbnail_job(index))
        });
        let mut hdr = Vec::new();
        self.grid_decode.prioritize(stills.filter_map(|job| {
            if self.photos[job.key.index].hdr.is_some() {
                hdr.push(job);
                None
            } else {
                Some(job)
            }
        }));
        if !hdr.is_empty() || self.hdr_thumbs.is_some() {
            self.hdr_thumbs
                .get_or_insert_with(|| {
                    Pool::new(
                        1,
                        PoolKind::Photos,
                        Some(Arc::clone(&self.thumbnail_cache)),
                        ctx,
                    )
                })
                .prioritize(hdr);
        }
        self.request_media_thumbnails(visible);
    }

    fn request_media_thumbnails(&self, visible: std::ops::Range<usize>) {
        let selected = self.preview.filter(|_| self.preview_visible());
        let priorities = self.order[visible].iter().copied().chain(selected);
        if self.enabled(Feature::VideoThumbs) && self.enabled(Feature::VideoFiles) {
            self.video_thumbs
                .prioritize(priorities.clone().filter_map(|index| {
                    (self.photos[index].video && !self.thumbs.contains_key(&index))
                        .then(|| self.thumbnail_job(index))
                }));
        }
        if self.enabled(Feature::RawThumbnails) && self.enabled(Feature::RawFiles) {
            self.raw_thumbs.prioritize(priorities.filter_map(|index| {
                (self.photos[index].raw && !self.thumbs.contains_key(&index))
                    .then(|| self.thumbnail_job(index))
            }));
        }
    }

    fn card(&mut self, ui: &mut Ui, position: usize, size: Vec2, paint: grid::TilePaint) {
        let index = self.order[position];
        let selected = self.selected.contains(&index);
        let style = self.tile_content(size);
        #[cfg(windows)]
        let drag_files = self.grid_selection.in_grid()
            && selected
            && self.file_drag_enabled()
            && self.file_action_ready();
        #[cfg(not(windows))]
        let drag_files = false;
        let sense = if drag_files {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        self.scroll_anchor.record(index, rect, ui.clip_rect());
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
        let area = if style.photo_grid {
            painter.rect_filled(rect, 0.0, paint.background.unwrap_or(tile_fill()));
            rect
        } else {
            painter.rect_filled(rect, 7.0, tile_fill());
            Rect::from_min_max(
                rect.min + vec2(5.0, 5.0),
                rect.max - vec2(5.0, style.caption_height() + 5.0),
            )
        };
        let large =
            self.enabled(Feature::LargeThumbnails) && size.x * ui.ctx().pixels_per_point() >= 260.0;
        let texture = if large {
            self.large_thumbs.get(&index).and_then(Option::as_ref)
        } else {
            None
        }
        .or_else(|| self.thumbs.get(&index).and_then(Option::as_ref));
        #[cfg(windows)]
        let set_count = self.photo_sets.count(index);
        #[cfg(not(windows))]
        let set_count = 1;
        if let Some(extra) = self.photos[index].extra {
            painter.rect_filled(area, 3.0, surface_fill());
            let label = if area.width() >= 80.0 {
                extra.label()
            } else {
                match extra {
                    crate::catalog::ExtraFile::Sidecar => "関連",
                    crate::catalog::ExtraFile::Audio => "音声",
                }
            };
            painter.with_clip_rect(area.intersect(ui.clip_rect())).text(
                area.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(12.0),
                muted_text(),
            );
        } else if let Some(texture) = texture {
            if !style.photo_grid
                && let Some(background) = paint.background
            {
                painter.rect_filled(area, 0.0, background);
            }
            draw_photo(ui, area, texture);
            if style.kind
                && (set_count > 1
                    || self.photos[index].video
                    || self.photos[index].raw
                    || self.photos[index].pdf)
            {
                let label = if set_count > 1 {
                    format!("画像 {set_count} 件")
                } else if self.photos[index].video {
                    "動画".to_owned()
                } else if self.photos[index].pdf {
                    "PDF".to_owned()
                } else {
                    "RAW".to_owned()
                };
                let font = FontId::proportional(11.0);
                let galley = painter.layout_no_wrap(label, font, text_ink());
                let badge =
                    Rect::from_min_size(area.min + vec2(4.0, 4.0), galley.size() + vec2(8.0, 4.0));
                painter.rect_filled(badge, 3.0, surface_fill());
                painter.galley(badge.min + vec2(4.0, 2.0), galley, text_ink());
            }
        } else if style.kind
            && (self.photos[index].video
                || self.photos[index].raw && !self.thumbs.contains_key(&index))
        {
            painter.rect_filled(area, 3.0, surface_fill());
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                if self.photos[index].video {
                    "動画"
                } else {
                    "RAW"
                },
                FontId::proportional(13.0),
                muted_text(),
            );
        } else if self.thumbs.contains_key(&index) {
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                "表示不可",
                FontId::proportional(12.0),
                muted_text(),
            );
        } else {
            painter.rect_filled(area, 3.0, surface_fill());
        }
        if style.marks
            && let Some(color) = self.color_label(index)
        {
            painter.circle_filled(pos2(rect.right() - 12.0, rect.top() + 12.0), 4.5, color);
        }
        if style.name || style.marks {
            let summary = if style.marks {
                self.mark_summary(index)
            } else {
                String::new()
            };
            let caption = match (style.name, summary.trim().is_empty()) {
                (true, true) => self.list_filename(index).into_owned(),
                (true, false) => format!("{}  {}", summary.trim(), self.list_filename(index)),
                (false, _) => summary,
            };
            if !caption.is_empty() {
                let title = Rect::from_min_max(
                    pos2(rect.left() + 5.0, rect.bottom() - 21.0),
                    rect.max - vec2(5.0, 1.0),
                );
                if style.photo_grid {
                    let band = Rect::from_min_max(pos2(rect.left(), title.top() - 2.0), rect.max);
                    painter.rect_filled(band, 0.0, Color32::from_black_alpha(160));
                }
                ui.new_child(egui::UiBuilder::new().max_rect(title)).add(
                    egui::Label::new(RichText::new(caption).size(12.0).color(muted_text()))
                        .truncate()
                        .sense(Sense::hover()),
                );
            }
        }
        if selected || paint.framed(!style.photo_grid) {
            ui.painter().rect_stroke(
                rect,
                if style.photo_grid { 0.0 } else { 7.0 },
                Stroke::new(
                    if selected { 2.0 } else { 1.0 },
                    if selected {
                        accent_color()
                    } else {
                        panel_border()
                    },
                ),
                StrokeKind::Inside,
            );
        }
        let path = Arc::clone(&self.photos[index].path);
        let response = response.on_hover_text(path.display().to_string());
        if response.double_clicked() && !self.grid_selection.selecting() {
            self.open_photo(position);
        } else if response.clicked() && !self.grid_selection.selecting() {
            self.pick(position, ui.input(|input| input.modifiers));
        }
        self.file_context(response, &path);
    }

    fn list_filename(&self, index: usize) -> std::borrow::Cow<'_, str> {
        let photo = &self.photos[index];
        if !self.enabled(Feature::ShowExtensions) {
            if let Some(stem) = photo.path.file_stem() {
                return stem.to_string_lossy();
            }
        }
        std::borrow::Cow::Borrowed(&photo.name)
    }

    fn viewer_controls(&mut self, ui: &mut Ui) {
        let Some(viewer) = &self.viewer else { return };
        let index = viewer.sequence[viewer.position];
        let title = self.photos[index].name.clone();
        let position = viewer.position + 1;
        let total = viewer.sequence.len();
        let playing = viewer.playing;
        #[cfg(windows)]
        let slideshow = viewer.slideshow_mode;
        let is_video = self.photos[index].video;
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            if ui.button("一覧に戻る").on_hover_text("Esc").clicked() {
                self.preview = Some(index);
                self.close_viewer(&ctx);
                self.prioritize_view();
            }
            if ui
                .add_enabled(position > 1, egui::Button::new("前へ"))
                .clicked()
            {
                self.step(-1, false);
            }
            if ui
                .add_enabled(position < total, egui::Button::new("次へ"))
                .clicked()
            {
                self.step(1, false);
            }
            if self.enabled(Feature::Slideshow)
                && (!is_video || self.slides_include_video())
                && ui
                    .button(if playing {
                        "一時停止"
                    } else if self
                        .viewer
                        .as_ref()
                        .is_some_and(|viewer| viewer.slideshow_mode)
                    {
                        "再開"
                    } else {
                        "スライドショー"
                    })
                    .on_hover_text(self.shortcut_hint(crate::shortcuts::Action::Play))
                    .clicked()
            {
                self.start_slideshow(&ctx);
            }
            self.viewer_help_button(ui);
            if !self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.slideshow_mode)
            {
                self.session_menu(ui);
            }
            #[cfg(windows)]
            if !slideshow
                && self.can_open_photo_set(index)
                && ui.small_button("写真の組…").clicked()
            {
                self.open_photo_set(index, &ctx);
            }
            #[cfg(windows)]
            if slideshow && self.enabled(Feature::SlideshowDelete) {
                let shortcut = self.shortcut_hint(crate::shortcuts::Action::Quarantine);
                let label = if shortcut.is_empty() {
                    format!("表示中のファイルを{}へ移動", self.delete_target_label())
                } else {
                    format!(
                        "表示中のファイルを{}へ移動 · {shortcut}",
                        self.delete_target_label()
                    )
                };
                if icons::Icon::Trash
                    .button(
                        ui,
                        &label,
                        vec2(31.0, 26.0),
                        !self.viewer_delete_pending(),
                        false,
                    )
                    .clicked()
                {
                    self.delete_displayed_file(&ctx);
                }
            }
            if !is_video {
                self.animation_controls(ui);
            }
            ui.label(RichText::new(format!("{position} / {total}")).color(muted_text()));
            ui.add(egui::Label::new(title).truncate());
        });
    }

    fn viewer_ui(&mut self, ui: &mut Ui) {
        #[cfg(windows)]
        let reviewing = self.review.active;
        #[cfg(not(windows))]
        let reviewing = false;
        #[cfg(windows)]
        if self.review.waiting_after_removal {
            self.review_controls(ui);
            if self.review.waiting_after_removal {
                self.review_waiting_screen(ui);
            }
            return;
        }
        self.clear_ready_delete_frame();
        let slideshow = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.slideshow_mode);
        if !slideshow && !self.minimal_viewer {
            egui::Frame::new()
                .fill(tile_fill())
                .inner_margin(egui::Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    #[cfg(windows)]
                    if reviewing {
                        self.review_controls(ui);
                        return;
                    }
                    self.viewer_controls(ui);
                });
            ui.add_space(6.0);
        }
        let Some(viewer) = &self.viewer else { return };
        let index = viewer.sequence[viewer.position];
        if self.photos[index].video {
            self.video_ui(ui, !slideshow && !self.minimal_viewer, slideshow);
            if self.viewer.is_none() {
                return;
            }
            if slideshow {
                self.slideshow_overlay(ui.ctx());
            } else if self.minimal_viewer {
                self.minimal_controls(ui.ctx());
            }
            return;
        }
        #[cfg(feature = "qa")]
        let (position, total) = (viewer.position + 1, viewer.sequence.len());
        let rotate = self.enabled(Feature::RotateView);
        let fit_options = self.fit_options();
        if !slideshow
            && !self.minimal_viewer
            && (self.enabled(Feature::Zoom) || rotate || fit_options)
        {
            self.zoom_controls(ui);
        }
        #[cfg(windows)]
        if !slideshow {
            #[cfg(feature = "qa")]
            if let Some(number) = crate::qa::document_page() {
                self.verify_document_page(ui.ctx(), index, number);
            }
            self.document_controls(ui, index);
        }
        #[cfg(windows)]
        let page = self.document_page(index);
        #[cfg(windows)]
        let other_page = page.is_some();
        #[cfg(not(windows))]
        let other_page = false;
        let clicks = self.viewer_click_actions(slideshow);
        let sense = if clicks
            .iter()
            .any(|action| *action != crate::viewer_mouse::ClickAction::None)
        {
            Sense::click_and_drag()
        } else {
            Sense::drag()
        };
        let (area, response) = ui.allocate_exact_size(ui.available_size(), sense);
        if self.handle_viewer_click(&response, clicks, index) {
            return;
        }
        if response.hovered() {
            self.viewer_wheel(ui, area, true);
        }
        let printable = cfg!(windows) && !slideshow && self.enabled(Feature::PhotoPrint);
        let editable = !slideshow && self.enabled(Feature::ImageEditor);
        if rotate || fit_options || printable || editable {
            response.context_menu(|ui| {
                if fit_options {
                    self.fit_commands(ui);
                }
                if rotate {
                    self.rotation_commands(ui);
                }
                #[cfg(windows)]
                if printable {
                    self.print_command(ui, Some(index));
                }
                if editable {
                    self.editor_command(ui, Some(index));
                }
            });
        }
        let canvas = self.slideshow_canvas(slideshow);
        let fade =
            slideshow && self.enabled(Feature::SlideshowTransition) && self.settings.slideshow_fade;
        ui.painter().rect_filled(area, 0.0, canvas);
        let background = self.viewer_backdrop(ui.ctx());
        let fit = self.viewer.as_ref().map_or(FitMode::Window, |viewer| {
            if self.photos[index].pdf && viewer.fit.needs_original() {
                FitMode::Window
            } else {
                viewer.fit
            }
        });
        let animated = self.animation_for(index);
        let animated_texture = animated.and_then(|player| player.texture.clone());
        #[cfg(feature = "qa")]
        let animation_frames = animated.map_or(0, |player| player.presented);
        let original = fit
            .needs_original()
            .then(|| {
                animated
                    .filter(|player| player.native_size)
                    .and(animated_texture.as_ref())
                    .or_else(|| self.original_pixels.get(&index).and_then(Option::as_ref))
            })
            .flatten();
        let texture = original
            .or(animated_texture.as_ref())
            .or_else(|| self.full.get(&index).and_then(Option::as_ref))
            .or_else(|| self.thumbs.get(&index).and_then(Option::as_ref));
        #[cfg(windows)]
        let (texture, original) = if let Some(page) = &page {
            let native = page.native.as_ref().filter(|_| fit.needs_original());
            (
                native.or(page.full.as_ref()).or(page.thumbnail.as_ref()),
                native,
            )
        } else {
            (texture, original)
        };
        let image_ready = texture.is_some();
        if let Some(texture) = texture {
            let viewer = self.viewer.as_mut().expect("viewer is visible");
            if response.dragged() && (viewer.zoom > 1.0 || fit != FitMode::Window) {
                viewer.pan += response.drag_delta();
            }
            let image_area = if slideshow || self.minimal_viewer {
                area
            } else {
                area.shrink(7.0)
            };
            let turns = if rotate { viewer.quarter_turns } else { 0 };
            let rendering_fit = if fit.needs_original() && original.is_none() {
                FitMode::Window
            } else {
                fit
            };
            let _drawn = studio::draw_zoomed(
                ui,
                image_area,
                texture,
                studio::ImageSizing {
                    factor: viewer.zoom,
                    fit: rendering_fit,
                },
                &mut viewer.pan,
                &background,
                turns,
            );
            if fade {
                let start = *viewer.frame_at.get_or_insert_with(Instant::now);
                let remaining = 1.0 - start.elapsed().as_secs_f32() / SLIDE_FADE.as_secs_f32();
                if remaining > 0.0 {
                    let [r, g, b, _] = canvas.to_array();
                    ui.painter().rect_filled(
                        area,
                        0.0,
                        Color32::from_rgba_unmultiplied(r, g, b, (remaining * 255.0) as u8),
                    );
                    ui.ctx().request_repaint_after(Duration::from_millis(16));
                }
            }
            #[cfg(windows)]
            if !slideshow && !other_page {
                self.text_highlight(ui, index, image_area, _drawn, turns);
            }
        } else if !self.paint_delete_frame(ui, area) {
            let status = if self.full.contains_key(&index) {
                "このファイルを表示できません"
            } else {
                "読み込み中…"
            }
            .to_owned();
            #[cfg(windows)]
            let status = page.as_ref().map_or(status, |page| {
                if page.failed {
                    format!("{}ページを表示できません", page.number)
                } else {
                    format!("{}ページを読み込み中…", page.number)
                }
            });
            ui.painter().text(
                area.center(),
                Align2::CENTER_CENTER,
                status,
                FontId::proportional(15.0),
                muted_text(),
            );
        }
        if fit.needs_original() && original.is_none() {
            let unable = self.original_pixels.contains_key(&index);
            #[cfg(windows)]
            let unable = page.as_ref().map_or(unable, |page| page.native_failed);
            let status = if unable {
                "この画像は指定した寸法にできません"
            } else {
                "元の寸法の画像を読み込み中…"
            };
            ui.painter().text(
                area.left_top() + vec2(14.0, 14.0),
                Align2::LEFT_TOP,
                status,
                FontId::proportional(13.0),
                accent_color(),
            );
        }
        #[cfg(all(windows, feature = "qa"))]
        let document_ready = crate::qa::document_page().is_some_and(|number| {
            if number == 1 {
                !self.enabled(Feature::DocumentPages)
                    && self.full.get(&index).is_some_and(Option::is_some)
            } else {
                page.as_ref().is_some_and(|page| page.number == number)
                    && self.document_strip_ready(index)
            }
        });
        #[cfg(feature = "qa")]
        if let Some(probe) = &mut self.probe {
            #[cfg(windows)]
            if document_ready {
                probe.capture_stable_surface(ui.ctx(), "document-page.png");
            }
            let ready = self.full.get(&index).is_some_and(Option::is_some);
            if crate::qa::animation().is_some() {
                probe.animation_surface(ui.ctx(), animation_frames, ready);
            }
            if crate::qa::original_pixels()
                && original.is_some_and(|texture| texture.size()[0] == 3000)
            {
                probe.capture_stable_surface(ui.ctx(), "original.png");
            }
            if ready && crate::qa::rotated_surface() {
                probe.capture_surface(ui.ctx(), "rotated.png");
            }
            probe.slide(
                ui.ctx(),
                position,
                ready || self.thumbs.get(&index).is_some_and(Option::is_some),
                ready,
                self.photos.len(),
                total,
            );
        }
        if image_ready {
            self.viewer_information_overlay(ui, area, index);
        }
        if slideshow {
            self.slideshow_caption(ui, index, area);
            self.slideshow_overlay(ui.ctx());
        } else if self.minimal_viewer {
            self.minimal_controls(ui.ctx());
        }
    }

    fn video_controls(&mut self, ui: &mut Ui) {
        let audio = self.enabled(Feature::VideoAudio);
        if let Some((_, player)) = &mut self.video_player
            && let Some(volume) = player.controls(ui, audio)
            && self.enabled(Feature::VideoVolumeCarry)
        {
            self.settings.video_volume = volume;
            let delay = Duration::from_millis(350);
            self.save_video_volume_at = Some(Instant::now() + delay);
            ui.ctx().request_repaint_after(delay);
        }
    }

    fn video_ui(&mut self, ui: &mut Ui, controls: bool, slideshow: bool) {
        if controls {
            self.video_controls(ui);
        }
        let clicks = self.viewer_click_actions(slideshow);
        let (area, response) = ui.allocate_exact_size(
            ui.available_size(),
            if clicks
                .iter()
                .any(|action| *action != crate::viewer_mouse::ClickAction::None)
            {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if let Some(index) = self.current_video_index()
            && self.handle_viewer_click(&response, clicks, index)
        {
            return;
        }
        if response.hovered() {
            self.viewer_wheel(ui, area, false);
        }
        ui.painter()
            .rect_filled(area, 0.0, Color32::from_rgb(12, 13, 15));
        if let Some((_index, player)) = &self.video_player {
            if let Some(texture) = &player.texture {
                draw_photo(ui, area, texture);
                #[cfg(feature = "qa")]
                if let Some(probe) = &mut self.probe {
                    probe.observe_video_volume(
                        *_index,
                        player.position(),
                        player.reported_volume(),
                    );
                    probe.playing_video(
                        ui.ctx(),
                        player.position(),
                        player.duration(),
                        self.photos.len(),
                    );
                }
                self.viewer_information_overlay(ui, area, *_index);
            } else if player.done() || !self.paint_loading_video(ui, area) {
                ui.painter().text(
                    area.center(),
                    Align2::CENTER_CENTER,
                    player.message(),
                    FontId::proportional(15.0),
                    muted_text(),
                );
            }
        } else if !self.enabled(Feature::VideoPlayback) || !self.paint_loading_video(ui, area) {
            let status = if self.enabled(Feature::VideoPlayback) {
                "動画を読み込み中…"
            } else {
                "機能設定で動画再生をオンにしてください"
            };
            ui.painter().text(
                area.center(),
                Align2::CENTER_CENTER,
                status,
                FontId::proportional(15.0),
                muted_text(),
            );
        }
    }

    fn paint_loading_video(&self, ui: &Ui, area: Rect) -> bool {
        if let Some(texture) = self
            .current_video_index()
            .and_then(|index| self.thumbs.get(&index))
            .and_then(Option::as_ref)
        {
            draw_photo(ui, area, texture);
            true
        } else {
            self.paint_delete_frame(ui, area)
        }
    }

    fn paint_delete_frame(&self, ui: &Ui, area: Rect) -> bool {
        let picture = self
            .viewer
            .as_ref()
            .and_then(|viewer| viewer.delete_frame.as_ref());
        #[cfg(windows)]
        let picture = picture.or_else(|| self.pending_delete_frame());
        let Some(texture) = picture else { return false };
        draw_photo(ui, area, texture);
        let text = ui.painter().layout_no_wrap(
            "切り替え中…".to_owned(),
            FontId::proportional(14.0),
            text_ink(),
        );
        let label = Rect::from_center_size(area.center_bottom() - vec2(0.0, 24.0), text.size());
        ui.painter()
            .rect_filled(label.expand(6.0), 4.0, Color32::from_black_alpha(204));
        ui.painter().galley(label.min, text, text_ink());
        true
    }

    fn clear_ready_delete_frame(&mut self) {
        let Some(viewer) = self
            .viewer
            .as_ref()
            .filter(|viewer| viewer.delete_frame.is_some())
        else {
            return;
        };
        let index = viewer.sequence[viewer.position];
        let ready = if self.photos[index].video {
            !self.enabled(Feature::VideoPlayback)
                || self.video_player.as_ref().is_some_and(|(current, player)| {
                    *current == index && (player.texture.is_some() || player.done())
                })
        } else {
            self.full.contains_key(&index) || self.thumbs.get(&index).is_some_and(Option::is_some)
        };
        if ready && let Some(viewer) = &mut self.viewer {
            viewer.delete_frame = None;
        }
    }
}

impl eframe::App for Browser {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    #[cfg(windows)]
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        #[cfg(feature = "qa")]
        if let Some(probe) = &mut self.probe {
            probe.scroll_input(input);
        }
        #[cfg(feature = "qa")]
        if let Some(event) = self
            .probe
            .as_mut()
            .and_then(|probe| probe.video_volume_input(ctx))
        {
            input.events.push(event);
        }
        #[cfg(feature = "qa")]
        if crate::qa::drag_feedback()
            && let Some(target) = ctx.data(|data| data.get_temp(crate::qa::drag_target()))
        {
            input.events.push(egui::Event::PointerMoved(target));
        }
        #[cfg(feature = "qa")]
        if crate::qa::chrome_menu() {
            let action = ctx.data_mut(|data| {
                let point =
                    data.get_temp::<egui::Pos2>(egui::Id::unique("verify-tools-position"))?;
                let action_id = egui::Id::unique("verify-tools-action");
                let action = data.get_temp::<u8>(action_id).unwrap_or(0);
                if action < 2 {
                    data.insert_temp(action_id, action + 1);
                    Some((point, action == 0))
                } else {
                    None
                }
            });
            if let Some((point, pressed)) = action {
                input.events.push(egui::Event::PointerMoved(point));
                input.events.push(egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                ctx.request_repaint();
            }
        }
        if self.uses_file_clipboard() {
            return;
        }
        input.events.retain_mut(|event| {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            if !modifiers.command || modifiers.alt || modifiers.shift {
                return true;
            }
            match key {
                Key::X => *event = egui::Event::Cut,
                Key::C => *event = egui::Event::Copy,
                Key::V => {
                    ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
                    return false;
                }
                _ => {}
            }
            true
        });
    }

    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if self
            .dock_save_at
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.persist();
        }
        self.thumbnail_refresh.update();
        if self
            .save_video_volume_at
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.save_video_volume_at = None;
            self.persist();
        }
        self.slideshow_window.update(ctx, frame);
        self.scan_updates(ctx);
        self.update_sort(ctx);
        #[cfg(windows)]
        {
            self.update_stream_deck(ctx);
            self.update_external_file_drag(ctx);
        }
        #[cfg(windows)]
        {
            self.update_review(ctx);
            self.update_review_projects(ctx);
        }
        #[cfg(all(windows, feature = "qa"))]
        {
            self.verify_review(ctx);
            self.verify_review_project(ctx);
            self.verify_photo_set(ctx);
        }
        #[cfg(windows)]
        self.update_live_slides(ctx);
        #[cfg(feature = "qa")]
        if self.probe.is_some()
            && crate::qa::original_pixels()
            && let Some(viewer) = &mut self.viewer
        {
            viewer.fit = FitMode::Pixels;
        }
        #[cfg(feature = "qa")]
        if self.probe.is_some()
            && crate::qa::rotated_surface()
            && let Some(viewer) = &mut self.viewer
        {
            viewer.quarter_turns = 1;
        }
        self.tree.update();
        #[cfg(feature = "qa")]
        if self.probe.is_some()
            && crate::qa::extra_files()
            && self.viewer.is_none()
            && self.preview.is_none()
            && self.changes.is_none()
            && let Some(position) = self.order.iter().position(|&index| {
                self.photos[index].extra == Some(crate::catalog::ExtraFile::Audio)
            })
        {
            self.metadata_panel.tab = info::Tab::Media;
            self.pick(position, egui::Modifiers::NONE);
        }
        #[cfg(feature = "qa")]
        if self.probe.is_some()
            && crate::qa::metadata()
            && self.viewer.is_none()
            && self.preview.is_none()
        {
            if let Some(position) = self.order.iter().position(|&index| self.photos[index].raw) {
                self.metadata_panel.tab = info::Tab::Exif;
                self.pick(position, egui::Modifiers::NONE);
            }
        }
        self.export_updates();
        self.duplicates_update();
        self.similar_updates(ctx);
        self.advanced_updates(ctx);
        #[cfg(windows)]
        self.intake_check_updates(ctx);
        #[cfg(windows)]
        self.sorting_rules_updates(ctx);
        self.metadata_editor_updates(ctx);
        self.update_xmp_sync(ctx);
        #[cfg(windows)]
        self.timestamp_editor_updates(ctx);
        #[cfg(windows)]
        self.archive_updates(ctx);
        #[cfg(feature = "qa")]
        self.verify_metadata_editor(ctx);
        #[cfg(feature = "qa")]
        self.verify_file_comments(ctx);
        #[cfg(feature = "qa")]
        self.verify_xmp_sync(ctx);
        #[cfg(feature = "qa")]
        self.verify_generation_grouping(ctx);
        #[cfg(feature = "qa")]
        if self.probe.is_some()
            && crate::qa::generation()
            && self.preview.is_none()
            && !self.order.is_empty()
        {
            self.metadata_panel.tab = info::Tab::Generation;
            self.pick(0, egui::Modifiers::NONE);
        }
        #[cfg(feature = "qa")]
        self.verify_advanced_search(ctx);
        #[cfg(all(feature = "qa", windows))]
        self.verify_intake_check(ctx);
        #[cfg(all(feature = "qa", windows))]
        self.verify_sorting_rules(ctx);
        #[cfg(feature = "qa")]
        self.verify_similar_search(ctx);
        #[cfg(feature = "qa")]
        self.verify_duplicate_details(ctx);
        #[cfg(feature = "qa")]
        self.verify_comparison(ctx);
        #[cfg(feature = "qa")]
        self.verify_category_management();
        #[cfg(feature = "qa")]
        self.verify_album(ctx);
        #[cfg(feature = "qa")]
        self.verify_smart_album(ctx);
        #[cfg(feature = "qa")]
        self.verify_catalog(ctx);
        #[cfg(windows)]
        {
            self.file_actions_update(ctx);
            self.update_reserved_moves(ctx);
            #[cfg(feature = "qa")]
            {
                self.verify_reserved_moves(ctx);
                self.verify_quarantine_history(ctx);
            }
        }
        #[cfg(windows)]
        self.text_search_updates(ctx);
        #[cfg(all(windows, feature = "qa"))]
        self.verify_text_search(ctx);
        #[cfg(feature = "qa")]
        if self.probe.is_some()
            && (crate::qa::selection()
                || crate::qa::histogram()
                || crate::qa::basic_properties().is_some())
            && self.viewer.is_none()
            && self.selected.is_empty()
            && !self.order.is_empty()
        {
            self.pick(0, egui::Modifiers::NONE);
        }
        self.flush_marks(ctx);
        self.update_original_pixels(ctx);
        let show_details = self.viewer.is_none()
            && self.comparison.is_none()
            && self.effective_mode().is_some_and(ViewMode::is_details);
        self.detail_columns.poll();
        if let Some(pool) = &self.detail_decode {
            if !show_details {
                pool.prioritize([]);
            }
            for _ in 0..24 {
                let Some(result) = pool.next() else {
                    break;
                };
                if result.key.folder == self.folder_ticket {
                    self.detail_info.insert(result.key.index, result.properties);
                }
                ctx.request_repaint();
            }
        }
        let thumb_uploads = if self.thumbs.len() < 32 { 16 } else { 8 };
        self.folder_covers.poll(ctx, self.folder_ticket);
        for _ in 0..thumb_uploads {
            let Some(result) = self
                .grid_decode
                .next()
                .or_else(|| self.hdr_thumbs.as_ref()?.next())
            else {
                break;
            };
            if result.key.folder == self.folder_ticket {
                self.photo_rows.forget_aspect(result.key.index);
                load_texture(ctx, &mut self.thumbs, "thumb", result);
            }
            ctx.request_repaint();
        }
        if let Some(result) = self.video_thumbs.next() {
            if result.key.folder == self.folder_ticket
                && self.enabled(Feature::VideoThumbs)
                && self.enabled(Feature::VideoFiles)
            {
                self.photo_rows.forget_aspect(result.key.index);
                load_texture(ctx, &mut self.thumbs, "video-thumb", result);
            }
            ctx.request_repaint();
        }
        if let Some(result) = self.raw_thumbs.next() {
            if result.key.folder == self.folder_ticket
                && self.enabled(Feature::RawFiles)
                && self.enabled(Feature::RawThumbnails)
            {
                self.photo_rows.forget_aspect(result.key.index);
                load_texture(ctx, &mut self.thumbs, "raw-thumb", result);
            }
            ctx.request_repaint();
        }
        if let Some(result) = self.large_thumb_decode.as_ref().and_then(Pool::next)
            && result.key.folder == self.folder_ticket
            && self.enabled(Feature::LargeThumbnails)
        {
            load_texture(ctx, &mut self.large_thumbs, "large-thumb", result);
            ctx.request_repaint();
        }
        while let Some(result) = self.view_decode.next().or_else(|| self.raw_view.next()) {
            if result.key.folder == self.folder_ticket
                && (self.viewer.is_some()
                    || self.comparison.is_some()
                    || self.preview == Some(result.key.index))
            {
                self.file_info.insert(result.key.index, result.file_bytes);
                if !result.info_only {
                    #[cfg(feature = "qa")]
                    if let Some(probe) = &mut self.probe
                        && result.pixels.is_some()
                        && self.viewer.as_ref().is_some_and(|viewer| {
                            viewer.slideshow_mode
                                && viewer.position == 0
                                && viewer.sequence.first() == Some(&result.key.index)
                        })
                    {
                        probe.first_slide_decoded(result.decode_times);
                    }
                    load_texture(ctx, &mut self.full, "photo", result);
                }
            }
            self.prioritize_view();
        }
        self.update_shortcuts(ctx);
        self.sync_video(ctx);
        self.slideshow_clock(ctx);
        self.sync_animation(ctx);
        #[cfg(windows)]
        self.update_document(ctx);
        self.sync_soundtrack();
        #[cfg(all(feature = "qa", windows))]
        self.verify_slide_delete(ctx);
        #[cfg(feature = "qa")]
        if self
            .probe
            .as_mut()
            .is_some_and(|probe| probe.leave_fullscreen(ctx))
        {
            self.close_viewer(ctx);
            self.prioritize_view();
        }
        #[cfg(feature = "qa")]
        if let Some(probe) = &mut self.probe {
            probe.thumbnail_cache = self.thumbnail_cache.metrics();
            if probe.update(ctx) {
                #[cfg(windows)]
                if crate::qa::text_search().is_some() {
                    self.verify_open_text_result();
                    return;
                }
                if crate::qa::video() && !crate::qa::video_slideshow() {
                    if let Some(position) = self
                        .order
                        .iter()
                        .position(|&index| self.photos[index].video)
                    {
                        self.open_photo(position);
                    }
                } else {
                    if crate::qa::metadata() {
                        self.selected.clear();
                    }
                    if crate::qa::selection() && self.order.len() >= 3 {
                        self.pick(0, egui::Modifiers::NONE);
                        self.pick(2, egui::Modifiers::COMMAND);
                    }
                    if crate::qa::window() {
                        self.start_slideshow_in(ctx, slides::StartMode::Fullscreen);
                    } else {
                        self.start_slideshow(ctx);
                    }
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        {
            self.gallery_drop_area = None;
        }
        appearance::sync(ui.ctx());
        self.keyboard_editing = false;
        if self.comparison.is_some() {
            self.comparison_ui(ui);
        } else if self.viewer.is_some() {
            self.viewer_ui(ui);
        } else if self.starting_viewer.is_some() {
            ui.centered_and_justified(|ui| {
                ui.spinner();
            });
        } else {
            self.toolbar(ui);
            ui.add_space(12.0);
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                egui::Frame::new()
                    .fill(tile_fill())
                    .inner_margin(egui::Margin::symmetric(18, 8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let mut count = format!("{} 件", self.order.len());
                            if !self.selected.is_empty() {
                                count.push_str(&format!("  ·  {} 件選択", self.selected.len()));
                            }
                            if self.changes.is_some() {
                                count.push_str("  ·  読み込み中");
                            }
                            ui.label(RichText::new(count).size(12.0).color(muted_text()));
                            if let Some(status) = self.thumbnail_refresh.status() {
                                ui.label(RichText::new(status).size(12.0).color(muted_text()));
                            }
                            if self.enabled(Feature::Selection)
                                && !self.selected.is_empty()
                                && ui
                                    .small_button("選択解除")
                                    .on_hover_text(
                                        self.shortcut_hint(crate::shortcuts::Action::Close),
                                    )
                                    .clicked()
                            {
                                self.clear_selection();
                            }
                            if self.list_skipped > 0 {
                                ui.label(format!("読み込めない項目 {} 件", self.list_skipped));
                            }
                            if self.slideshow_no_items {
                                ui.label("再生対象の写真・動画がありません");
                            }
                            if let Some(error) = &self.save_error {
                                ui.label(
                                    RichText::new(format!("設定の保存に失敗しました: {error}"))
                                        .color(accent_color()),
                                );
                            } else if let Some(error) = &self.catalog_error {
                                ui.label(RichText::new(error).color(accent_color()));
                            }
                            if let Some(problem) = &self.problem
                                && (!self.order.is_empty() || self.folder_count() > 0)
                            {
                                ui.add(
                                    egui::Label::new(RichText::new(problem).color(accent_color()))
                                        .truncate(),
                                )
                                .on_hover_text(problem);
                            }
                        });
                    });
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    self.browser_panels(ui);
                });
            });
            self.preferences(ui.ctx());
            self.detail_column_editor(ui.ctx());
            self.export_window(ui.ctx());
            self.duplicates_window(ui.ctx());
            self.duplicate_details_ui(ui.ctx());
            self.similar_ui(ui.ctx());
            self.advanced_ui(ui.ctx());
            self.metadata_editor_ui(ui.ctx());
            self.xmp_sync_ui(ui.ctx());
            self.generation_groups_ui(ui.ctx());
            self.file_lists_ui(ui.ctx());
            self.category_manager_ui(ui.ctx());
            self.album_editor_ui(ui.ctx());
            self.smart_album_editor_ui(ui.ctx());
            #[cfg(windows)]
            self.batch_rename_ui(ui.ctx());
            #[cfg(windows)]
            self.media_import_ui(ui.ctx());
            #[cfg(windows)]
            self.intake_check_ui(ui.ctx());
            #[cfg(windows)]
            self.sorting_rules_ui(ui.ctx());
            #[cfg(windows)]
            self.timestamp_editor_ui(ui.ctx());
            #[cfg(windows)]
            self.archive_ui(ui.ctx());
            #[cfg(windows)]
            self.batch_convert_ui(ui.ctx());
            #[cfg(windows)]
            self.contact_sheet_ui(ui.ctx());
            #[cfg(windows)]
            self.document_creator_ui(ui.ctx());
            #[cfg(windows)]
            self.video_frame_dialog(ui.ctx());
            #[cfg(windows)]
            self.text_search_ui(ui.ctx());
        }
        #[cfg(windows)]
        self.printing_ui(ui.ctx());
        #[cfg(windows)]
        self.direct_delete_feedback(ui.ctx());
        #[cfg(windows)]
        {
            self.photo_set_ui(ui.ctx());
            if self.viewer.is_none() && self.comparison.is_none()
                || self.photo_set_file_actions_visible()
            {
                self.file_actions_ui(ui.ctx());
            }
            self.review_preparation_ui(ui.ctx());
            self.review_projects_ui(ui.ctx());
            self.reserved_moves_ui(ui.ctx());
        }
        self.editor_ui(ui.ctx());
        #[cfg(windows)]
        self.embedded_preview_ui(ui.ctx());
        #[cfg(windows)]
        self.jpeg_transform_ui(ui.ctx());
        self.help_ui(ui.ctx());
        #[cfg(windows)]
        self.delete_confirmation_ui(ui.ctx());
        #[cfg(windows)]
        {
            #[cfg(feature = "qa")]
            if crate::qa::drag_feedback()
                && !egui::DragAndDrop::has_any_payload(ui.ctx())
                && self.order.len() >= 3
                && let Some(index) = self
                    .order
                    .iter()
                    .take(3)
                    .copied()
                    .find(|index| self.thumbs.get(index).is_some_and(Option::is_some))
            {
                self.selected.extend(self.order.iter().take(3).copied());
                self.start_file_drag(index, ui.ctx());
                ui.ctx().request_repaint();
            }
            let _painted = self.paint_file_drag(ui.ctx());
            #[cfg(feature = "qa")]
            if _painted
                && crate::qa::drag_feedback()
                && let Some(target) = ui
                    .ctx()
                    .data(|data| data.get_temp::<egui::Pos2>(crate::qa::drag_target()))
                && ui
                    .input(|input| input.pointer.latest_pos())
                    .is_some_and(|point| point.distance(target) < 2.0)
                && let Some(probe) = &mut self.probe
            {
                probe.capture_stable_surface(ui.ctx(), "drag-feedback.png");
            }
        }
        self.keymap_ui(ui.ctx());
        #[cfg(feature = "qa")]
        if crate::qa::keymap()
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ui.ctx(), "shortcuts.png");
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.save_startup_session();
        #[cfg(windows)]
        self.review_projects.finish(
            self.viewer
                .as_ref()
                .and_then(|viewer| viewer.sequence.get(viewer.position).copied()),
        );
        if self.save_video_volume_at.take().is_some() || self.dock_save_at.take().is_some() {
            let _ = self.settings.save(self.state.as_deref());
        }
        if self.write_marks_at.is_some() {
            let _ = self.save_library();
        }
    }
}

fn load_texture(ctx: &Context, cache: &mut Images, label: &str, result: Rendered) {
    let texture = result.pixels.map(|data| {
        let size = [data.width() as usize, data.height() as usize];
        ctx.load_texture(
            format!("{label}:{}:{}", result.key.folder, result.key.index),
            egui::ColorImage::from_rgba_unmultiplied(size, data.as_raw()),
            egui::TextureOptions::LINEAR,
        )
    });
    cache.insert(result.key.index, texture);
}

fn draw_photo(ui: &Ui, area: Rect, texture: &TextureHandle) -> Rect {
    let image = texture.size_vec2();
    let scale = (area.width() / image.x).min(area.height() / image.y);
    let rect = Rect::from_center_size(area.center(), image * scale);
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    rect
}

#[cfg(windows)]
fn load_fonts(ctx: &Context) {
    if let Some(windows) = std::env::var_os("WINDIR") {
        let font = PathBuf::from(windows).join("Fonts").join("meiryo.ttc");
        if let Ok(data) = std::fs::read(font) {
            let mut fonts = egui::FontDefinitions::default();
            let name = "meiryo".to_owned();
            fonts
                .font_data
                .insert(name.clone(), Arc::new(egui::FontData::from_owned(data)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push(name.clone());
            }
            ctx.set_fonts(fonts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "qa")]
    #[test]
    fn folder_switches_reuse_the_same_thumbnails_in_the_browser() {
        let ctx = Context::default();
        let fixture = tempfile::tempdir().unwrap();
        let folders = [fixture.path().join("旅行"), fixture.path().join("仕事")];
        for (folder, color) in folders.iter().zip([[230, 80, 40], [30, 110, 235]]) {
            std::fs::create_dir(folder).unwrap();
            for name in ["写真 01.png", "写真 02.png", "写真 03.png"] {
                image::RgbImage::from_pixel(100, 80, image::Rgb(color))
                    .save(folder.join(name))
                    .unwrap();
            }
        }
        let state = fixture.path().join("profile");
        let mut settings = Settings::default();
        settings.set(Feature::DiskCache, false);
        settings.set(Feature::RecentThumbnailCache, true);
        settings.save(Some(&state)).unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(state));
        let render_folder = |app: &mut Browser, folder: &Path| {
            app.open(folder.to_owned(), &ctx);
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.changes.is_some() && Instant::now() < deadline {
                app.scan_updates(&ctx);
                std::thread::yield_now();
            }
            assert_eq!(app.order.len(), 3);
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 620.0))),
                    ..Default::default()
                },
                |ui| app.browser_panels(ui),
            );
            while app.thumbs.len() < 3 && Instant::now() < deadline {
                if let Some(result) = app.grid_decode.next() {
                    assert_eq!(result.key.folder, app.folder_ticket);
                    load_texture(&ctx, &mut app.thumbs, "folder-revisit", result);
                } else {
                    std::thread::yield_now();
                }
            }
            assert!(
                app.order
                    .iter()
                    .all(|index| app.thumbs.get(index).is_some_and(Option::is_some))
            );
            app.thumbnail_cache.metrics()
        };

        assert_eq!(render_folder(&mut app, &folders[0]).decoded, 3);
        assert_eq!(render_folder(&mut app, &folders[1]).decoded, 6);
        let revisited = render_folder(&mut app, &folders[0]);
        assert_eq!(revisited.decoded, 6);
        assert_eq!(revisited.memory, 3);
        assert_eq!(revisited.disk, 0);
    }

    #[test]
    fn remapped_viewer_buttons_and_wheels_share_navigation_and_restore_defaults_when_disabled() {
        use crate::viewer_mouse::{ClickAction, WheelAction};
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("画像");
        let state = root.path().join("state");
        std::fs::create_dir(&folder).unwrap();
        for name in ["1.png", "2.png", "3.png"] {
            image::RgbaImage::new(12, 8)
                .save(folder.join(name))
                .unwrap();
        }
        let mut settings = Settings::default();
        settings.viewer_mouse.wheel = WheelAction::Zoom;
        settings.viewer_mouse.ctrl_wheel = WheelAction::BrowseReversed;
        settings.viewer_mouse.middle = ClickAction::Previous;
        settings.viewer_mouse.forward_button = ClickAction::Close;
        settings.viewer_mouse.double_click = ClickAction::ToggleFit;
        settings.save(Some(&state)).unwrap();
        let mut app = Browser::with_state(&ctx, Some(folder), Some(state));
        let until = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < until {
            app.scan_updates(&ctx);
            std::thread::yield_now();
        }
        assert_eq!(app.order.len(), 3);
        app.open_photo(0);
        let point = pos2(280.0, 260.0);
        let mut time = 0.0;
        let mut frame = |app: &mut Browser, event| {
            time += 0.075;
            let mut events = vec![egui::Event::PointerMoved(point)];
            events.extend(event);
            let _ = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(680.0, 500.0))),
                    events,
                    ..Default::default()
                },
                |ui| app.viewer_ui(ui),
            );
        };
        let wheel = |delta, modifiers| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, delta),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers,
        };
        let button = |button, pressed| egui::Event::PointerButton {
            pos: point,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut app, None);
        frame(&mut app, Some(wheel(1.0, egui::Modifiers::NONE)));
        assert!(app.viewer.as_ref().unwrap().zoom > 1.0);
        frame(&mut app, Some(wheel(1.0, egui::Modifiers::CTRL)));
        assert_eq!(app.viewer.as_ref().unwrap().position, 1);
        for pressed in [true, false] {
            frame(&mut app, Some(button(egui::PointerButton::Middle, pressed)));
        }
        assert_eq!(app.viewer.as_ref().unwrap().position, 0);
        for pressed in [true, false, true, false] {
            frame(
                &mut app,
                Some(button(egui::PointerButton::Primary, pressed)),
            );
        }
        assert!(app.viewer.as_ref().unwrap().fit == FitMode::Pixels);
        for pressed in [true, false] {
            frame(&mut app, Some(button(egui::PointerButton::Extra2, pressed)));
        }
        assert!(app.viewer.is_none());
        app.settings.set(Feature::ViewerMouseBindings, false);
        app.open_photo(0);
        frame(&mut app, None);
        frame(&mut app, Some(wheel(-1.0, egui::Modifiers::NONE)));
        assert_eq!(app.viewer.as_ref().unwrap().position, 1);
        assert_eq!(app.viewer.as_ref().unwrap().zoom, 1.0);
    }

    #[test]
    fn format_presets_survive_restarts_and_leave_external_viewer_siblings_available() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("media");
        let state = root.path().join("state");
        std::fs::create_dir_all(folder.join("still visible")).unwrap();
        let png = folder.join("一番.png");
        std::fs::write(&png, b"scan fixture").unwrap();
        std::fs::write(folder.join("二番.JPG"), b"scan fixture").unwrap();
        std::fs::write(folder.join("三番.mp4"), b"scan fixture").unwrap();
        let settle = |app: &mut Browser| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.changes.is_some() && Instant::now() < deadline {
                app.scan_updates(&ctx);
                std::thread::yield_now();
            }
            assert!(app.changes.is_none());
        };
        let mut app = Browser::with_state(&ctx, Some(folder.clone()), Some(state.clone()));
        settle(&mut app);
        let item = app
            .order
            .iter()
            .find(|&&index| app.photos[index].path.as_ref() == png)
            .copied()
            .unwrap();
        app.pick(item, egui::Modifiers::NONE);
        app.settings.controls.format_presets.insert(
            "JPEG用".into(),
            crate::catalog::related_extensions(".JPG, jpg, JPEG"),
        );
        app.settings.controls.active_format = Some("JPEG用".into());
        app.apply_format_preset();
        assert_eq!(app.order.len(), 1);
        assert!(app.photos[app.order[0]].name.ends_with(".JPG"));
        assert_eq!(app.subfolders.len(), 1);
        assert!(app.selected.is_empty());
        app.update_features(&ctx, &[(Feature::FormatPresets, false)]);
        assert_eq!(app.order.len(), 3);
        app.update_features(&ctx, &[(Feature::FormatPresets, true)]);
        assert_eq!(app.order.len(), 1);
        drop(app);

        let mut app = Browser::with_state(&ctx, Some(png), Some(state));
        settle(&mut app);
        assert!(app.minimal_viewer);
        assert_eq!(app.viewer.as_ref().unwrap().sequence.len(), 3);
        app.close_viewer(&ctx);
        assert_eq!(app.order.len(), 1);
        assert!(app.photos[app.order[0]].name.ends_with(".JPG"));
    }

    #[test]
    fn dropped_folder_and_image_use_the_normal_browser_and_viewer() {
        #[derive(Debug)]
        struct ExplorerDrop(PathBuf);

        impl egui::DroppedFile for ExplorerDrop {
            fn path(&self) -> &Path {
                &self.0
            }

            fn bytes(&self) -> Result<Vec<u8>, String> {
                panic!("opening a drop must use its path without reading bytes on the UI thread");
            }
        }

        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("写真 フォルダ");
        let other_folder = root.path().join("別のフォルダ");
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(&other_folder).unwrap();
        let dropped = folder.join("写真 2.png");
        for path in [folder.join("写真 1.png"), dropped.clone()] {
            image::RgbaImage::new(12, 8).save(path).unwrap();
        }
        let mut app = Browser::with_state(&ctx, None, Some(root.path().join("state")));
        let drop_items = |app: &mut Browser, paths: &[&Path]| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    dropped_files: paths
                        .iter()
                        .map(|path| {
                            Arc::new(ExplorerDrop(path.to_path_buf())) as egui::DroppedFileHandle
                        })
                        .collect(),
                    ..Default::default()
                },
                |ui| app.update_shortcuts(ui.ctx()),
            );
            let until = Instant::now() + Duration::from_secs(5);
            while app.changes.is_some() && Instant::now() < until {
                app.scan_updates(&ctx);
                std::thread::yield_now();
            }
            assert!(app.changes.is_none());
        };

        drop_items(&mut app, &[&folder]);
        assert_eq!(app.folder.as_deref(), Some(folder.as_path()));
        assert_eq!(app.order.len(), 2);
        assert!(app.viewer.is_none());

        drop_items(&mut app, &[&dropped, &other_folder]);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.sequence.len(), 2);
        assert_eq!(
            app.photos[viewer.sequence[viewer.position]].path.as_ref(),
            dropped
        );
        assert!(!app.minimal_viewer);

        app.settings.set(Feature::Drop, false);
        drop_items(&mut app, &[&other_folder]);
        assert!(app.viewer.is_some());
        app.settings.set(Feature::Drop, true);
        drop_items(&mut app, &[&other_folder]);
        assert_eq!(app.folder.as_deref(), Some(other_folder.as_path()));
        assert!(app.viewer.is_none());
    }

    #[test]
    fn recent_files_reopen_in_the_normal_viewer_and_locations_persist() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("写真");
        let second = root.path().join("別の場所");
        let state = root.path().join("state");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let remembered = first.join("見直したい写真.png");
        let other = first.join("別の写真.png");
        for path in [&remembered, &other] {
            image::RgbaImage::new(12, 8).save(path).unwrap();
        }
        let settle = |app: &mut Browser| {
            let until = Instant::now() + Duration::from_secs(5);
            while app.changes.is_some() && Instant::now() < until {
                app.scan_updates(&ctx);
                std::thread::yield_now();
            }
            assert!(app.changes.is_none());
        };
        let mut first_app = Browser::with_state(&ctx, Some(first.clone()), Some(state.clone()));
        settle(&mut first_app);
        let item = first_app
            .order
            .iter()
            .position(|&index| first_app.photos[index].path.as_ref() == remembered)
            .unwrap();
        first_app.open_photo(item);
        first_app.close_viewer(&ctx);
        first_app.settings.set(Feature::RecentFiles, false);
        first_app.open_photo(1 - item);
        assert_eq!(first_app.settings.recent_files, [remembered.clone()]);
        drop(first_app);

        let mut app = Browser::with_state(&ctx, Some(second.clone()), Some(state.clone()));
        settle(&mut app);
        assert_eq!(
            app.settings.address_history,
            [second.clone(), first.clone()]
        );
        app.filter = "絞り込みに一致しない".into();
        app.filter_key.clone_from(&app.filter);
        app.open_recent_file(remembered.clone(), &ctx);
        settle(&mut app);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(
            app.photos[viewer.sequence[viewer.position]].path.as_ref(),
            remembered
        );
        assert!(!app.minimal_viewer);
        assert_eq!(app.settings.address_history, [first, second]);
        assert_eq!(Settings::load(Some(&state)).recent_files, [remembered]);
    }

    #[test]
    fn thumbnail_detail_rows_select_and_open_media_with_independent_feature_switches() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("media");
        std::fs::create_dir(&folder).unwrap();
        for name in ["01.png", "02.png", "03.png"] {
            image::RgbaImage::new(16, 12)
                .save(folder.join(name))
                .unwrap();
        }
        let mut app = Browser::with_state(&ctx, Some(folder), Some(temp.path().join("state")));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < deadline {
            app.scan_updates(&ctx);
            std::thread::yield_now();
        }
        assert_eq!(app.order.len(), 3);
        app.settings.mode = ViewMode::ThumbnailDetails;
        app.settings.set(Feature::ThumbnailDetails, false);
        assert!(app.effective_mode() == Some(ViewMode::Details));
        app.settings.set(Feature::ThumbnailDetails, true);
        app.settings.set(Feature::Details, false);
        app.settings.set(Feature::Thumbnails, false);
        assert!(app.effective_mode() == Some(ViewMode::ThumbnailDetails));

        let frame = |app: &mut Browser, mut events: Vec<egui::Event>, time, modifiers| {
            let mut geometry = (egui::Pos2::ZERO, 0.0);
            events.insert(0, egui::Event::ModifiersChanged(modifiers));
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    geometry = (ui.next_widget_position(), ui.spacing().item_spacing.y);
                    app.details_list(ui, true);
                },
            );
            geometry
        };
        let (origin, gap) = frame(&mut app, vec![], 0.0, egui::Modifiers::NONE);
        let first = origin + vec2(24.0, 24.0 + gap + 41.0);
        let second = first + vec2(420.0, 82.0 + gap);
        let click = |app: &mut Browser, pos, time, modifiers| {
            for (pressed, delta) in [(true, 0.0), (false, 0.020)] {
                frame(
                    app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers,
                        },
                    ],
                    time + delta,
                    modifiers,
                );
            }
        };
        click(&mut app, first, 0.1, egui::Modifiers::NONE);
        assert_eq!(app.selected, [app.order[0]].into());
        click(&mut app, second, 0.5, egui::Modifiers::COMMAND);
        assert_eq!(app.selected, [app.order[0], app.order[1]].into());
        click(&mut app, second, 1.0, egui::Modifiers::NONE);
        click(&mut app, second, 1.1, egui::Modifiers::NONE);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.sequence[viewer.position], app.order[1]);
    }

    #[test]
    fn auxiliary_files_can_be_selected_but_stay_out_of_every_viewer_sequence() {
        use crate::catalog::ExtraFile;
        let ctx = Context::default();
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder).unwrap();
        for file in ["A.jpg", "A.JPG.XMP", "A.DOP", "B.png", "C.wav", "extra.txt"] {
            std::fs::write(folder.join(file), b"fixture").unwrap();
        }
        let wait = |app: &mut Browser| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.changes.is_some() && Instant::now() < deadline {
                app.scan_updates(&ctx);
                std::thread::yield_now();
            }
            assert!(app.changes.is_none(), "folder scan did not finish");
        };
        let mut app = Browser::with_state(&ctx, Some(folder.clone()), Some(state));
        wait(&mut app);
        assert_eq!(app.order.len(), 2);
        app.update_features(
            &ctx,
            &[
                (Feature::SidecarEntries, true),
                (Feature::AudioEntries, true),
            ],
        );
        wait(&mut app);
        assert_eq!(app.order.len(), 5);
        assert_eq!(
            app.photos
                .iter()
                .filter(|photo| photo.extra == Some(ExtraFile::Sidecar))
                .count(),
            2
        );
        let audio = app
            .order
            .iter()
            .position(|&index| app.photos[index].extra == Some(ExtraFile::Audio))
            .unwrap();
        app.open_photo(audio);
        assert!(app.viewer.is_none());
        assert_eq!(app.selected_paths(), [folder.join("C.wav")]);
        app.settings.slideshow_scope = SlideshowScope::All;
        app.start_slideshow(&ctx);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.sequence.len(), 2);
        assert!(
            viewer
                .sequence
                .iter()
                .all(|&index| app.photos[index].is_visual())
        );
        app.close_viewer(&ctx);
        let photo = app
            .order
            .iter()
            .position(|&index| app.photos[index].name == "A.jpg")
            .unwrap();
        app.open_photo(photo);
        assert_eq!(app.viewer.as_ref().unwrap().sequence.len(), 2);
        app.close_viewer(&ctx);
        app.pick(audio, egui::Modifiers::NONE);
        app.update_features(
            &ctx,
            &[(Feature::AudioEntries, false), (Feature::ImageFiles, false)],
        );
        assert!(app.selected.is_empty());
        assert!(!app.order.is_empty());
        assert!(
            app.order
                .iter()
                .all(|&index| app.photos[index].extra == Some(ExtraFile::Sidecar))
        );
    }

    #[test]
    fn hdr_formats_join_the_gallery_and_slideshow_and_can_be_hid_independently() {
        let ctx = Context::default();
        let work = tempfile::tempdir().unwrap();
        let folder = work.path().join("images");
        let state = work.path().join("state");
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(&state).unwrap();
        for name in ["photo.jpg", "scene.EXR", "lighting.hdr"] {
            std::fs::write(folder.join(name), b"scan fixture").unwrap();
        }
        let mut app = Browser::with_state(&ctx, Some(folder.clone()), Some(state.clone()));
        let settle = |app: &mut Browser| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.changes.is_some() && Instant::now() < deadline {
                app.scan_updates(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.changes.is_none());
        };
        let listed = |app: &Browser| -> BTreeSet<String> {
            app.order
                .iter()
                .map(|&index| app.photos[index].name.clone())
                .collect()
        };
        settle(&mut app);
        assert_eq!(
            listed(&app),
            ["lighting.hdr", "photo.jpg", "scene.EXR"]
                .map(str::to_owned)
                .into()
        );
        app.start_slideshow(&ctx);
        assert_eq!(app.viewer.as_ref().unwrap().sequence.len(), 3);
        app.close_viewer(&ctx);
        app.update_features(&ctx, &[(Feature::OpenExrFiles, false)]);
        assert_eq!(
            listed(&app),
            ["lighting.hdr", "photo.jpg"].map(str::to_owned).into()
        );
        app.update_features(
            &ctx,
            &[
                (Feature::OpenExrFiles, true),
                (Feature::RadianceHdrFiles, false),
            ],
        );
        assert_eq!(
            listed(&app),
            ["photo.jpg", "scene.EXR"].map(str::to_owned).into()
        );

        let mut launched = Browser::with_state(&ctx, Some(folder.join("scene.EXR")), Some(state));
        settle(&mut launched);
        let viewer = launched.viewer.as_ref().unwrap();
        let active = viewer.sequence[viewer.position];
        assert_eq!(launched.photos[active].name, "scene.EXR");
        assert_eq!(viewer.sequence.len(), 2);
    }

    #[test]
    fn file_launch_lists_siblings_and_applies_the_wheel_zoom_carry_modes() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("media");
        let child = folder.join("子フォルダ");
        std::fs::create_dir_all(&child).unwrap();
        for name in ["01.png", "02.png", "03.mp4"] {
            std::fs::write(folder.join(name), b"test fixture").unwrap();
        }
        std::fs::write(child.join("04.png"), b"test fixture").unwrap();
        let mut app = Browser::with_state(
            &ctx,
            Some(folder.join("02.png")),
            Some(temp.path().join("state")),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < deadline {
            app.scan_updates(&ctx);
            std::thread::yield_now();
        }
        assert!(app.changes.is_none());
        assert!(app.minimal_viewer);
        assert_eq!(app.subfolders[0].path, child);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.sequence.len(), 3);
        assert_eq!(app.photos[viewer.sequence[viewer.position]].name, "02.png");

        let wheel = |app: &mut Browser, amount, ctrl| {
            let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
            let still = app.current_video_index().is_none();
            let _ = ctx.run_ui(
                egui::RawInput {
                    events: vec![
                        egui::Event::PointerMoved(pos2(600.0, 300.0)),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Line,
                            delta: vec2(0.0, amount),
                            phase: egui::TouchPhase::Move,
                            source: egui::MouseWheelSource::Unknown,
                            modifiers: egui::Modifiers {
                                ctrl,
                                ..Default::default()
                            },
                        },
                    ],
                    ..Default::default()
                },
                |ui| app.viewer_wheel(ui, area, still),
            );
        };
        wheel(&mut app, 1.0, true);
        let zoom = app.viewer.as_ref().unwrap().zoom;
        assert!(zoom > 1.0);
        assert_eq!(app.viewer.as_ref().unwrap().position, 1);
        app.settings.zoom_carry = ZoomCarry::ScaleAndPosition;
        let pan = app.viewer.as_ref().unwrap().pan;
        assert_ne!(pan, Vec2::ZERO);
        wheel(&mut app, -1.0, false);
        assert!(app.current_video_index().is_some());
        assert_eq!(app.viewer.as_ref().unwrap().pan, pan);
        app.settings.zoom_carry = ZoomCarry::Scale;
        wheel(&mut app, 1.0, false);
        assert_eq!(app.viewer.as_ref().unwrap().zoom, zoom);
        assert_eq!(app.viewer.as_ref().unwrap().pan, Vec2::ZERO);
        app.settings.zoom_carry = ZoomCarry::Fit;
        wheel(&mut app, 1.0, false);
        assert_eq!(app.viewer.as_ref().unwrap().zoom, 1.0);
        assert_eq!(app.viewer.as_ref().unwrap().position, 0);
        app.settings.zoom_step = ZoomStep::Fixed;
        wheel(&mut app, 1.0, true);
        wheel(&mut app, 1.0, true);
        assert!((app.viewer.as_ref().unwrap().zoom - 1.4).abs() < 0.001);
        app.settings.set(Feature::ZoomStep, false);
        wheel(&mut app, 1.0, true);
        assert!((app.viewer.as_ref().unwrap().zoom - 1.68).abs() < 0.001);
    }

    #[test]
    fn chosen_startup_and_catalog_paths_are_relative_to_the_profile() {
        use crate::settings::{StartupFolder, StartupViewer};

        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("profile");
        let separate = profile.join("catalog");
        let media = profile.join("media");
        let image = media.join("写真.jpg");
        std::fs::create_dir_all(&media).unwrap();
        std::fs::write(&image, b"fixture").unwrap();

        let mut library = Library::default();
        library.define_category("保存先のテスト");
        library.save(Some(&separate)).unwrap();
        let settings = Settings {
            catalog_location: Some("catalog".into()),
            startup_folder: Some("media".into()),
            startup_location: StartupFolder::Fixed,
            startup_viewer: StartupViewer::Standard,
            ..Default::default()
        };
        settings.save(Some(&profile)).unwrap();

        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(profile.clone()));
        assert_eq!(app.folder.as_deref(), Some(media.as_path()));
        assert_eq!(app.catalog_state.as_deref(), Some(separate.as_path()));
        assert!(
            app.library
                .category_paths()
                .any(|name| name == "保存先のテスト")
        );
        app.library.define_category("別カタログに保存");
        app.save_library().unwrap();
        assert!(!profile.join("marks.json").exists());
        let persisted = Library::load_checked(Some(&separate)).unwrap();
        assert!(
            persisted
                .category_paths()
                .any(|name| name == "別カタログに保存")
        );

        let mut app = Browser::with_state(&ctx, Some(image), Some(profile.clone()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < deadline {
            app.scan_updates(&ctx);
            std::thread::yield_now();
        }
        assert!(app.viewer.is_some());
        assert!(!app.minimal_viewer);

        let broken = b"not a catalog";
        std::fs::write(separate.join("marks.json"), broken).unwrap();
        let app = Browser::with_state(&ctx, None, Some(profile));
        assert!(app.catalog_error.is_some());
        assert!(app.save_library().is_err());
        assert_eq!(std::fs::read(separate.join("marks.json")).unwrap(), broken);
    }

    #[test]
    fn reconnecting_a_missing_catalog_directory_does_not_overwrite_it() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("profile");
        let catalog = temp.path().join("offline-catalog");
        Settings {
            catalog_location: Some(catalog.clone()),
            ..Default::default()
        }
        .save(Some(&profile))
        .unwrap();
        let ctx = Context::default();
        let app = Browser::with_state(&ctx, None, Some(profile));
        assert!(app.catalog_error.is_some());

        let mut stored = Library::default();
        stored.define_category("後から接続したカタログ");
        stored.save(Some(&catalog)).unwrap();
        assert!(app.save_library().is_err());
        let stored = Library::load_checked(Some(&catalog)).unwrap();
        assert!(
            stored
                .category_paths()
                .any(|path| path == "後から接続したカタログ")
        );
    }

    #[test]
    fn smart_album_refreshes_saved_conditions_and_can_refine_by_color() {
        let ctx = Context::default();
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let state = root.join("state");
        let source = root.join("撮影");
        std::fs::create_dir(&source).unwrap();
        let first = source.join("冬_A.png");
        let second = source.join("冬_B.png");
        let ignored = source.join("夏.jpg");
        std::fs::write(&first, b"a").unwrap();
        std::fs::write(&ignored, b"c").unwrap();
        let mut library = Library::default();
        let name = "冬の候補";
        library.save_smart_album(
            None,
            name.into(),
            SmartRule {
                folder: source.clone(),
                filename: "冬".into(),
                ..SmartRule::default()
            },
        );
        library.update(
            &first,
            Marks {
                color: 1,
                ..Marks::default()
            },
        );
        library.save(Some(&state)).unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(state));
        app.load_smart_album(name, &ctx);
        let scan = |app: &mut Browser| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.changes.is_some() && Instant::now() < deadline {
                app.scan_updates(&ctx);
                std::thread::yield_now();
            }
            assert!(app.changes.is_none());
        };
        scan(&mut app);
        assert_eq!(app.order.len(), 1);
        std::fs::write(&second, b"b").unwrap();
        app.refresh(&ctx);
        scan(&mut app);
        assert_eq!(app.order.len(), 2);
        app.color_filter = Some(1);
        app.sort_and_filter();
        assert_eq!(app.order.len(), 1);
        assert_eq!(app.photos[app.order[0]].path.as_ref(), first.as_path());
    }

    #[test]
    fn albums_can_follow_navigation_and_remove_links_without_removing_files() {
        let ctx = Context::default();
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let state = root.join("state");
        let outside = root.join("撮影");
        std::fs::create_dir(&outside).unwrap();
        let first = outside.join("z.png");
        let second = root.join("a.png");
        std::fs::write(&first, b"a").unwrap();
        std::fs::write(&second, b"b").unwrap();
        let name = "案件/選定";
        let mut library = Library::default();
        assert!(library.create_album(name.into()));
        assert_eq!(
            library.add_to_album(name, vec![first.clone(), second.clone(), first.clone()]),
            2
        );
        library.save(Some(&state)).unwrap();
        let mut app = Browser::with_state(&ctx, Some(root.to_owned()), Some(state));
        app.open_album(name.into(), &ctx);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < deadline {
            app.scan_updates(&ctx);
            std::thread::yield_now();
        }
        assert!(app.changes.is_none());
        assert_eq!(app.active_album.as_deref(), Some(name));
        assert_eq!(
            app.order
                .iter()
                .map(|&index| app.photos[index].path.to_path_buf())
                .collect::<Vec<_>>(),
            [first.clone(), second]
        );
        assert_eq!(
            app.library
                .remove_from_album(name, std::slice::from_ref(&first)),
            1
        );
        assert!(first.exists());
        app.go_history(-1, &ctx);
        assert!(app.active_album.is_none());
        app.go_history(1, &ctx);
        assert_eq!(app.active_album.as_deref(), Some(name));
    }

    #[test]
    fn imported_list_preserves_file_order_and_main_navigation() {
        let ctx = Context::default();
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let left = root.join("第一フォルダ");
        let right = root.join("第二フォルダ");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let first = left.join("z 写真.jpg");
        let second = right.join("a 写真.jpg");
        std::fs::write(&first, b"a").unwrap();
        std::fs::write(&second, b"b").unwrap();
        let list = root.join("再生順.m3u8");
        std::fs::write(&list, "#EXTM3U\n第一フォルダ/z 写真.jpg\nmissing.jpg\n第二フォルダ/a 写真.jpg\n第一フォルダ/z 写真.jpg\n").unwrap();
        let mut app = Browser::with_state(&ctx, Some(list.clone()), Some(root.join("state")));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < deadline {
            app.scan_updates(&ctx);
            std::thread::yield_now();
        }
        assert!(app.changes.is_none());
        assert_eq!(app.list_skipped, 1);
        assert_eq!(
            app.order
                .iter()
                .map(|&index| app.photos[index].path.to_path_buf())
                .collect::<Vec<_>>(),
            [first, second]
        );
        app.settings.set(Feature::Fullscreen, false);
        app.settings.slideshow_order = SlideshowOrder::Listed;
        app.start_slideshow(&ctx);
        assert_eq!(app.viewer.as_ref().unwrap().sequence, app.order);
        app.open(left, &ctx);
        app.go_history(-1, &ctx);
        assert_eq!(app.list_path.as_deref(), Some(list.as_path()));
        app.settings.set(Feature::OpenFileList, false);
        app.refresh(&ctx);
        assert!(app.list_path.is_none());
        assert_eq!(app.folder.as_deref(), Some(root));
    }

    #[test]
    fn double_clicking_the_viewer_surface_returns_to_its_folder() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("写真");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("写真.png");
        image::RgbImage::new(10, 10).save(path).unwrap();
        let mut app =
            Browser::with_state(&ctx, Some(folder.clone()), Some(temp.path().join("state")));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.order.is_empty() && Instant::now() < deadline {
            app.scan_updates(&ctx);
            std::thread::sleep(Duration::from_millis(3));
        }
        assert_eq!(app.order.len(), 1);
        app.open_photo(0);
        assert!(app.viewer.is_some());
        let size = vec2(640.0, 480.0);
        let point = pos2(280.0, 240.0);
        let frame = |app: &mut Browser, when, events| {
            let input = egui::RawInput {
                time: Some(when),
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| app.viewer_ui(ui));
        };
        frame(&mut app, 0.0, vec![egui::Event::PointerMoved(point)]);
        for (time, pressed) in [(0.08, true), (0.10, false), (0.17, true), (0.19, false)] {
            frame(
                &mut app,
                time,
                vec![egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        assert!(app.viewer.is_none());
        assert_eq!(app.folder.as_deref(), Some(folder.as_path()));
        assert_eq!(app.order.len(), 1);
        app.start_slideshow(&ctx);
        assert!(app.viewer.as_ref().unwrap().slideshow_mode);
        frame(&mut app, 0.7, vec![egui::Event::PointerMoved(point)]);
        for (time, pressed) in [(0.78, true), (0.80, false), (0.87, true), (0.89, false)] {
            frame(
                &mut app,
                time,
                vec![egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        assert!(app.viewer.is_none());
        assert_eq!(app.folder.as_deref(), Some(folder.as_path()));
    }

    #[test]
    fn space_during_scan_starts_with_the_first_playable_photo_and_updates_the_unplayed_order() {
        for (order, expected) in [
            (SlideshowOrder::Listed, vec![1, 2, 4, 3]),
            (SlideshowOrder::Reverse, vec![1, 4, 2, 3]),
        ] {
            let ctx = Context::default();
            let fixture = tempfile::tempdir().unwrap();
            let mut app = Browser::with_state(&ctx, None, Some(fixture.path().join("state")));
            app.settings.slideshow_order = order;
            app.settings.video_slides = false;
            let (send, receive) = std::sync::mpsc::channel();
            app.changes = Some(receive);
            let photo = |name: &str, video| Photo {
                path: Arc::from(fixture.path().join(name)),
                name: name.into(),
                search_name: name.into(),
                video,
                raw: false,
                pdf: false,
                hdr: None,
                extra: None,
            };

            let _ = ctx.run_ui(
                egui::RawInput {
                    events: vec![egui::Event::Key {
                        key: Key::Space,
                        physical_key: Some(Key::Space),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    ..Default::default()
                },
                |ui| app.update_shortcuts(ui.ctx()),
            );
            assert!(app.waiting_slideshow.is_some());
            send.send(Change::Batch(vec![photo("00.mp4", true)]))
                .unwrap();
            app.scan_updates(&ctx);
            assert!(app.waiting_slideshow.is_some() && app.viewer.is_none());

            send.send(Change::Batch(vec![photo("z.png", false)]))
                .unwrap();
            app.scan_updates(&ctx);
            let viewer = app.viewer.as_ref().unwrap();
            assert!(viewer.playing && app.changes.is_some());
            assert_eq!(viewer.sequence, [1]);
            assert!(app.waiting_slideshow.is_none());

            send.send(Change::Batch(vec![
                photo("c.png", false),
                photo("b.png", false),
                photo("a.png", false),
            ]))
            .unwrap();
            app.scan_updates(&ctx);
            app.step(1, false);
            let shown = app.viewer.as_ref().unwrap().sequence[..2].to_vec();
            send.send(Change::Sorted(Orders {
                names: vec![0, 4, 3, 2, 1],
                #[cfg(feature = "qa")]
                elapsed: Duration::ZERO,
            }))
            .unwrap();
            app.scan_updates(&ctx);
            let viewer = app.viewer.as_ref().unwrap();
            assert_eq!(viewer.sequence[..2], shown);
            assert_eq!(viewer.sequence, expected);
            assert_eq!(viewer.position, 1);
            assert!(viewer.playing && !viewer.follows_scan);
        }
    }

    #[test]
    fn an_early_play_request_reports_no_eligible_items_after_scanning() {
        let ctx = Context::default();
        let fixture = tempfile::tempdir().unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(fixture.path().join("state")));
        let (send, receive) = std::sync::mpsc::channel();
        app.changes = Some(receive);
        app.start_slideshow(&ctx);
        assert!(app.waiting_slideshow.is_some() && !app.slideshow_no_items);
        send.send(Change::Sorted(Orders {
            names: vec![],
            #[cfg(feature = "qa")]
            elapsed: Duration::ZERO,
        }))
        .unwrap();
        app.scan_updates(&ctx);
        assert!(app.waiting_slideshow.is_none() && app.viewer.is_none());
        assert!(app.slideshow_no_items);
    }

    #[test]
    fn a_play_request_waiting_for_a_file_launch_is_applied_to_that_file() {
        let ctx = Context::default();
        let fixture = tempfile::tempdir().unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(fixture.path().join("state")));
        let path = fixture.path().join("写真.png");
        app.starting_viewer = Some(FileLaunch {
            path: path.clone(),
            minimal: true,
        });
        let (send, receive) = std::sync::mpsc::channel();
        app.changes = Some(receive);
        app.start_slideshow(&ctx);
        assert!(app.waiting_slideshow.is_some());
        send.send(Change::Batch(vec![Photo {
            path: Arc::from(path),
            name: "写真.png".into(),
            search_name: "写真.png".into(),
            video: false,
            raw: false,
            pdf: false,
            hdr: None,
            extra: None,
        }]))
        .unwrap();
        app.scan_updates(&ctx);
        let viewer = app.viewer.as_ref().unwrap();
        assert!(viewer.playing && viewer.slideshow_mode);
        assert_eq!(viewer.sequence, [0]);
        assert!(app.waiting_slideshow.is_none());
    }

    #[test]
    fn slideshow_keeps_the_played_random_prefix_and_respects_an_ineligible_selection() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(temp.path().to_owned()));
        let item = |name: &str, video| Photo {
            name: name.into(),
            search_name: name.into(),
            path: Arc::from(temp.path().join(name)),
            video,
            raw: false,
            pdf: false,
            hdr: None,
            extra: None,
        };
        app.photos.extend([
            item("a.png", false),
            item("b.png", false),
            item("c.png", false),
            item("movie.mp4", true),
        ]);
        app.order = vec![0, 1, 2, 3];
        app.selected.insert(3);
        app.start_slideshow(&ctx);
        assert!(app.viewer.is_none() && app.slideshow_no_items);
        app.selected.clear();
        app.settings.slideshow_order = SlideshowOrder::Random;
        app.settings.set(Feature::Fullscreen, false);
        let (send, receive) = std::sync::mpsc::channel();
        app.changes = Some(receive);
        app.start_slideshow(&ctx);
        app.step(1, false);
        let played = app.viewer.as_ref().unwrap().sequence[..2].to_vec();
        send.send(Change::Batch(vec![
            item("d.png", false),
            item("e.png", false),
        ]))
        .unwrap();
        app.scan_updates(&ctx);
        let viewer = app.viewer.as_ref().unwrap();
        assert_eq!(viewer.slideshow_order, SlideshowOrder::Random);
        assert_eq!(viewer.sequence[..2], played);
        assert_eq!(
            viewer.sequence.iter().copied().collect::<BTreeSet<_>>(),
            [0, 1, 2, 4, 5].into_iter().collect()
        );
        assert_eq!(viewer.sequence.len(), 5);
    }

    #[test]
    fn disabled_slideshow_blocks_entry_point_and_enabled_slideshow_uses_selection() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(temp.path().to_owned()));
        for name in ["一枚目.png", "二枚目.png"] {
            app.photos.push(Photo {
                name: name.to_owned(),
                search_name: name.to_owned(),
                path: Arc::from(temp.path().join(name)),
                video: false,
                raw: false,
                pdf: false,
                hdr: None,
                extra: None,
            });
        }
        app.order = vec![0, 1];
        app.settings.slideshow_order = SlideshowOrder::Listed;
        app.settings.set(Feature::Slideshow, false);
        app.start_slideshow(&ctx);
        assert!(app.viewer.is_none());
        app.settings.set(Feature::Slideshow, true);
        app.settings.set(Feature::Fullscreen, false);
        app.selected.insert(1);
        app.start_slideshow(&ctx);
        assert_eq!(app.viewer.as_ref().unwrap().sequence, [1]);
        app.close_viewer(&ctx);
        app.settings.slideshow_scope = SlideshowScope::All;
        app.start_slideshow(&ctx);
        assert_eq!(app.viewer.as_ref().unwrap().sequence, [0, 1]);
        assert_eq!(app.selected, BTreeSet::from([1]));
        app.close_viewer(&ctx);
        app.settings.set(Feature::SlideshowScope, false);
        app.start_slideshow(&ctx);
        assert_eq!(app.viewer.as_ref().unwrap().sequence, [1]);
    }

    #[test]
    fn closing_inspector_hides_it_and_can_be_reversed_after_restart() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let temp = tempfile::tempdir().unwrap();
        let mut app = Browser::with_state(&ctx, None, Some(temp.path().to_owned()));
        assert!(app.inspector_visible());
        let frame = |app: &mut Browser, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1180.0, 780.0))),
                    ..Default::default()
                },
                |ui| {
                    app.toolbar(ui);
                    app.browser_panels(ui);
                },
            )
        };
        let click = |output: egui::FullOutput, label: &str| {
            use egui::accesskit::{Action, ActionRequest, TreeId};
            let target_node = output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .iter()
                .find_map(|(id, node)| (node.label() == Some(label)).then_some(*id))
                .unwrap_or_else(|| panic!("missing UI control: {label}"));
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })]
        };
        let ready = frame(&mut app, vec![]);
        frame(&mut app, click(ready, "閉じる"));
        assert!(!app.inspector_visible());

        let mut reopened = Browser::with_state(&ctx, None, Some(temp.path().to_owned()));
        assert!(!reopened.inspector_visible());
        let ready = frame(&mut reopened, vec![]);
        frame(&mut reopened, click(ready, "表示"));
        let opened_menu = frame(&mut reopened, vec![]);
        frame(&mut reopened, click(opened_menu, "ファイル情報"));
        assert!(reopened.inspector_visible());
        assert!(!reopened.preview_visible());
    }
}
