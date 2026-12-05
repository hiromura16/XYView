#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod advanced_search;
mod animation;
mod app;
#[cfg(windows)]
mod archives;
#[cfg(windows)]
mod batch_convert;
#[cfg(windows)]
mod batch_rename;
mod catalog;
mod controls;
mod descriptions;
mod detail_columns;
#[cfg(windows)]
mod documents;
mod duplicates;
mod edits;
#[cfg(windows)]
mod embedded_preview;
#[cfg(windows)]
mod explorer_menu;
mod export;
mod file_list;
#[cfg(windows)]
mod file_ops;
#[cfg(windows)]
mod folder_notifications;
mod generation;
mod hdr;
#[cfg(windows)]
mod image_clipboard;
#[cfg(windows)]
mod intake_check;
#[cfg(windows)]
mod jpeg_transform;
mod launch;
#[cfg(windows)]
mod media_import;
mod metadata;
mod metadata_write;
#[cfg(windows)]
mod network;
#[cfg(windows)]
mod ocr;
mod panel_layout;
mod photos;
#[cfg(windows)]
mod printer;
#[cfg(feature = "qa")]
mod qa;
mod raw;
mod settings;
#[cfg(windows)]
mod sheet;
#[cfg(windows)]
mod shell_clipboard;
#[cfg(windows)]
mod shell_drag;
mod shortcuts;
mod similarity;
#[cfg(windows)]
mod sorting_rules;
mod thumbnail_cache;
mod tree;
mod video;
#[cfg(windows)]
mod video_frames;
mod viewer_mouse;
mod xmp_sync;

fn main() -> eframe::Result {
    let parsed = launch::Arguments::parse(std::env::args_os().skip(1));
    let launch = match parsed.and_then(|arguments| {
        if arguments.help {
            rfd::MessageDialog::new()
                .set_title("XYViewの起動オプション")
                .set_description(launch::HELP)
                .show();
            return Ok(None);
        }
        let executable = std::env::current_exe().ok();
        arguments
            .resolve(
                executable.as_deref(),
                std::env::var_os("XYVIEW_STATE_DIR")
                    .filter(|path| !path.is_empty())
                    .map(Into::into),
                std::env::var_os("LOCALAPPDATA")
                    .filter(|path| !path.is_empty())
                    .map(Into::into),
            )
            .map(Some)
    }) {
        Ok(Some(launch)) => launch,
        Ok(None) => return Ok(()),
        Err(error) => {
            rfd::MessageDialog::new()
                .set_title("XYViewを起動できません")
                .set_level(rfd::MessageLevel::Error)
                .set_description(error.to_string())
                .show();
            return Ok(());
        }
    };
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 780.0])
        .with_min_inner_size([500.0, 380.0])
        .with_icon(app_icon().clone());
    #[cfg(feature = "qa")]
    let viewport = if qa::enabled() && qa::compact_window() {
        viewport.with_inner_size([780.0, 600.0])
    } else {
        viewport
    };
    #[cfg(feature = "qa")]
    let viewport = if qa::enabled() {
        viewport
            .with_position([177.0, 126.0])
            .with_active(false)
            .with_visible(false)
            .with_fullscreen(qa::initial_fullscreen())
            .with_maximized(qa::initial_maximized())
    } else {
        viewport
    };
    let options = eframe::NativeOptions {
        viewport,
        #[cfg(windows)]
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        "XYView",
        options,
        Box::new(move |creation| Ok(Box::new(app::Browser::new(&creation.egui_ctx, launch)))),
    )
}

pub(crate) fn app_icon() -> &'static std::sync::Arc<eframe::egui::IconData> {
    static ICON: std::sync::OnceLock<std::sync::Arc<eframe::egui::IconData>> =
        std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        std::sync::Arc::new(
            eframe::icon_data::from_png_bytes(include_bytes!("../assets/xyview.png"))
                .expect("invalid embedded XYView app icon"),
        )
    })
}
