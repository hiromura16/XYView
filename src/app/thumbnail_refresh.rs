use super::*;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct ThumbnailRefresh {
    pending: Vec<Invalidation>,
    failed: HashSet<Arc<Path>>,
    pub scanning_from: Option<usize>,
}

struct Invalidation {
    paths: Arc<HashSet<Arc<Path>>>,
    result: Receiver<HashSet<Arc<Path>>>,
}

impl ThumbnailRefresh {
    fn bypass_cache(&self, path: &Path) -> bool {
        self.failed.contains(path) || self.pending.iter().any(|job| job.paths.contains(path))
    }

    pub(super) fn update(&mut self) {
        self.pending.retain(|job| match job.result.try_recv() {
            Err(TryRecvError::Empty) => true,
            Ok(failed) => {
                self.failed.extend(failed);
                false
            }
            Err(TryRecvError::Disconnected) => {
                self.failed.extend(job.paths.iter().cloned());
                false
            }
        });
    }

    pub(super) fn status(&self) -> Option<&'static str> {
        if !self.pending.is_empty() || self.scanning_from.is_some() {
            Some("サムネイルを再生成中")
        } else if !self.failed.is_empty() {
            Some("一部のキャッシュを更新できませんでした")
        } else {
            None
        }
    }
}

impl Browser {
    pub(super) fn thumbnail_job(&self, index: usize) -> Job {
        let mut job = self.job(index);
        job.bypass_cache = self.thumbnail_refresh.bypass_cache(&job.path);
        job
    }

    pub(super) fn rebuild_selected_thumbnails(&mut self, ctx: &Context) {
        let paths = self
            .selected
            .iter()
            .filter(|&&index| self.photos[index].is_visual())
            .map(|&index| Arc::clone(&self.photos[index].path))
            .collect();
        self.rebuild_thumbnail_paths(paths, ctx);
    }

    pub(super) fn rebuild_folder_thumbnails(&mut self, ctx: &Context) {
        self.folder_covers.clear();
        self.thumbnail_refresh.scanning_from = self.changes.is_some().then_some(self.photos.len());
        self.rebuild_thumbnail_tail(0, ctx);
    }

    pub(super) fn rebuild_thumbnail_tail(&mut self, start: usize, ctx: &Context) {
        let paths = self.photos[start..]
            .iter()
            .filter(|photo| photo.is_visual())
            .map(|photo| Arc::clone(&photo.path))
            .collect();
        self.rebuild_thumbnail_paths(paths, ctx);
    }

    pub(super) fn rebuild_thumbnail_paths(&mut self, paths: HashSet<Arc<Path>>, ctx: &Context) {
        if paths.is_empty() {
            return;
        }
        for pool in [&self.grid_decode, &self.video_thumbs, &self.raw_thumbs]
            .into_iter()
            .chain(&self.hdr_thumbs)
        {
            pool.discard_thumbnail_jobs();
        }
        if let Some(pool) = &self.large_thumb_decode {
            pool.discard_thumbnail_jobs();
        }
        self.thumbnail_cache.forget(&paths);
        let photos = &self.photos;
        let retain = |index: &usize, _: &mut Option<TextureHandle>| {
            !paths.contains(photos[*index].path.as_ref())
        };
        self.thumbs.retain(retain);
        self.large_thumbs.retain(retain);

        self.thumbnail_refresh
            .failed
            .retain(|path| !paths.contains(path));
        let paths = Arc::new(paths);
        let result =
            self.thumbnail_cache
                .invalidate(Arc::clone(&paths), photos::thumbnail_ids, ctx.clone());
        self.thumbnail_refresh
            .pending
            .push(Invalidation { paths, result });
        ctx.request_repaint();
    }

    pub(super) fn thumbnail_refresh_menu(&mut self, ui: &mut Ui) {
        if !self.enabled(Feature::RefreshThumbnails) {
            return;
        }
        ui.menu_button("サムネイルを再生成", |ui| {
            let ctx = ui.ctx().clone();
            if ui
                .add_enabled(
                    !self.selected.is_empty(),
                    egui::Button::new("選択したファイル"),
                )
                .on_hover_text(self.shortcut_hint(crate::shortcuts::Action::RefreshThumbnails))
                .clicked()
            {
                self.rebuild_selected_thumbnails(&ctx);
                ui.close();
            }
            if ui
                .add_enabled(
                    !self.photos.is_empty() || self.changes.is_some(),
                    egui::Button::new("現在のフォルダ・コレクション"),
                )
                .on_hover_text("画面に見えているサムネイルから再生成します")
                .clicked()
            {
                self.rebuild_folder_thumbnails(&ctx);
                ui.close();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_shortcut_targets_the_selection_or_the_folder_without_reordering() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("写真");
        std::fs::create_dir(&folder).unwrap();
        for name in ["1.png", "2.png"] {
            image::RgbaImage::new(8, 8).save(folder.join(name)).unwrap();
        }
        let mut app = Browser::with_state(&ctx, Some(folder), Some(root.path().join("state")));
        let until = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < until {
            app.scan_updates(&ctx);
            std::thread::yield_now();
        }
        let order = app.order.clone();
        assert_eq!(order.len(), 2);
        app.selected.insert(order[0]);
        app.preview = Some(order[0]);
        app.thumbs.extend(order.iter().map(|&index| (index, None)));
        app.large_thumbs
            .extend(order.iter().map(|&index| (index, None)));

        let press = |app: &mut Browser| {
            let events = [true, false].map(|pressed| egui::Event::Key {
                key: Key::F5,
                physical_key: Some(Key::F5),
                modifiers: egui::Modifiers::SHIFT,
                pressed,
                repeat: false,
            });
            let _ = ctx.run_ui(
                egui::RawInput {
                    events: events.into(),
                    ..Default::default()
                },
                |ui| app.update_shortcuts(ui.ctx()),
            );
        };
        press(&mut app);
        assert!(!app.thumbs.contains_key(&order[0]));
        assert!(!app.large_thumbs.contains_key(&order[0]));
        assert!(app.thumbs.contains_key(&order[1]));
        assert!(app.large_thumbs.contains_key(&order[1]));
        assert_eq!(app.selected, [order[0]].into());
        assert_eq!(app.preview, Some(order[0]));

        app.clear_selection();
        press(&mut app);
        assert!(app.thumbs.is_empty());
        assert!(app.large_thumbs.is_empty());
        assert_eq!(app.order, order);
    }
}
