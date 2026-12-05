use std::fs::File;
use std::io::{self, BufReader};

use serde::{Deserialize, Serialize};

use super::*;

const LAST_SESSION: &str = "last-view-session.json";
const SESSION_VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
pub(super) struct Session {
    version: u8,
    source: Source,
    view: Option<OpenView>,
}

#[derive(Serialize, Deserialize)]
enum Source {
    Folder(PathBuf),
    FileList(PathBuf),
    Album(String),
    SmartAlbum(String),
    Catalog(Option<PathBuf>),
    #[cfg(windows)]
    Zip {
        path: PathBuf,
        member: Option<PathBuf>,
    },
}

#[derive(Serialize, Deserialize)]
pub(super) struct OpenView {
    path: PathBuf,
    minimal: bool,
    zoom: f32,
    pan: [f32; 2],
    rotation: u8,
    fit: FitMode,
}

impl Session {
    fn read(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        if file.metadata()?.len() > 1024 * 1024 {
            return Err(io::Error::other("閲覧セッションのファイルが大きすぎます"));
        }
        let session: Self = serde_json::from_reader(BufReader::new(file))?;
        if session.version != SESSION_VERSION {
            return Err(io::Error::other(
                "この閲覧セッションの形式には対応していません",
            ));
        }
        Ok(session)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        crate::settings::save_at(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::StartupFolder;

    fn settle(app: &mut Browser, ctx: &Context) {
        let until = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < until {
            app.scan_updates(ctx);
            std::thread::yield_now();
        }
        assert!(app.changes.is_none());
    }

    fn viewed_file(app: &Browser) -> &Path {
        let viewer = app.viewer.as_ref().unwrap();
        app.photos[viewer.sequence[viewer.position]].path.as_ref()
    }

    #[test]
    fn startup_restores_the_last_view_and_respects_an_explicit_target_or_disabled_feature() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("プロフィール");
        let photos = root.path().join("写真");
        let other = root.path().join("別のフォルダ");
        std::fs::create_dir(&photos).unwrap();
        std::fs::create_dir(&other).unwrap();
        let chosen = photos.join("2.png");
        for path in [photos.join("1.png"), chosen.clone()] {
            image::RgbaImage::new(12, 8).save(path).unwrap();
        }

        let settings = Settings {
            startup_location: StartupFolder::Session,
            ..Settings::default()
        };
        settings.save(Some(&state)).unwrap();
        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, Some(chosen.clone()), Some(state.clone()));
        settle(&mut app, &ctx);
        let view = app.viewer.as_mut().unwrap();
        view.zoom = 2.5;
        view.pan = vec2(11.0, -29.0);
        view.fit = FitMode::Width;
        view.quarter_turns = 3;
        let named = root.path().join("候補を確認.xyview-session");
        app.capture_session().unwrap().save(&named).unwrap();
        drop(app);

        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        settle(&mut app, &ctx);
        assert_eq!(viewed_file(&app), chosen);
        let restored = app.viewer.as_ref().unwrap();
        assert_eq!(restored.sequence.len(), 2);
        assert_eq!(restored.zoom, 2.5);
        assert_eq!(restored.pan, vec2(11.0, -29.0));
        assert!(restored.fit == FitMode::Width);
        assert_eq!(restored.quarter_turns, 3);
        assert!(!restored.slideshow_mode);
        assert!(app.minimal_viewer);
        drop(app);

        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, Some(other.clone()), Some(state.clone()));
        settle(&mut app, &ctx);
        assert_eq!(app.folder.as_deref(), Some(other.as_path()));
        assert!(app.viewer.is_none());
        app.restore_session(Session::read(&named).unwrap(), &ctx)
            .unwrap();
        settle(&mut app, &ctx);
        assert_eq!(viewed_file(&app), chosen);
        drop(app);

        let mut settings = Settings::load(Some(&state));
        settings.set(Feature::ViewSessions, false);
        settings.save(Some(&state)).unwrap();
        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(state));
        settle(&mut app, &ctx);
        assert!(app.viewer.is_none());
        assert_eq!(app.folder.as_deref(), Some(photos.as_path()));
    }

    #[test]
    fn a_named_session_restores_the_album_and_falls_back_to_its_list_if_a_photo_is_gone() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let path = root.path().join("20.png");
        let other = root.path().join("10.png");
        for path in [&path, &other] {
            image::RgbaImage::new(12, 8).save(path).unwrap();
        }
        let album = "編集候補".to_owned();
        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        app.library.create_album(album.clone());
        app.library
            .add_to_album(&album, vec![path.clone(), other.clone()]);
        app.save_library().unwrap();
        app.open_album(album.clone(), &ctx);
        settle(&mut app, &ctx);
        let position = app
            .order
            .iter()
            .position(|&index| *app.photos[index].path == path)
            .unwrap();
        app.open_photo(position);
        let saved = root.path().join("アルバム.xyview-session");
        app.capture_session().unwrap().save(&saved).unwrap();
        drop(app);

        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        app.restore_session(Session::read(&saved).unwrap(), &ctx)
            .unwrap();
        settle(&mut app, &ctx);
        assert_eq!(app.active_album.as_deref(), Some(album.as_str()));
        assert_eq!(viewed_file(&app), path);
        drop(app);

        // Closing the browser cancels background image reads, which can still be ending on Windows.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::remove_file(&path) {
                Ok(()) => break,
                Err(error)
                    if cfg!(windows)
                        && error.raw_os_error() == Some(32)
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("could not remove the session fixture: {error}"),
            }
        }
        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(state));
        app.restore_session(Session::read(&saved).unwrap(), &ctx)
            .unwrap();
        settle(&mut app, &ctx);
        assert!(app.viewer.is_none());
        assert_eq!(app.active_album.as_deref(), Some(album.as_str()));
        assert_eq!(app.photos[app.order[0]].path.as_ref(), other);
        assert!(app.problem.as_ref().unwrap().contains("見つかりません"));
    }

    #[cfg(windows)]
    #[test]
    fn zip_session_reopens_the_member_from_a_fresh_extraction() {
        let root = tempfile::tempdir().unwrap();
        let photo = root.path().join("桜.png");
        image::RgbaImage::new(12, 8).save(&photo).unwrap();
        let zip = root.path().join("旅.zip");
        crate::archives::compress(&[photo], &zip).unwrap();
        let gallery = crate::archives::Listing::read(zip.clone())
            .unwrap()
            .gallery(Some(0), true, true)
            .unwrap();
        let old_extraction = gallery.media_directory();
        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, None);
        app.load_archive_gallery(Arc::new(gallery), &ctx);
        settle(&mut app, &ctx);
        app.open_photo(0);
        let saved = root.path().join("ZIP.xyview-session");
        app.capture_session().unwrap().save(&saved).unwrap();
        drop(app);
        assert!(!old_extraction.exists());

        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, None);
        app.restore_session(Session::read(&saved).unwrap(), &ctx)
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while app.archive_view.is_none() && Instant::now() < until {
            app.archive_updates(&ctx);
            std::thread::yield_now();
        }
        settle(&mut app, &ctx);
        let gallery = app.archive_view.as_ref().unwrap();
        assert_eq!(gallery.source, zip);
        assert_ne!(gallery.media_directory(), old_extraction);
        assert_eq!(viewed_file(&app), gallery.media_directory().join("桜.png"));
    }
}

impl Browser {
    fn session_source(&self) -> Option<Source> {
        #[cfg(windows)]
        if let Some(archive) = &self.archive_view {
            return Some(Source::Zip {
                path: archive.source.clone(),
                member: archive.selected_member.clone(),
            });
        }
        if let Some(name) = &self.active_album {
            return Some(Source::Album(name.clone()));
        }
        if let Some((name, _)) = &self.smart_album {
            return Some(Source::SmartAlbum(name.clone()));
        }
        if let Some(scope) = &self.catalog_scope {
            return Some(Source::Catalog(match scope {
                catalog_view::Scope::All => None,
                catalog_view::Scope::Folder(path) => Some(path.clone()),
            }));
        }
        self.list_path
            .clone()
            .map(Source::FileList)
            .or_else(|| self.folder.clone().map(Source::Folder))
    }

    fn capture_session(&self) -> Option<Session> {
        let source = self.session_source()?;
        let view = self.viewer.as_ref().and_then(|viewer| {
            let path = self.photos[*viewer.sequence.get(viewer.position)?]
                .path
                .to_path_buf();
            #[cfg(windows)]
            let path = if let Some(archive) = &self.archive_view {
                path.strip_prefix(archive.media_directory())
                    .ok()?
                    .to_path_buf()
            } else {
                path
            };
            Some(OpenView {
                path,
                minimal: self.minimal_viewer,
                zoom: viewer.zoom,
                pan: [viewer.pan.x, viewer.pan.y],
                rotation: viewer.quarter_turns,
                fit: viewer.fit,
            })
        });
        Some(Session {
            version: SESSION_VERSION,
            source,
            view,
        })
    }

    pub(super) fn session_startup_enabled(&self) -> bool {
        self.enabled(Feature::StartupOptions)
            && self.enabled(Feature::ViewSessions)
            && self.settings.startup_location == crate::settings::StartupFolder::Session
    }

    pub(super) fn restore_startup_session(&mut self, ctx: &Context) -> io::Result<bool> {
        if !self.session_startup_enabled() {
            return Ok(false);
        }
        let Some(path) = self.state.as_ref().map(|root| root.join(LAST_SESSION)) else {
            return Ok(false);
        };
        match Session::read(&path).and_then(|session| self.restore_session(session, ctx)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(super) fn save_startup_session(&self) -> io::Result<()> {
        if self.session_startup_enabled()
            && let Some(root) = &self.state
            && let Some(session) = self.capture_session()
        {
            std::fs::create_dir_all(root)?;
            session.save(&root.join(LAST_SESSION))?;
        }
        Ok(())
    }

    fn restore_session(&mut self, session: Session, ctx: &Context) -> io::Result<()> {
        match session.source {
            Source::Folder(path) if path.is_dir() => self.open_location(path, None, ctx),
            Source::FileList(path)
                if self.enabled(Feature::OpenFileList)
                    && crate::file_list::recognized(&path)
                    && path.is_file() =>
            {
                self.open_location(path, None, ctx)
            }
            Source::Album(name)
                if self.enabled(Feature::Albums) && self.library.albums().contains_key(&name) =>
            {
                self.navigation_page = NavigationPage::Albums;
                self.open_album(name, ctx);
            }
            Source::SmartAlbum(name)
                if self.enabled(Feature::SmartAlbums)
                    && self.library.smart_albums().contains_key(&name) =>
            {
                self.navigation_page = NavigationPage::Albums;
                self.remember_target(BrowseTarget::SmartAlbum(name.clone()));
                self.load_smart_album(&name, ctx);
            }
            Source::Catalog(folder) if self.enabled(Feature::CatalogFolders) => {
                self.navigation_page = NavigationPage::Catalog;
                let scope = folder.map_or(catalog_view::Scope::All, catalog_view::Scope::Folder);
                self.load_catalog(scope, ctx);
                if let Some(scope) = self.catalog_scope.clone() {
                    self.remember_target(BrowseTarget::Catalog(scope));
                }
            }
            #[cfg(windows)]
            Source::Zip { path, member }
                if self.enabled(Feature::ArchiveBrowse) && path.is_file() =>
            {
                return self.restore_archive_session(path, member, session.view, ctx);
            }
            _ => return Err(io::Error::other("元のフォルダや一覧を開けません")),
        }
        if let Some(view) = session.view {
            if self.changes.is_some() {
                self.session_view = Some(view);
            } else if let Some(index) = self
                .photos
                .iter()
                .position(|photo| *photo.path == view.path)
            {
                self.open_session_view(index, view);
            }
        }
        Ok(())
    }

    pub(super) fn restore_session_view_in(&mut self, mut indices: std::ops::Range<usize>) -> bool {
        let Some(view) = &self.session_view else {
            return false;
        };
        let Some(index) = indices.find(|&index| *self.photos[index].path == view.path) else {
            return false;
        };
        let view = self
            .session_view
            .take()
            .expect("matched the requested file");
        self.open_session_view(index, view)
    }

    fn open_session_view(&mut self, index: usize, view: OpenView) -> bool {
        let mut sequence = self.order.clone();
        if !sequence.contains(&index) {
            sequence.insert(0, index);
        }
        self.open_viewer(index, sequence);
        let Some(viewer) = &mut self.viewer else {
            return false;
        };
        self.minimal_viewer = view.minimal;
        if self.settings.enabled(Feature::Zoom) {
            viewer.zoom = view.zoom.clamp(1.0, 6.0);
            viewer.pan = vec2(view.pan[0], view.pan[1]);
        }
        if self.settings.enabled(Feature::RotateView) {
            viewer.quarter_turns = view.rotation % 4;
        }
        let fit_feature = match view.fit {
            FitMode::Window => None,
            FitMode::Width | FitMode::Height => Some(Feature::FitModes),
            FitMode::Pixels => Some(Feature::OriginalPixels),
            FitMode::ShrinkOnly | FitMode::EnlargeOnly => Some(Feature::FitConditional),
        };
        if fit_feature.is_none_or(|feature| self.settings.enabled(feature)) {
            viewer.fit = view.fit;
        }
        self.prioritize_view();
        true
    }

    #[cfg(windows)]
    pub(super) fn attach_archive_session_view(
        &mut self,
        mut view: OpenView,
        gallery: &crate::archives::Gallery,
    ) {
        if view
            .path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            view.path = gallery.media_directory().join(view.path);
            self.session_view = Some(view);
        }
    }

    pub(super) fn session_menu(&mut self, ui: &mut Ui) {
        if !self.enabled(Feature::ViewSessions) {
            return;
        }
        use crate::shortcuts::Action;
        ui.menu_button("閲覧セッション", |ui| {
            let available = self.folder.is_some()
                || self.active_album.is_some()
                || self.catalog_scope.is_some()
                || self.list_path.is_some();
            if ui
                .add_enabled(available, egui::Button::new("現在のセッションを保存…"))
                .on_hover_text(self.shortcut_hint(Action::SaveViewSession))
                .clicked()
            {
                ui.close();
                self.pick_session_file(true, ui.ctx());
            }
            if ui
                .button("保存したセッションを開く…")
                .on_hover_text(self.shortcut_hint(Action::OpenViewSession))
                .clicked()
            {
                ui.close();
                self.pick_session_file(false, ui.ctx());
            }
        });
    }

    pub(super) fn pick_session_file(&mut self, save: bool, ctx: &Context) {
        if !self.enabled(Feature::ViewSessions) {
            return;
        }
        let dialog =
            rfd::FileDialog::new().add_filter("XYViewの閲覧セッション", &["xyview-session"]);
        let result = if save {
            let Some(session) = self.capture_session() else {
                return;
            };
            let Some(path) = dialog
                .set_title("閲覧セッションを保存")
                .set_file_name("閲覧.xyview-session")
                .save_file()
            else {
                return;
            };
            session.save(&path)
        } else {
            let Some(path) = dialog.set_title("閲覧セッションを開く").pick_file() else {
                return;
            };
            Session::read(&path).and_then(|session| self.restore_session(session, ctx))
        };
        if let Err(error) = result {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("閲覧セッション")
                .set_description(format!("閲覧セッションを処理できませんでした ({error})"))
                .show();
        }
    }
}
