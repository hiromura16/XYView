use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eframe::egui::{ColorImage, Context, ViewportCommand};

mod grid_timing;
pub use grid_timing::GridFrame;

pub fn enabled() -> bool {
    std::env::var_os("XYVIEW_VERIFY_DIR").is_some()
}

pub fn selection() -> bool {
    std::env::var_os("XYVIEW_VERIFY_SELECTION").is_some()
}

pub fn video() -> bool {
    std::env::var_os("XYVIEW_VERIFY_VIDEO").is_some()
}

pub fn video_slideshow() -> bool {
    std::env::var_os("XYVIEW_VERIFY_VIDEO_SLIDESHOW").is_some()
}

pub fn delete_slide() -> bool {
    std::env::var_os("XYVIEW_VERIFY_SLIDESHOW_DELETE").is_some()
}

pub fn window() -> bool {
    std::env::var_os("XYVIEW_VERIFY_WINDOW").is_some()
}

pub fn windowed() -> bool {
    std::env::var_os("XYVIEW_VERIFY_WINDOWED").is_some()
}

pub fn initial_maximized() -> bool {
    std::env::var_os("XYVIEW_VERIFY_INITIAL_MAXIMIZED").is_some()
}

pub fn initial_fullscreen() -> bool {
    std::env::var_os("XYVIEW_VERIFY_INITIAL_FULLSCREEN").is_some()
}

fn check_current_window() -> bool {
    windowed() || initial_maximized() || initial_fullscreen()
}

pub fn metadata() -> bool {
    std::env::var_os("XYVIEW_VERIFY_METADATA").is_some()
}

pub fn text_search() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_OCR").ok()
}

pub fn similar() -> bool {
    std::env::var_os("XYVIEW_VERIFY_SIMILAR").is_some()
}

pub fn histogram() -> bool {
    std::env::var_os("XYVIEW_VERIFY_HISTOGRAM").is_some()
}

pub fn basic_properties() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_BASIC_PROPERTIES").ok()
}

pub fn intake_check() -> Option<PathBuf> {
    std::env::var_os("XYVIEW_VERIFY_INTAKE_CHECK").map(PathBuf::from)
}

pub fn sorting_rules() -> bool {
    std::env::var_os("XYVIEW_VERIFY_SORTING_RULES").is_some()
}

pub fn extra_files() -> bool {
    std::env::var_os("XYVIEW_VERIFY_EXTRA_FILES").is_some()
}

pub fn reference_search() -> Option<PathBuf> {
    std::env::var_os("XYVIEW_VERIFY_REFERENCE_SEARCH").map(PathBuf::from)
}

pub fn duplicate_details() -> bool {
    std::env::var_os("XYVIEW_VERIFY_DUPLICATE_DETAILS").is_some()
}

pub fn details() -> bool {
    std::env::var_os("XYVIEW_VERIFY_DETAILS").is_some()
}

pub fn detail_tag() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_DETAIL_TAG").ok()
}

pub fn folder_covers() -> bool {
    std::env::var_os("XYVIEW_VERIFY_FOLDER_COVERS").is_some()
}

pub fn help_query() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_HELP").ok()
}

pub fn rotated_surface() -> bool {
    std::env::var_os("XYVIEW_VERIFY_ROTATION").is_some()
}

pub fn comparison() -> bool {
    std::env::var_os("XYVIEW_VERIFY_COMPARISON").is_some()
}

pub fn original_comparison() -> bool {
    std::env::var_os("XYVIEW_VERIFY_COMPARISON_ORIGINAL").is_some()
}

pub fn category_management() -> bool {
    std::env::var_os("XYVIEW_VERIFY_CATEGORIES").is_some()
}

pub fn album() -> bool {
    std::env::var_os("XYVIEW_VERIFY_ALBUM").is_some()
}

pub fn smart_album() -> bool {
    std::env::var_os("XYVIEW_VERIFY_SMART_ALBUM").is_some()
}

pub fn catalog() -> bool {
    std::env::var_os("XYVIEW_VERIFY_CATALOG").is_some()
}

pub fn catalog_scope() -> bool {
    std::env::var_os("XYVIEW_VERIFY_CATALOG").as_deref() == Some(std::ffi::OsStr::new("scope"))
}

pub fn catalog_performance() -> bool {
    std::env::var_os("XYVIEW_VERIFY_CATALOG").as_deref()
        == Some(std::ffi::OsStr::new("performance"))
}

pub fn repeated_catalog_metadata() -> bool {
    catalog_performance() && std::env::var_os("XYVIEW_VERIFY_CATALOG_REPEAT_METADATA").is_some()
}

pub fn advanced() -> bool {
    std::env::var_os("XYVIEW_VERIFY_ADVANCED").is_some()
}

pub fn metadata_editor() -> bool {
    std::env::var_os("XYVIEW_VERIFY_METADATA_EDITOR").is_some()
}

pub fn metadata_editor_mode() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_METADATA_EDITOR_MODE").ok()
}

pub fn embedded_preview() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_EMBEDDED_PREVIEW").ok()
}

#[cfg(windows)]
pub fn jpeg_transform() -> Option<PathBuf> {
    std::env::var_os("XYVIEW_VERIFY_JPEG_TRANSFORM").map(PathBuf::from)
}

fn verifies_jpeg_transform() -> bool {
    #[cfg(windows)]
    {
        jpeg_transform().is_some()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn file_comments() -> bool {
    std::env::var_os("XYVIEW_VERIFY_FILE_COMMENTS").is_some()
}

pub fn xmp_sync() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_XMP_SYNC").ok()
}

pub fn generation() -> bool {
    std::env::var_os("XYVIEW_VERIFY_GENERATION").is_some()
}

pub fn generation_grouping() -> bool {
    std::env::var_os("XYVIEW_VERIFY_GENERATION_GROUPING").is_some()
}

pub fn generation_comparison() -> bool {
    std::env::var_os("XYVIEW_VERIFY_GENERATION_COMPARISON").is_some()
}

pub fn original_pixels() -> bool {
    std::env::var_os("XYVIEW_VERIFY_ORIGINAL_PIXELS").is_some()
}

pub fn viewer_information() -> bool {
    std::env::var_os("XYVIEW_VERIFY_VIEWER_INFORMATION").is_some()
}

pub fn review() -> bool {
    std::env::var_os("XYVIEW_VERIFY_REVIEW").is_some()
}

pub fn review_project() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_REVIEW_PROJECT").ok()
}

pub fn reserved_moves() -> bool {
    std::env::var_os("XYVIEW_VERIFY_RESERVED_MOVES").is_some()
}

pub fn photo_set() -> bool {
    std::env::var_os("XYVIEW_VERIFY_PHOTO_SET").is_some()
}

pub fn quarantine_history() -> bool {
    std::env::var_os("XYVIEW_VERIFY_QUARANTINE_HISTORY").is_some()
}

pub fn soundtrack() -> bool {
    std::env::var_os("XYVIEW_VERIFY_SOUNDTRACK").is_some()
}

pub fn large_thumbs() -> bool {
    std::env::var_os("XYVIEW_VERIFY_LARGE_THUMBS").is_some()
}

pub fn keymap() -> bool {
    std::env::var_os("XYVIEW_VERIFY_KEYMAP").is_some()
}

pub fn export_preview() -> bool {
    std::env::var_os("XYVIEW_VERIFY_EXPORT_PREVIEW").is_some()
}

pub fn batch_metadata_preview() -> bool {
    std::env::var("XYVIEW_VERIFY_EXPORT_PREVIEW").as_deref() == Ok("batch-metadata")
}

pub fn palette_preview() -> bool {
    std::env::var("XYVIEW_VERIFY_EXPORT_PREVIEW").as_deref() == Ok("palette")
}

pub fn bmp_preview() -> bool {
    std::env::var("XYVIEW_VERIFY_EXPORT_PREVIEW").as_deref() == Ok("bmp")
}

pub fn photo_effects() -> bool {
    std::env::var_os("XYVIEW_VERIFY_PHOTO_EFFECTS").is_some()
}

pub fn photo_drawing() -> bool {
    std::env::var_os("XYVIEW_VERIFY_PHOTO_DRAWING").is_some()
}

pub fn drag_feedback() -> bool {
    std::env::var_os("XYVIEW_VERIFY_DRAG_FEEDBACK").is_some()
}

pub fn drag_target() -> eframe::egui::Id {
    eframe::egui::Id::unique("verify-drag-target")
}

pub fn chrome_menu() -> bool {
    std::env::var_os("XYVIEW_VERIFY_CHROME_MENU").is_some()
}

pub fn compact_window() -> bool {
    std::env::var_os("XYVIEW_VERIFY_COMPACT_WINDOW").is_some()
}

pub fn settings_page() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_SETTINGS").ok()
}

pub fn grouping() -> bool {
    std::env::var_os("XYVIEW_VERIFY_GROUPING").is_some()
}

pub fn filmstrip() -> bool {
    std::env::var_os("XYVIEW_VERIFY_FILMSTRIP").is_some()
}

pub fn document_page() -> Option<u32> {
    std::env::var("XYVIEW_VERIFY_DOCUMENT_PAGE")
        .ok()?
        .parse()
        .ok()
}

pub fn video_volume() -> Option<f64> {
    std::env::var("XYVIEW_VERIFY_VIDEO_VOLUME")
        .ok()?
        .parse()
        .ok()
}

pub fn video_volume_slider() -> eframe::egui::Id {
    eframe::egui::Id::unique("verify-video-volume-slider")
}

pub fn animation() -> Option<String> {
    std::env::var("XYVIEW_VERIFY_ANIMATION").ok()
}

pub struct Probe {
    pub thumbnail_cache: crate::thumbnail_cache::Metrics,
    group_count: Option<usize>,
    grid_timing: Option<grid_timing::GridTiming>,
    directory: PathBuf,
    start: Instant,
    first_grid: Option<Duration>,
    filled_grid: Option<(Duration, usize)>,
    scan_finished: Option<(Duration, Duration)>,
    grid_requested: bool,
    grid_capture: Arc<AtomicBool>,
    slide_start: Option<Instant>,
    first_surface: Option<Duration>,
    first_slide: Option<Duration>,
    slide_decode: Option<[Duration; 3]>,
    slide_capture: Arc<AtomicBool>,
    second_slide: Option<Duration>,
    photos: usize,
    sequence: usize,
    video_position: f64,
    video_duration: f64,
    video_volumes: std::collections::BTreeMap<usize, f64>,
    video_volume_before_change: Option<(usize, f64)>,
    video_volume_input_sent: bool,
    pub delete_target: Option<(usize, PathBuf)>,
    delete_result: Option<(String, bool)>,
    soundtrack_position: f64,
    video_thumbnail: bool,
    window_before: Option<eframe::egui::Rect>,
    fullscreen_seen: bool,
    windowed_seen: bool,
    initial_mode_seen: bool,
    initial_mode_changed: bool,
    export_bytes: Option<u64>,
    comparison_original_sizes: Option<[[usize; 2]; 2]>,
    #[cfg(windows)]
    intake_counts: Option<[usize; 7]>,
    sorting_rule_counts: Option<[usize; 4]>,
    xmp_sync_counts: Option<(usize, usize)>,
    animation_frames: usize,
    animation_capture: [Arc<AtomicBool>; 2],
    animation_requested: [bool; 2],
    window_returning: bool,
    window_restored: bool,
}

impl Probe {
    pub fn new() -> Option<Self> {
        let directory = PathBuf::from(std::env::var_os("XYVIEW_VERIFY_DIR")?);
        fs::create_dir_all(&directory).ok()?;
        Some(Self {
            thumbnail_cache: Default::default(),
            group_count: None,
            grid_timing: std::env::var_os("XYVIEW_VERIFY_GRID_SCROLL")
                .map(|_| grid_timing::GridTiming::default()),
            directory,
            start: Instant::now(),
            first_grid: None,
            filled_grid: None,
            scan_finished: None,
            grid_requested: false,
            grid_capture: Arc::new(AtomicBool::new(false)),
            slide_start: None,
            first_surface: None,
            first_slide: None,
            slide_decode: None,
            slide_capture: Arc::new(AtomicBool::new(false)),
            second_slide: None,
            photos: 0,
            sequence: 0,
            video_position: 0.0,
            video_duration: 0.0,
            video_volumes: Default::default(),
            video_volume_before_change: None,
            video_volume_input_sent: false,
            delete_target: None,
            delete_result: None,
            soundtrack_position: 0.0,
            video_thumbnail: false,
            window_before: None,
            fullscreen_seen: false,
            windowed_seen: false,
            initial_mode_seen: false,
            initial_mode_changed: false,
            export_bytes: None,
            comparison_original_sizes: None,
            #[cfg(windows)]
            intake_counts: None,
            sorting_rule_counts: None,
            xmp_sync_counts: None,
            animation_frames: 0,
            animation_capture: Default::default(),
            animation_requested: [false; 2],
            window_returning: false,
            window_restored: false,
        })
    }

    pub fn update(&mut self, ctx: &Context) -> bool {
        ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
        if catalog_performance() {
            if self.scan_finished.is_some() && self.grid_capture.load(Ordering::Acquire) {
                self.finish(ctx, "passed");
            } else if self.start.elapsed() > Duration::from_secs(60) {
                self.finish(ctx, "timed out waiting for catalog scan");
            } else {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            return false;
        }
        if delete_slide() && self.slide_start.is_some() {
            if self.delete_result.is_some() && self.slide_capture.load(Ordering::Acquire) {
                self.finish(ctx, "passed");
            } else if self.start.elapsed() > Duration::from_secs(25) {
                self.finish(
                    ctx,
                    "timed out waiting for Delete to move the current slide",
                );
            } else {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            return false;
        }
        if let Some(expected) = video_volume()
            && self.slide_start.is_some()
        {
            if self.video_volumes.len() >= 2 {
                let changed = self
                    .video_volume_before_change
                    .is_some_and(|(first, before)| {
                        (before - expected).abs() >= 0.1 && self.video_volumes.contains_key(&first)
                    });
                let retained = self
                    .video_volumes
                    .values()
                    .all(|actual| (actual - expected).abs() < 0.1);
                self.finish(
                    ctx,
                    if changed && retained {
                        "passed"
                    } else {
                        "video volume did not carry after adjustment"
                    },
                );
            } else if self.start.elapsed() > Duration::from_secs(25) {
                self.finish(
                    ctx,
                    "timed out waiting for the video volume adjustment or next video",
                );
            } else {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            return false;
        }
        if let Some(mode) = animation().filter(|mode| mode != "slideshow") {
            let captured = self.animation_capture[0].load(Ordering::Acquire)
                && (mode == "off" || self.animation_capture[1].load(Ordering::Acquire));
            if captured {
                self.finish(ctx, "passed");
            } else if self.start.elapsed() > Duration::from_secs(25) {
                self.finish(ctx, "timed out");
            } else {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            return false;
        }
        if check_current_window() && self.slide_start.is_some() {
            let (full, max, rect) = ctx.input(|input| {
                let viewport = input.viewport();
                (viewport.fullscreen, viewport.maximized, viewport.outer_rect)
            });
            self.fullscreen_seen |= full == Some(true);
            self.windowed_seen |= full == Some(false);
            let geometry = self
                .window_before
                .zip(rect)
                .is_some_and(|(before, current)| {
                    before.min.distance(current.min) <= 1.0
                        && before.max.distance(current.max) <= 1.0
                });
            let matches = geometry
                && full == Some(initial_fullscreen())
                && (initial_fullscreen() || max == Some(initial_maximized()));
            self.initial_mode_seen |= matches;
            self.initial_mode_changed |= !matches;
        }
        if (window() && self.window_restored)
            || text_search().is_some() && self.slide_capture.load(Ordering::Acquire)
            || (similar()
                || photo_effects()
                || photo_drawing()
                || drag_feedback()
                || chrome_menu()
                || settings_page().is_some()
                || grouping()
                || filmstrip()
                || document_page().is_some()
                || export_preview()
                || verifies_jpeg_transform()
                || embedded_preview().is_some()
                || histogram()
                || basic_properties().is_some()
                || intake_check().is_some()
                || sorting_rules()
                || extra_files()
                || reference_search().is_some()
                || duplicate_details()
                || details()
                || folder_covers()
                || help_query().is_some()
                || rotated_surface()
                || comparison()
                || category_management()
                || advanced()
                || metadata_editor()
                || file_comments()
                || xmp_sync().is_some()
                || generation()
                || generation_grouping()
                || generation_comparison()
                || keymap()
                || viewer_information()
                || review()
                || review_project().is_some()
                || reserved_moves()
                || photo_set()
                || quarantine_history()
                || original_pixels())
                && self.grid_capture.load(Ordering::Acquire)
        {
            self.finish(ctx, "passed");
            return false;
        } else if video()
            && !video_slideshow()
            && self.video_position > 0.15
            && self.slide_capture.load(Ordering::Acquire)
        {
            self.finish(ctx, "passed");
        } else if !window()
            && self.second_slide.is_some()
            && self.slide_capture.load(Ordering::Acquire)
        {
            let status = if selection() && self.sequence != 2 {
                "wrong selection"
            } else if video_slideshow() && self.video_position <= 0.15 {
                "video did not play"
            } else if soundtrack() && self.soundtrack_position <= 0.15 {
                "soundtrack did not play"
            } else if animation().as_deref() == Some("slideshow") && self.animation_frames < 2 {
                "animation did not play during the slide"
            } else if check_current_window()
                && (!self.initial_mode_seen || self.initial_mode_changed)
            {
                "slideshow changed the starting window state"
            } else {
                "passed"
            };
            self.finish(ctx, status);
        } else if self.start.elapsed() > Duration::from_secs(25) {
            self.finish(ctx, "timed out");
        } else {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        if self.slide_start.is_none() && self.grid_capture.load(Ordering::Acquire) {
            if window() || check_current_window() {
                self.window_before = ctx.input(|input| input.viewport().outer_rect);
            }
            self.slide_start = Some(Instant::now());
            true
        } else {
            false
        }
    }

    pub fn leave_fullscreen(&mut self, ctx: &Context) -> bool {
        if !window() || self.slide_start.is_none() {
            return false;
        }
        let (fullscreen, rect) =
            ctx.input(|input| (input.viewport().fullscreen, input.viewport().outer_rect));
        self.fullscreen_seen |= fullscreen == Some(true);
        if self.fullscreen_seen
            && !self.window_returning
            && self.slide_capture.load(Ordering::Acquire)
        {
            self.window_returning = true;
            return true;
        }
        if self.window_returning && fullscreen == Some(false) {
            self.window_restored = self.window_before.zip(rect).is_some_and(|(before, after)| {
                before.min.distance(after.min) <= 1.0 && before.max.distance(after.max) <= 1.0
            });
        }
        false
    }

    pub fn begin_catalog_scan(&mut self) {
        if catalog_performance() {
            self.start = Instant::now();
            self.scan_finished = None;
        }
    }

    pub fn scan_finished(&mut self, order_time: Duration, photos: usize) {
        self.scan_finished
            .get_or_insert_with(|| (self.start.elapsed(), order_time));
        if catalog_performance() {
            self.photos = photos;
        }
    }

    pub fn gallery(
        &mut self,
        ctx: &Context,
        loaded: usize,
        visible: usize,
        preview_ready: bool,
        video_thumbnail: bool,
    ) {
        if help_query().is_some()
            || file_comments()
            || metadata_editor()
            || xmp_sync().is_some()
            || comparison()
            || category_management()
            || export_preview()
            || verifies_jpeg_transform()
            || embedded_preview().is_some()
            || photo_effects()
            || photo_drawing()
            || drag_feedback()
            || chrome_menu()
            || settings_page().is_some()
            || grouping()
            || folder_covers()
            || review()
            || review_project().is_some()
            || reserved_moves()
            || photo_set()
            || quarantine_history()
            || basic_properties().is_some()
            || intake_check().is_some()
            || sorting_rules()
            || extra_files()
            || reference_search().is_some()
            || duplicate_details()
            || document_page().is_some()
        {
            return;
        }
        self.video_thumbnail |= video_thumbnail;
        if loaded > 0 {
            self.first_grid.get_or_insert_with(|| self.start.elapsed());
        }
        let minimum = if large_thumbs() || self.grid_timing.is_some() {
            1
        } else {
            8
        };
        if visible >= minimum && loaded == visible && self.filled_grid.is_none() {
            self.filled_grid = Some((self.start.elapsed(), visible));
        }
        if self.filled_grid.is_some()
            && self.grid_timing.is_none()
            && preview_ready
            && (!video() || self.video_thumbnail)
            && !self.grid_requested
        {
            self.grid_requested = true;
            capture(
                ctx,
                self.directory.join("gallery.png"),
                self.grid_capture.clone(),
            );
        }
    }

    pub fn scroll_input(&mut self, input: &mut eframe::egui::RawInput) {
        if let Some(timing) = &mut self.grid_timing {
            timing.input(input);
        }
    }

    pub fn scroll_frame(&mut self, ctx: &Context, frame: GridFrame) {
        if let Some(timing) = &mut self.grid_timing
            && timing.frame(frame)
        {
            self.capture_surface(ctx, "after-scroll.png");
        }
    }

    pub fn measures_scroll(&self) -> bool {
        self.grid_timing.is_some()
    }

    #[cfg(windows)]
    pub fn request_slide_delete(
        &mut self,
        hwnd: windows::Win32::Foundation::HWND,
        index: usize,
        path: &Path,
    ) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_KEYUP};

        if !self.slide_capture.load(Ordering::Acquire) {
            return;
        }
        let key = WPARAM(0x2e); // VK_DELETE
        let scan = 0x0153_0001; // Extended Delete scan code and one press.
        if unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, key, LPARAM(scan)) }.is_ok() {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_KEYUP, key, LPARAM(scan | 0xc000_0000)) };
            self.delete_target = Some((index, path.to_owned()));
        }
    }

    pub fn deleted_slide(&mut self, ctx: &Context, next: &str, fullscreen: bool) {
        if self.delete_result.is_none() {
            self.delete_result = Some((next.to_owned(), fullscreen));
            self.slide_capture.store(false, Ordering::Release);
            capture(
                ctx,
                self.directory.join("after-delete.png"),
                self.slide_capture.clone(),
            );
        }
    }

    pub fn details_ready(&mut self, ctx: &Context) {
        self.capture_surface(ctx, "details.png");
    }

    pub fn grouping_ready(&mut self, ctx: &Context, group_count: usize) {
        self.group_count = Some(group_count);
        self.capture_stable_surface(ctx, "groups.png");
    }

    pub fn soundtrack_position(&mut self, position: f64) {
        self.soundtrack_position = self.soundtrack_position.max(position);
    }

    pub fn observe_video_volume(&mut self, index: usize, position: f64, volume: f64) {
        if let Some(expected) = video_volume()
            && position > 0.18
        {
            let (first, _) = *self
                .video_volume_before_change
                .get_or_insert((index, volume));
            if self.video_volume_input_sent && (index != first || (volume - expected).abs() < 0.1) {
                self.video_volumes.entry(index).or_insert(volume);
            }
        }
    }

    pub fn video_volume_input(&mut self, ctx: &Context) -> Option<eframe::egui::Event> {
        use eframe::egui::{Event, Id, accesskit};

        let expected = video_volume()?;
        if self.video_volume_input_sent || self.video_volume_before_change.is_none() {
            return None;
        }
        let Some(slider) = ctx.data(|data| data.get_temp::<Id>(video_volume_slider())) else {
            return Some(Event::PointerMoved(
                ctx.content_rect().center_bottom() - eframe::egui::vec2(0.0, 24.0),
            ));
        };
        self.video_volume_input_sent = true;
        Some(Event::AccessKitActionRequest(accesskit::ActionRequest {
            action: accesskit::Action::SetValue,
            target_tree: accesskit::TreeId::ROOT,
            target_node: slider.accesskit_id(),
            data: Some(accesskit::ActionData::NumericValue(expected)),
        }))
    }

    pub fn capture_surface(&mut self, ctx: &Context, filename: &str) {
        if !self.grid_requested {
            self.grid_requested = true;
            capture(
                ctx,
                self.directory.join(filename),
                self.grid_capture.clone(),
            );
        }
    }

    pub fn capture_stable_surface(&mut self, ctx: &Context, filename: &str) {
        if self.start.elapsed() >= Duration::from_millis(550) {
            self.capture_surface(ctx, filename);
        }
    }

    pub fn capture_xmp_sync(&mut self, ctx: &Context, ready: usize, warnings: usize) {
        self.xmp_sync_counts = Some((ready, warnings));
        self.capture_stable_surface(ctx, "xmp-sync.png");
    }

    #[cfg(windows)]
    pub fn capture_sorting_rules(&mut self, ctx: &Context, counts: [usize; 4]) {
        self.sorting_rule_counts = Some(counts);
        self.capture_stable_surface(ctx, "sorting-rules.png");
    }

    pub fn capture_original_comparison(&mut self, ctx: &Context, sizes: [[usize; 2]; 2]) {
        self.comparison_original_sizes = Some(sizes);
        self.capture_stable_surface(ctx, "comparison.png");
    }

    pub fn capture_export_preview(&mut self, ctx: &Context, bytes: u64) {
        self.export_bytes = Some(bytes);
        self.capture_stable_surface(ctx, "export-preview.png");
    }

    #[cfg(windows)]
    pub fn capture_intake_check(&mut self, ctx: &Context, report: &crate::intake_check::Report) {
        use crate::intake_check::Issue;
        self.intake_counts = Some(Issue::ALL.map(|issue| report.findings(issue).len()));
        self.capture_stable_surface(ctx, "intake-check.png");
    }

    pub fn animation_surface(&mut self, ctx: &Context, presented: usize, static_ready: bool) {
        self.animation_frames = self.animation_frames.max(presented);
        let slot = match animation().as_deref() {
            Some("off")
                if presented == 0
                    && static_ready
                    && self.start.elapsed() > Duration::from_millis(650) =>
            {
                0
            }
            Some("viewer") if presented == 1 => 0,
            Some("viewer") if presented == 2 => 1,
            _ => return,
        };
        if !self.animation_requested[slot] {
            self.animation_requested[slot] = true;
            capture(
                ctx,
                self.directory.join(format!("animation-{}.png", slot + 1)),
                self.animation_capture[slot].clone(),
            );
        }
    }

    pub fn hold_animation_frame(&self, presented: usize) -> bool {
        self.animation_requested.get(presented.wrapping_sub(1)) == Some(&true)
            && animation().as_deref() == Some("viewer")
            && !self.animation_capture[presented - 1].load(Ordering::Acquire)
    }

    pub fn playing_video(&mut self, ctx: &Context, position: f64, duration: f64, photos: usize) {
        self.video_position = position;
        self.video_duration = duration;
        self.photos = photos;
        self.first_surface = self
            .first_surface
            .or_else(|| self.slide_start.map(|start| start.elapsed()));
        if self.first_slide.is_none() {
            self.first_slide = self.slide_start.map(|start| start.elapsed());
            capture(
                ctx,
                self.directory.join("video.png"),
                self.slide_capture.clone(),
            );
        }
    }

    pub fn first_slide_decoded(&mut self, (start, end): (Instant, Instant)) {
        if self.slide_decode.is_none()
            && let Some(launch) = self.slide_start
        {
            self.slide_decode = Some([
                start.saturating_duration_since(launch),
                end.duration_since(start),
                end.elapsed(),
            ]);
        }
    }

    pub fn slide(
        &mut self,
        ctx: &Context,
        position: usize,
        presented: bool,
        ready: bool,
        photos: usize,
        sequence: usize,
    ) {
        let first = position == 1 || text_search().is_some();
        if first && presented && self.first_surface.is_none() {
            self.first_surface = self.slide_start.map(|start| start.elapsed());
        }
        if !ready {
            return;
        }
        self.photos = photos;
        self.sequence = sequence;
        let Some(start) = self.slide_start else {
            return;
        };
        if first && self.first_slide.is_none() {
            self.first_slide = Some(start.elapsed());
            capture(
                ctx,
                self.directory.join(if text_search().is_some() {
                    "ocr-match.png"
                } else {
                    "slideshow.png"
                }),
                self.slide_capture.clone(),
            );
        } else if position == 2 {
            self.second_slide.get_or_insert_with(|| start.elapsed());
        }
    }

    fn finish(&self, ctx: &Context, status: &str) {
        let fmt = |time: Option<Duration>| {
            time.map(|time| time.as_millis().to_string())
                .unwrap_or_else(|| "unavailable".to_owned())
        };
        let mut report = format!(
            "status={status}\nphotos={}\nslideshow_length={}\nfirst_thumb_ms={}\nfirst_screen_ms={}\nfirst_screen_thumbnails={}\nfirst_surface_ms={}\nfirst_slide_ms={}\nsecond_slide_ms={}\nvideo_thumbnail={}\nvideo_position_s={:.3}\nvideo_duration_s={:.3}\n",
            self.photos,
            self.sequence,
            fmt(self.first_grid),
            fmt(self.filled_grid.map(|(time, _)| time)),
            self.filled_grid.map(|(_, count)| count).unwrap_or(0),
            fmt(self.first_surface),
            fmt(self.first_slide),
            fmt(self.second_slide),
            self.video_thumbnail,
            self.video_position,
            self.video_duration,
        );
        report.push_str(&format!(
            "memory_thumbnail_hits={}\ndisk_thumbnail_hits={}\nthumbnail_decodes={}\n",
            self.thumbnail_cache.memory, self.thumbnail_cache.disk, self.thumbnail_cache.decoded
        ));
        if let Some([queued, decode, upload_wait]) = self.slide_decode {
            report.push_str(&format!(
                "first_slide_to_decode_us={}\nfirst_slide_decode_us={}\nfirst_slide_upload_wait_us={}\n",
                queued.as_micros(), decode.as_micros(), upload_wait.as_micros()
            ));
        }
        if let Some((scan, order)) = self.scan_finished {
            report.push_str(&format!(
                "folder_scan_ms={}\nscanner_sort_us={}\n",
                scan.as_millis(),
                order.as_micros()
            ));
        }
        if soundtrack() {
            report.push_str(&format!(
                "soundtrack_position_s={:.3}\n",
                self.soundtrack_position
            ));
        }
        if check_current_window() {
            report.push_str(&format!(
                "windowed_seen={}\nfullscreen_seen={}\ninitial_mode_seen={}\ninitial_mode_changed={}\n",
                self.windowed_seen, self.fullscreen_seen, self.initial_mode_seen, self.initial_mode_changed
            ));
        }
        if window() {
            report.push_str(&format!(
                "fullscreen_seen={}\nwindow_before={:?}\nwindow_after={:?}\nwindow_restored={}\n",
                self.fullscreen_seen,
                self.window_before,
                ctx.input(|input| input.viewport().outer_rect),
                self.window_restored
            ));
        }
        if let Some(bytes) = self.export_bytes {
            report.push_str(&format!("export_preview_bytes={bytes}\n"));
        }
        if let Some((ready, warnings)) = self.xmp_sync_counts {
            report.push_str(&format!(
                "xmp_sync_ready={ready}\nxmp_sync_warnings={warnings}\n"
            ));
        }
        if let Some([ready, conflicts, excluded, blocked]) = self.sorting_rule_counts {
            report.push_str(&format!("sorting_ready={ready}\nsorting_conflicts={conflicts}\nsorting_excluded={excluded}\nsorting_blocked={blocked}\n"));
        }
        #[cfg(windows)]
        if let Some([copy, empty, decode, pair, orphan, date, unchecked]) = self.intake_counts {
            report.push_str(&format!("intake_copy={copy}\nintake_empty={empty}\nintake_decode={decode}\nintake_pair={pair}\nintake_orphan={orphan}\nintake_date={date}\nintake_unchecked={unchecked}\n"));
        }
        if video_volume().is_some() {
            if let Some((_, before)) = self.video_volume_before_change {
                report.push_str(&format!("video_volume_before_change={before:.0}\n"));
            }
            let values = self
                .video_volumes
                .values()
                .map(|volume| format!("{volume:.0}"))
                .collect::<Vec<_>>()
                .join(",");
            report.push_str(&format!("video_volumes={values}\n"));
        }
        if delete_slide() {
            if let Some((_, target)) = &self.delete_target {
                report.push_str(&format!("delete_target={}\n", target.display()));
            }
            if let Some((next, fullscreen)) = &self.delete_result {
                report.push_str(&format!(
                    "after_delete={next}\ndelete_fullscreen={fullscreen}\n"
                ));
            }
        }
        if let Some(count) = self.group_count {
            report.push_str(&format!("groups={count}\n"));
        }
        if let Some(timing) = &self.grid_timing {
            report.push_str(&timing.report());
        }
        if let Some([[left_width, left_height], [right_width, right_height]]) =
            self.comparison_original_sizes
        {
            report.push_str(&format!(
                "comparison_original_sizes={left_width}x{left_height},{right_width}x{right_height}\n"
            ));
        }
        if animation().is_some() {
            report.push_str(&format!("animation_frames={}\n", self.animation_frames));
        }
        let _ = fs::write(self.directory.join("result.txt"), report);
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}

fn capture(ctx: &Context, path: PathBuf, completed: Arc<AtomicBool>) {
    ctx.request_screenshot(move |image| {
        if save(&path, &image).is_ok() {
            completed.store(true, Ordering::Release);
        }
    });
}

fn save(path: &Path, frame: &ColorImage) -> image::ImageResult<()> {
    let rgb: Vec<_> = frame
        .pixels
        .iter()
        .flat_map(|pixel| [pixel.r(), pixel.g(), pixel.b()])
        .collect();
    image::save_buffer(
        path,
        &rgb,
        frame.size[0] as u32,
        frame.size[1] as u32,
        image::ColorType::Rgb8,
    )
}
