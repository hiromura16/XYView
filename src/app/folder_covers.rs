use super::*;
use crate::photos::FolderSources;

#[derive(Default)]
pub(super) struct Covers {
    enabled: bool,
    visible: Vec<usize>,
    textures: Images,
    pool: Option<(FolderSources, Pool)>,
}

impl Covers {
    pub(super) fn begin(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.visible.clear();
    }

    pub(super) fn record(&mut self, position: usize) {
        if self.enabled {
            self.visible.push(position);
        }
    }

    pub(super) fn texture(&self, position: usize) -> Option<&TextureHandle> {
        if self.enabled {
            self.textures.get(&position).and_then(Option::as_ref)
        } else {
            None
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn visible_texture_count(&self) -> usize {
        self.visible
            .iter()
            .filter(|&&index| self.texture(index).is_some())
            .count()
    }

    pub(super) fn pause(&self) {
        if let Some((_, pool)) = &self.pool {
            pool.prioritize([]);
        }
    }

    pub(super) fn clear(&mut self) {
        self.begin(false);
        self.textures.clear();
        if let Some((_, pool)) = &self.pool {
            pool.discard_thumbnail_jobs();
        }
    }

    pub(super) fn poll(&mut self, ctx: &Context, folder: u64) {
        let Some((_, pool)) = &self.pool else {
            return;
        };
        for _ in 0..2 {
            let Some(result) = pool.next() else { break };
            if self.enabled && result.key.folder == folder {
                load_texture(ctx, &mut self.textures, "folder-cover", result);
            }
            ctx.request_repaint();
        }
    }
}

impl Browser {
    pub(super) fn request_folder_covers(&mut self, ctx: &Context) {
        if self.viewer.is_some() || self.folder_covers.visible.is_empty() {
            self.folder_covers.pause();
            return;
        }
        let sources = FolderSources {
            hidden: self.enabled(Feature::HiddenEntries),
            raw: self.enabled(Feature::RawFiles) && self.enabled(Feature::RawThumbnails),
            video: self.enabled(Feature::VideoFiles) && self.enabled(Feature::VideoThumbs),
            pdf: self.enabled(Feature::PdfFiles),
            exr: self.enabled(Feature::OpenExrFiles),
            radiance: self.enabled(Feature::RadianceHdrFiles),
        };
        let use_embedded = self.enabled(Feature::EmbeddedThumbnails);
        let covers = &mut self.folder_covers;
        if covers
            .pool
            .as_ref()
            .is_none_or(|(active, _)| *active != sources)
        {
            covers.textures.clear();
            covers.pool = Some((
                sources,
                Pool::new(1, PoolKind::FolderThumbnails(sources), None, ctx),
            ));
        }
        if covers.textures.len() > covers.visible.len().max(96) {
            covers
                .textures
                .retain(|index, _| covers.visible.contains(index));
        }
        let Some((_, pool)) = &covers.pool else {
            return;
        };
        pool.prioritize(covers.visible.iter().filter_map(|&index| {
            (!covers.textures.contains_key(&index)).then(|| Job {
                key: photos::Key {
                    folder: self.folder_ticket,
                    index,
                },
                path: Arc::from(self.subfolders[index].path.as_path()),
                info_only: false,
                bypass_cache: false,
                use_embedded,
            })
        }));
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_folder_covers(&mut self, ctx: &Context) {
        let covers = &self.folder_covers;
        if crate::qa::folder_covers()
            && covers
                .visible
                .iter()
                .all(|index| covers.textures.contains_key(index))
            && covers
                .visible
                .iter()
                .any(|&index| covers.texture(index).is_some())
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "folder-covers.png");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_cover_uses_direct_media_and_honors_the_feature_switch() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("写真");
        let covered = folder.join("A-covers");
        let nested = folder.join("B-empty").join("下の階層");
        let offscreen = folder.join("C-offscreen");
        for path in [&covered, &nested, &offscreen] {
            std::fs::create_dir_all(path).unwrap();
            image::RgbaImage::new(15, 21)
                .save(path.join("写真.png"))
                .unwrap();
        }
        std::fs::write(covered.join("破損.jpg"), b"not a photo").unwrap();
        let mut app = Browser::with_state(&ctx, Some(folder), Some(root.path().join("state")));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < deadline {
            app.scan_updates(&ctx);
            std::thread::yield_now();
        }
        assert_eq!(app.subfolders.len(), 3);
        app.folder_covers.begin(true);
        app.folder_covers.record(0);
        app.folder_covers.record(1);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.folder_covers.textures.len() < 2 && Instant::now() < deadline {
            app.request_folder_covers(&ctx);
            app.folder_covers.poll(&ctx, app.folder_ticket);
            std::thread::yield_now();
        }
        assert_eq!(app.folder_covers.texture(0).unwrap().size(), [15, 21]);
        assert!(matches!(app.folder_covers.textures.get(&1), Some(None)));
        assert!(!app.folder_covers.textures.contains_key(&2));

        app.update_features(&ctx, &[(Feature::FolderThumbnails, false)]);
        assert!(!app.enabled(Feature::FolderThumbnails));
        assert!(app.folder_covers.texture(0).is_none());
        assert_eq!(app.subfolders.len(), 3);
    }
}
