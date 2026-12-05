use super::*;
use crate::folder_notifications::{Event, Notifications};
use std::collections::HashSet;

pub(super) struct LiveSlides {
    root: PathBuf,
    quarantine: Option<PathBuf>,
    recursive: bool,
    notifications: Notifications,
    rescan_at: Option<Instant>,
    scanner: Scanner,
    scanning: Option<Receiver<Change>>,
    known: HashSet<Arc<Path>>,
}

impl Browser {
    pub(super) fn start_live_slides(&mut self, ctx: &Context) {
        if !self.enabled(Feature::SlideshowWatch)
            || !self.settings.slideshow_watch
            || self.collection_open()
            || self.smart_album.is_some()
            || !self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.whole_folder)
        {
            return;
        }
        let Some(root) = self.folder.clone() else {
            return;
        };
        let recursive = self.enabled(Feature::Recursive) && self.settings.recursive;
        let quarantine = self.state.as_deref().and_then(|state| {
            let path = std::path::absolute(crate::file_ops::quarantine_folder(state)).ok()?;
            path.starts_with(&root).then_some(path)
        });
        let notifications = Notifications::start(root.clone(), recursive, ctx.clone());
        self.live_slides = Some(LiveSlides {
            root,
            quarantine,
            recursive,
            notifications,
            rescan_at: None,
            scanner: Scanner::new(),
            scanning: None,
            known: HashSet::new(),
        });
    }

    pub(super) fn update_live_slides(&mut self, ctx: &Context) {
        if self.viewer.is_none() && self.live_dirty.take() == Some(self.folder_ticket) {
            self.refresh(ctx);
            return;
        }
        let Some(mut live) = self.live_slides.take() else {
            return;
        };
        loop {
            match live.notifications.events.try_recv() {
                Ok(Event::Ready) => {}
                Ok(Event::Modified) => {
                    live.rescan_at
                        .get_or_insert_with(|| Instant::now() + Duration::from_millis(340));
                }
                Ok(Event::Failed(error)) => {
                    self.live_error = Some(format!("フォルダを監視できません ({error})"));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    self.live_error = Some("フォルダの監視が終了しました".into());
                    return;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if let Some(scan) = &live.scanning {
            for _ in 0..3 {
                match scan.try_recv() {
                    Ok(Change::Batch(batch)) => {
                        let mut matched = Vec::new();
                        for photo in batch {
                            if live
                                .quarantine
                                .as_ref()
                                .is_some_and(|path| photo.path.starts_with(path))
                            {
                                continue;
                            }
                            if live.known.insert(Arc::clone(&photo.path)) {
                                let index = self.photos.len();
                                self.photos.push(photo);
                                self.live_dirty = Some(self.folder_ticket);
                                if self.matches(index) {
                                    matched.push(index);
                                }
                            }
                        }
                        self.fold_photo_sets(&mut matched, false);
                        if !matched.is_empty() {
                            self.append_to_viewer(matched, true);
                            self.prioritize_view();
                        }
                        ctx.request_repaint();
                    }
                    Ok(Change::Sorted(_)) | Err(TryRecvError::Disconnected) => {
                        live.scanning = None;
                        break;
                    }
                    Ok(Change::Failed(error)) => {
                        self.live_error =
                            Some(format!("追加されたファイルを読み込めません ({error})"));
                        live.scanning = None;
                        break;
                    }
                    Ok(Change::Subfolders(_) | Change::Skipped(_)) => {}
                    Err(TryRecvError::Empty) => break,
                }
            }
        }
        if let Some(when) = live.rescan_at
            && live.scanning.is_none()
            && self.changes.is_none()
        {
            if let Some(remaining) = when.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(remaining);
            } else {
                live.rescan_at = None;
                if live.known.is_empty() {
                    live.known
                        .extend(self.photos.iter().map(|photo| Arc::clone(&photo.path)));
                }
                live.scanning = Some(live.scanner.open(
                    live.root.clone(),
                    live.recursive,
                    self.enabled(Feature::HiddenEntries),
                    None,
                    crate::catalog::ExtraFiles::default(),
                    ctx.clone(),
                ));
            }
        }
        self.live_slides = Some(live);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slideshow_appends_a_new_image_once_and_refreshes_the_folder_on_exit() {
        let ctx = Context::default();
        let temporary = tempfile::tempdir().unwrap();
        let folder = temporary.path().join("写真");
        std::fs::create_dir(&folder).unwrap();
        let first = folder.join("最初.png");
        let added = folder.join("新着.png");
        let image = image::RgbImage::from_pixel(8, 8, image::Rgb([20, 40, 80]));
        image.save(&first).unwrap();
        let mut browser = Browser::with_state(
            &ctx,
            Some(folder.clone()),
            Some(temporary.path().join("state")),
        );
        browser.settings.set(Feature::Fullscreen, false);
        browser.settings.set(Feature::SlideshowWatch, true);
        browser.settings.slideshow_watch = true;
        let finish_scan = |browser: &mut Browser| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while browser.changes.is_some() && Instant::now() < deadline {
                browser.scan_updates(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(browser.changes.is_none());
        };
        finish_scan(&mut browser);
        browser.start_slideshow(&ctx);
        let live = browser.live_slides.as_ref().unwrap();
        assert!(matches!(
            live.notifications
                .events
                .recv_timeout(Duration::from_secs(4))
                .unwrap(),
            Event::Ready
        ));
        image.save(&added).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while browser.viewer.as_ref().unwrap().sequence.len() == 1 && Instant::now() < deadline {
            browser.update_live_slides(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        let sequence = &browser.viewer.as_ref().unwrap().sequence;
        assert_eq!(sequence.len(), 2);
        assert_eq!(browser.photos[sequence[1]].path.as_ref(), added.as_path());
        browser.close_viewer(&ctx);
        browser.update_live_slides(&ctx);
        finish_scan(&mut browser);
        assert_eq!(browser.order.len(), 2);
    }
}
