use super::*;
use crate::archives::{self, Gallery, Listing};
use crate::shortcuts::Action;
use std::io;
use std::sync::mpsc;

enum Event {
    Listed(Listing),
    Gallery(Gallery),
    SessionGallery {
        gallery: Gallery,
        view: Option<sessions::OpenView>,
        requested_in: u64,
    },
    Saved(String),
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    listing: Option<Arc<Listing>>,
    pending: Option<Receiver<io::Result<Event>>>,
    status: Option<(String, bool)>,
}

impl Panel {
    fn launch(&mut self, ctx: &Context, task: impl FnOnce() -> io::Result<Event> + Send + 'static) {
        let (send, receive) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        self.open = true;
        self.status = None;
        self.pending = Some(receive);
        std::thread::spawn(move || {
            let _ = send.send(task());
            ctx.request_repaint();
        });
    }
}

impl Browser {
    pub(super) fn archive_commands(&mut self, ui: &mut Ui) {
        let ready = self.archive_panel.pending.is_none();
        if self.enabled(Feature::ArchiveBrowse)
            && ui
                .add_enabled(ready, egui::Button::new("ZIPを開く…"))
                .on_hover_text(self.shortcut_hint(Action::OpenZip))
                .clicked()
        {
            ui.close();
            self.pick_archive(ui.ctx());
        }
        if self.enabled(Feature::ArchiveCompress)
            && ui
                .add_enabled(
                    ready && !self.selected.is_empty(),
                    egui::Button::new("選択ファイルをZIPに圧縮…"),
                )
                .clicked()
        {
            ui.close();
            let mut picker = rfd::FileDialog::new()
                .add_filter("ZIP", &["zip"])
                .set_file_name("写真.zip");
            if let Some(path) = &self.folder {
                picker = picker.set_directory(path);
            }
            if let Some(path) = picker.save_file() {
                let selection = self.selected_paths();
                self.archive_panel.listing = None;
                self.archive_panel.launch(ui.ctx(), move || {
                    let count = archives::compress(&selection, &path)?;
                    Ok(Event::Saved(format!(
                        "{count} 件を {} に保存しました",
                        path.display()
                    )))
                });
            }
        }
    }

    pub(super) fn pick_archive(&mut self, ctx: &Context) {
        if self.archive_panel.pending.is_some() {
            self.archive_panel.open = true;
            return;
        }
        let mut picker = rfd::FileDialog::new().add_filter("ZIP", &["zip"]);
        if let Some(path) = &self.folder {
            picker = picker.set_directory(path);
        }
        if let Some(path) = picker.pick_file() {
            self.open_archive(path, ctx);
        }
    }

    pub(super) fn open_archive(&mut self, path: PathBuf, ctx: &Context) {
        if self.archive_panel.pending.is_none() {
            self.archive_panel.listing = None;
            self.archive_panel
                .launch(ctx, move || Listing::read(path).map(Event::Listed));
        }
    }

    pub(super) fn load_archive_gallery(&mut self, gallery: Arc<Gallery>, ctx: &Context) {
        self.reset_location(ctx);
        self.address = gallery.source.display().to_string();
        self.list_path = Some(gallery.playlist.clone());
        self.changes = Some(self.scanner.open_list(
            gallery.playlist.clone(),
            self.enabled(Feature::HiddenEntries),
            crate::catalog::ExtraFiles::default(),
            ctx.clone(),
        ));
        self.archive_view = Some(gallery);
    }

    pub(super) fn restore_archive_session(
        &mut self,
        path: PathBuf,
        member: Option<PathBuf>,
        view: Option<sessions::OpenView>,
        ctx: &Context,
    ) -> io::Result<()> {
        if self.archive_panel.pending.is_some() {
            return Err(io::Error::other("別のZIP操作が実行中です"));
        }
        let raw = self.enabled(Feature::RawFiles);
        let videos = self.enabled(Feature::VideoFiles);
        let requested_in = self.folder_ticket;
        self.archive_panel.listing = None;
        self.archive_panel.launch(ctx, move || {
            let listing = Listing::read(path)?;
            let selected = member
                .map(|member| {
                    listing
                        .entries
                        .iter()
                        .position(|entry| entry.path == member)
                        .ok_or_else(|| io::Error::other("ZIPの中の元のファイルが見つかりません"))
                })
                .transpose()?;
            let gallery = listing.gallery(selected, raw, videos)?;
            Ok(Event::SessionGallery {
                gallery,
                view,
                requested_in,
            })
        });
        Ok(())
    }

    pub(super) fn archive_updates(&mut self, ctx: &Context) {
        let Some(pending) = &self.archive_panel.pending else {
            return;
        };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(io::Error::other("ZIPの操作を完了できませんでした"))
            }
        };
        self.archive_panel.pending = None;
        match result {
            Ok(Event::Listed(listing)) => self.archive_panel.listing = Some(Arc::new(listing)),
            Ok(Event::Gallery(gallery)) if self.enabled(Feature::ArchiveBrowse) => {
                let gallery = Arc::new(gallery);
                self.remember_target(BrowseTarget::Archive(gallery.clone()));
                self.load_archive_gallery(gallery, ctx);
                self.archive_panel.open = false;
            }
            Ok(Event::Gallery(_)) => {}
            Ok(Event::SessionGallery {
                gallery,
                view,
                requested_in,
            }) => {
                self.archive_panel.open = false;
                if requested_in == self.folder_ticket
                    && self.enabled(Feature::ArchiveBrowse)
                    && self.enabled(Feature::ViewSessions)
                {
                    let gallery = Arc::new(gallery);
                    self.remember_target(BrowseTarget::Archive(gallery.clone()));
                    self.load_archive_gallery(Arc::clone(&gallery), ctx);
                    if let Some(view) = view {
                        self.attach_archive_session_view(view, &gallery);
                    }
                }
            }
            Ok(Event::Saved(message)) => self.archive_panel.status = Some((message, false)),
            Err(error) => self.archive_panel.status = Some((error.to_string(), true)),
        }
    }

    pub(super) fn archive_ui(&mut self, ctx: &Context) {
        if !self.archive_panel.open {
            return;
        }
        let browsing = self.enabled(Feature::ArchiveBrowse);
        let raw = self.enabled(Feature::RawFiles);
        let videos = self.enabled(Feature::VideoFiles);
        let can_extract = self.enabled(Feature::ArchiveExtract);
        let available = |entry: &archives::Entry| {
            crate::catalog::supported(&entry.path)
                && (raw || !crate::catalog::is_raw(&entry.path))
                && (videos || !crate::catalog::is_video(&entry.path))
        };
        let mut open = true;
        let mut view = None;
        let mut extract = false;
        let mut help = false;
        let panel = &mut self.archive_panel;
        egui::Window::new("ZIP")
            .open(&mut open)
            .default_width(575.0)
            .show(ctx, |ui| {
                if let Some((status, failed)) = &panel.status {
                    ui.label(RichText::new(status).color(if *failed {
                        accent_color()
                    } else {
                        text_ink()
                    }));
                }
                if panel.pending.is_some() {
                    ui.spinner();
                }
                if let Some(listing) = panel.listing.as_ref().filter(|_| browsing) {
                    ui.label(listing.path.display().to_string());
                    if listing.skipped > 0 {
                        ui.weak(format!("{} 件の項目を除外しました", listing.skipped));
                    }
                    let ready = panel.pending.is_none();
                    egui::ScrollArea::vertical().max_height(380.0).show_rows(
                        ui,
                        24.0,
                        listing.entries.len(),
                        |ui, rows| {
                            for index in rows {
                                let item = &listing.entries[index];
                                let response = ui.add(
                                    egui::Label::new(item.path.display().to_string())
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                );
                                if ready && available(item) && response.double_clicked() {
                                    view = Some(Some(index));
                                }
                                response.on_hover_text(format!("{} バイト", item.size));
                            }
                        },
                    );
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                ready && listing.has_media(raw, videos),
                                egui::Button::new("画像と動画を一覧で開く"),
                            )
                            .clicked()
                        {
                            view = Some(None);
                        }
                        if can_extract {
                            extract = ui
                                .add_enabled(
                                    ready && !listing.entries.is_empty(),
                                    egui::Button::new("すべて展開…"),
                                )
                                .clicked();
                        }
                        help = ui.button("ヘルプ").clicked();
                    });
                }
            });
        panel.open = open;
        if let Some(listing) = panel.listing.clone() {
            if let Some(entry) = view {
                panel.launch(ctx, move || {
                    listing.gallery(entry, raw, videos).map(Event::Gallery)
                });
            } else if extract {
                let mut picker = rfd::FileDialog::new().set_title("ZIPの展開先を選ぶ");
                if let Some(parent) = listing.path.parent() {
                    picker = picker.set_directory(parent);
                }
                if let Some(destination) = picker.pick_folder() {
                    panel.launch(ctx, move || {
                        let count = listing.extract(&destination)?;
                        Ok(Event::Saved(format!(
                            "{count} 件を {} に展開しました",
                            destination.display()
                        )))
                    });
                }
            }
        }
        if help {
            self.open_help_topic(Feature::ArchiveBrowse.label());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn xyview_opens_zip_photos_in_a_windowed_slideshow() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let photos = ["庭.png", "桜.png"].map(|name| root.path().join(name));
        for path in &photos {
            image::RgbImage::new(12, 8).save(path).unwrap();
        }
        let archive = root.path().join("旅行.zip");
        archives::compress(&photos, &archive).unwrap();
        let mut app = Browser::with_state(&ctx, Some(archive), None);
        app.settings.set(Feature::OpenFileList, false);
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.archive_panel.pending.is_some() && Instant::now() < deadline {
            app.archive_updates(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        let listing = app.archive_panel.listing.clone().unwrap();
        assert_eq!(listing.entries.len(), 2);
        let gallery = Arc::new(listing.gallery(None, true, true).unwrap());
        app.load_archive_gallery(gallery, &ctx);
        while app.changes.is_some() && Instant::now() < deadline {
            app.scan_updates(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.photos.len(), 2);
        app.start_slideshow(&ctx);
        let viewer = app.viewer.as_ref().unwrap();
        assert!(viewer.slideshow_mode && viewer.playing);
        assert_eq!(viewer.sequence.len(), 2);
    }
}
