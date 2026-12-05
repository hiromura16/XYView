use super::*;
use crate::documents::{Format, Pages};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};

const CELL_WIDTH: f32 = 80.0;
const CELL_HEIGHT: f32 = 84.0;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Full,
    Native,
    Thumbnail,
}

#[derive(Clone, Eq, PartialEq)]
struct ViewRequest {
    page: u32,
    native_limit: u32,
    visible: Range<u32>,
}

struct Request {
    session: u64,
    path: Arc<Path>,
    count: bool,
    jobs: Vec<(u32, Kind, u32)>,
    cancelled: Arc<AtomicBool>,
}

enum Output {
    Count(Result<u32, String>),
    Image {
        page: u32,
        kind: Kind,
        pixels: Option<egui::ColorImage>,
    },
}

type Events = (Sender<Request>, Receiver<(u64, Output)>);

#[derive(Default)]
pub(super) struct Panel {
    worker: Option<Events>,
    current: Option<Document>,
    sequence: u64,
}

struct Document {
    session: u64,
    key: photos::Key,
    path: Arc<Path>,
    count: Option<Result<u32, String>>,
    page: u32,
    full: Option<Option<TextureHandle>>,
    native: Option<Option<TextureHandle>>,
    thumbnails: HashMap<u32, Option<TextureHandle>>,
    show_thumbnails: bool,
    visible: Range<u32>,
    scroll_to: Option<u32>,
    request: Option<ViewRequest>,
    cancelled: Arc<AtomicBool>,
}

impl Panel {
    pub fn clear(&mut self) {
        if let Some(doc) = self.current.take() {
            doc.cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn open(&mut self, key: photos::Key, path: Arc<Path>) {
        if self
            .current
            .as_ref()
            .is_some_and(|doc| doc.key == key && doc.path == path)
        {
            return;
        }
        self.clear();
        self.sequence = self.sequence.wrapping_add(1);
        self.current = Some(Document {
            session: self.sequence,
            key,
            path,
            count: None,
            page: 0,
            full: None,
            native: None,
            thumbnails: HashMap::new(),
            show_thumbnails: true,
            visible: 0..0,
            scroll_to: None,
            request: None,
            cancelled: Arc::new(AtomicBool::new(false)),
        });
    }

    fn update(&mut self, ctx: &Context, show_strip: bool, native_limit: u32) {
        let Some(doc) = &mut self.current else { return };
        let (input, output) = self.worker.get_or_insert_with(|| worker(ctx));
        for (session, event) in output.try_iter().take(32) {
            if session == doc.session {
                doc.upload(ctx, event);
            }
        }
        let showing_thumbs = show_strip && doc.show_thumbnails;
        let visible = if showing_thumbs {
            doc.visible.clone()
        } else {
            0..0
        };
        let key = ViewRequest {
            page: doc.page,
            native_limit,
            visible,
        };
        if doc.request.as_ref() == Some(&key) || doc.count.as_ref().is_some_and(Result::is_err) {
            return;
        }
        doc.cancelled.store(true, Ordering::Relaxed);
        doc.cancelled = Arc::new(AtomicBool::new(false));
        doc.request = Some(key.clone());
        let mut jobs = Vec::new();
        if doc.count.is_some() {
            if key.page > 0 {
                if doc.full.is_none() {
                    let limit = ctx.input(|input| input.max_texture_side.clamp(1, 2560)) as u32;
                    jobs.push((key.page, Kind::Full, limit));
                }
                if key.native_limit > 0 && doc.native.is_none() {
                    jobs.push((key.page, Kind::Native, native_limit));
                }
            }
            if !key.visible.is_empty() {
                let retained =
                    key.visible.start.saturating_sub(32)..key.visible.end.saturating_add(32);
                doc.thumbnails
                    .retain(|page, _| *page == doc.page || retained.contains(page));
                jobs.extend(
                    key.visible
                        .filter(|page| !doc.thumbnails.contains_key(page))
                        .map(|page| (page, Kind::Thumbnail, 144)),
                );
            }
        }
        if doc.count.is_none() || !jobs.is_empty() {
            let _ = input.send(Request {
                session: doc.session,
                path: doc.path.clone(),
                count: doc.count.is_none(),
                jobs,
                cancelled: doc.cancelled.clone(),
            });
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Document {
    fn upload(&mut self, ctx: &Context, event: Output) {
        match event {
            Output::Count(count) => self.count = Some(count),
            Output::Image { page, kind, pixels } => {
                let target = match kind {
                    Kind::Thumbnail => self.thumbnails.entry(page).or_insert(None),
                    Kind::Full if page == self.page => self.full.get_or_insert(None),
                    Kind::Native if page == self.page => self.native.get_or_insert(None),
                    _ => return,
                };
                *target = pixels.map(|pixels| {
                    ctx.load_texture(
                        format!("document-page:{}:{page}", self.session),
                        pixels,
                        egui::TextureOptions::LINEAR,
                    )
                });
            }
        }
    }

    fn jump(&mut self, page: u32) -> bool {
        let Some(Ok(count)) = self.count else {
            return false;
        };
        let page = page.min(count.saturating_sub(1));
        if self.page == page {
            return false;
        }
        self.page = page;
        self.full = None;
        self.native = None;
        self.scroll_to = Some(page);
        true
    }

    fn strip(&mut self, ui: &mut Ui, total: u32) -> Option<u32> {
        let mut scroll = egui::ScrollArea::horizontal()
            .id_salt(("document-pages", self.session))
            .auto_shrink([false, true])
            .max_height(CELL_HEIGHT + 12.0);
        if let Some(page) = self.scroll_to.take() {
            scroll = scroll.horizontal_scroll_offset(
                (page as f32 * CELL_WIDTH - (ui.available_width() - CELL_WIDTH) / 2.0).max(0.0),
            );
        }
        let mut chosen = None;
        scroll.show_viewport(ui, |ui, viewport| {
            let from = ((viewport.min.x.max(0.0) / CELL_WIDTH).floor() as u32).min(total);
            let through = ((viewport.max.x.max(0.0) / CELL_WIDTH).ceil() as u32).min(total);
            self.visible = from..through;
            let (row, _) = ui
                .allocate_exact_size(vec2(total as f32 * CELL_WIDTH, CELL_HEIGHT), Sense::hover());
            for page in self.visible.clone() {
                let rect = Rect::from_min_size(
                    row.min + vec2(page as f32 * CELL_WIDTH, 0.0),
                    vec2(CELL_WIDTH - 4.0, CELL_HEIGHT - 4.0),
                );
                let response = ui.interact(
                    rect,
                    egui::Id::unique(("document-thumbnail", self.session, page)),
                    Sense::click(),
                );
                let label = format!("{}ページ", page + 1);
                let selected = page == self.page;
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Button, true, selected, &label)
                });
                let painter = ui.painter();
                painter.rect_filled(
                    rect,
                    5.0,
                    if response.hovered() {
                        Color32::from_rgb(54, 61, 73)
                    } else {
                        tile_fill()
                    },
                );
                if selected || response.has_focus() {
                    painter.rect_stroke(
                        rect,
                        5.0,
                        Stroke::new(1.5, accent_color()),
                        StrokeKind::Inside,
                    );
                }
                if let Some(texture) = self.thumbnails.get(&page).and_then(Option::as_ref) {
                    let area =
                        Rect::from_min_max(rect.min + vec2(5.0, 5.0), rect.max - vec2(5.0, 20.0));
                    draw_photo(ui, area, texture);
                }
                painter.text(
                    rect.center_bottom() - vec2(0.0, 3.0),
                    Align2::CENTER_BOTTOM,
                    page + 1,
                    FontId::proportional(11.0),
                    if selected {
                        accent_color()
                    } else {
                        muted_text()
                    },
                );
                if response.on_hover_text(label).clicked() {
                    chosen = Some(page);
                }
            }
        });
        chosen
    }
}

fn worker(ctx: &Context) -> Events {
    let (input, requests) = mpsc::channel::<Request>();
    let (output, receiver) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        while let Ok(request) = requests.recv() {
            let request = requests.try_iter().last().unwrap_or(request);
            if request.cancelled.load(Ordering::Relaxed) {
                continue;
            }
            let document = Pages::open(&request.path);
            let send = |event| {
                let sent = output.send((request.session, event)).is_ok();
                if sent {
                    ctx.request_repaint();
                }
                sent
            };
            if request.count {
                let count = match &document {
                    Ok(doc) => doc.count().map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                };
                if !send(Output::Count(count)) {
                    return;
                }
            }
            for (page, kind, edge) in request.jobs {
                if request.cancelled.load(Ordering::Relaxed) {
                    break;
                }
                let pixels = document
                    .as_ref()
                    .ok()
                    .and_then(|document| match kind {
                        Kind::Native => document.original(page, edge),
                        _ => document.read(page, edge),
                    })
                    .map(|image| {
                        egui::ColorImage::from_rgba_unmultiplied(
                            [image.width() as usize, image.height() as usize],
                            image.as_raw(),
                        )
                    });
                if !send(Output::Image { page, kind, pixels }) {
                    return;
                }
            }
        }
    });
    (input, receiver)
}

pub(super) struct PageView {
    pub number: u32,
    pub full: Option<TextureHandle>,
    pub native: Option<TextureHandle>,
    pub thumbnail: Option<TextureHandle>,
    pub failed: bool,
    pub native_failed: bool,
}

impl Browser {
    pub(super) fn update_document(&mut self, ctx: &Context) {
        let Some(viewer) = self
            .viewer
            .as_ref()
            .filter(|_| self.enabled(Feature::DocumentPages) && self.comparison.is_none())
        else {
            self.document_viewer.clear();
            return;
        };
        let index = viewer.sequence[viewer.position];
        let photo = &self.photos[index];
        if !matches!(
            Format::from_path(&photo.path),
            Some(Format::Pdf | Format::Tiff)
        ) {
            self.document_viewer.clear();
            return;
        }
        let key = photos::Key {
            folder: self.folder_ticket,
            index,
        };
        let native = !photo.pdf && viewer.fit.needs_original();
        let show_strip = !viewer.slideshow_mode && self.enabled(Feature::DocumentPageThumbnails);
        let limit = if native {
            ctx.input(|input| input.max_texture_side.clamp(1, 32768)) as u32
        } else {
            0
        };
        self.document_viewer.open(key, photo.path.clone());
        self.document_viewer.update(ctx, show_strip, limit);
    }

    pub(super) fn document_page(&self, index: usize) -> Option<PageView> {
        let doc = self.document_viewer.current.as_ref().filter(|doc| {
            doc.key.folder == self.folder_ticket && doc.key.index == index && doc.page > 0
        })?;
        Some(PageView {
            number: doc.page + 1,
            full: doc.full.as_ref().and_then(Option::as_ref).cloned(),
            native: doc.native.as_ref().and_then(Option::as_ref).cloned(),
            thumbnail: doc
                .thumbnails
                .get(&doc.page)
                .and_then(Option::as_ref)
                .cloned(),
            failed: doc.full.as_ref().is_some_and(Option::is_none),
            native_failed: doc.native.as_ref().is_some_and(Option::is_none),
        })
    }

    pub(super) fn change_document_page(&mut self, ctx: &Context, direction: i32) {
        let Some(viewer) = self.viewer.as_ref().filter(|viewer| !viewer.slideshow_mode) else {
            return;
        };
        let index = viewer.sequence[viewer.position];
        if let Some(doc) = self
            .document_viewer
            .current
            .as_mut()
            .filter(|doc| doc.key.folder == self.folder_ticket && doc.key.index == index)
            && doc.jump(doc.page.saturating_add_signed(direction))
        {
            self.document_changed_page(ctx);
        }
    }

    fn document_changed_page(&mut self, ctx: &Context) {
        if let Some(viewer) = &mut self.viewer {
            viewer.pan = Vec2::ZERO;
        }
        ctx.request_repaint();
    }

    pub(super) fn document_controls(&mut self, ui: &mut Ui, index: usize) {
        let show_thumbs = self.enabled(Feature::DocumentPageThumbnails);
        let previous_key = self.shortcut_hint(crate::shortcuts::Action::PreviousPage);
        let next_key = self.shortcut_hint(crate::shortcuts::Action::NextPage);
        let Some(doc) = self
            .document_viewer
            .current
            .as_mut()
            .filter(|doc| doc.key.folder == self.folder_ticket && doc.key.index == index)
        else {
            return;
        };
        let total = match &doc.count {
            Some(Ok(count)) if *count > 1 => *count,
            Some(Err(error)) => {
                if self.photos[index].pdf {
                    ui.label(RichText::new(error).color(accent_color()));
                }
                return;
            }
            _ => return,
        };
        let mut target = doc.page;
        egui::Frame::new()
            .fill(chrome_fill())
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(doc.page > 0, egui::Button::new("前のページ"))
                        .on_hover_text(previous_key)
                        .clicked()
                    {
                        target = doc.page - 1;
                    }
                    let mut number = target + 1;
                    ui.label("ページ");
                    let page = ui.add(
                        egui::DragValue::new(&mut number)
                            .range(1..=total)
                            .update_while_editing(false),
                    );
                    self.keyboard_editing |= page.has_focus();
                    if page.changed() {
                        target = number - 1;
                    }
                    ui.label(format!("/ {total}"));
                    if ui
                        .add_enabled(doc.page + 1 < total, egui::Button::new("次のページ"))
                        .on_hover_text(next_key)
                        .clicked()
                    {
                        target = doc.page + 1;
                    }
                    if show_thumbs {
                        ui.toggle_value(&mut doc.show_thumbnails, "ページ一覧");
                    }
                });
                if show_thumbs && doc.show_thumbnails {
                    ui.add_space(4.0);
                    if let Some(clicked) = doc.strip(ui, total) {
                        target = clicked;
                    }
                }
            });
        if doc.jump(target) {
            self.document_changed_page(ui.ctx());
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_document_page(&mut self, ctx: &Context, index: usize, number: u32) {
        if let Some(doc) = self
            .document_viewer
            .current
            .as_mut()
            .filter(|doc| doc.key.folder == self.folder_ticket && doc.key.index == index)
            && doc.jump(number.saturating_sub(1))
        {
            self.document_changed_page(ctx);
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn document_strip_ready(&self, index: usize) -> bool {
        self.document_viewer.current.as_ref().is_some_and(|doc| {
            doc.key.folder == self.folder_ticket
                && doc.key.index == index
                && doc.thumbnails.get(&0).is_some_and(Option::is_some)
                && doc.thumbnails.get(&doc.page).is_some_and(Option::is_some)
                && doc.full.as_ref().is_some_and(Option::is_some)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::{self, Recipe};
    use image::{Rgba, RgbaImage};

    #[test]
    fn file_viewer_reads_the_second_tiff_page_and_resets_when_it_changes_files() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("input");
        std::fs::create_dir(&input).unwrap();
        let red = input.join("赤.png");
        let blue = input.join("青.png");
        RgbaImage::from_pixel(140, 70, Rgba([220, 40, 30, 255]))
            .save(&red)
            .unwrap();
        RgbaImage::from_pixel(60, 120, Rgba([40, 90, 210, 255]))
            .save(&blue)
            .unwrap();
        let first = temp.path().join("01-写真.tiff");
        let second = temp.path().join("02-資料.pdf");
        for (format, path) in [(Format::Tiff, &first), (Format::Pdf, &second)] {
            documents::create(
                Recipe {
                    format,
                    ..Recipe::default()
                },
                &[red.clone(), blue.clone()],
                path,
                |_| true,
            )
            .unwrap();
        }
        let mut app = Browser::with_state(&ctx, Some(first), Some(temp.path().join("state")));
        let update = |app: &mut Browser, until: fn(&Browser) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !until(app) && Instant::now() < deadline {
                app.scan_updates(&ctx);
                app.update_document(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(until(app));
        };
        let count_ready = |app: &Browser| {
            app.document_viewer
                .current
                .as_ref()
                .is_some_and(|doc| matches!(doc.count, Some(Ok(2))))
        };
        update(&mut app, count_ready);
        let index = app.viewer.as_ref().unwrap().sequence[0];
        let viewport = Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 420.0));
        let prepared = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ui| {
                app.document_controls(ui, index);
            },
        );
        let page = prepared
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .into_iter()
            .find_map(|(id, info)| (info.label() == Some("2ページ")).then_some(id))
            .unwrap();
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(viewport),
                events: vec![egui::Event::AccessKitActionRequest(
                    egui::accesskit::ActionRequest {
                        action: egui::accesskit::Action::Click,
                        target_tree: egui::accesskit::TreeId::ROOT,
                        target_node: page,
                        data: None,
                    },
                )],
                ..Default::default()
            },
            |ui| app.document_controls(ui, index),
        );
        update(&mut app, |app| {
            app.document_viewer
                .current
                .as_ref()
                .is_some_and(|doc| doc.page == 1 && doc.full.as_ref().is_some_and(Option::is_some))
        });
        assert_eq!(
            app.document_page(index).unwrap().full.unwrap().size(),
            [60, 120]
        );
        app.viewer.as_mut().unwrap().fit = FitMode::Pixels;
        update(&mut app, |app| {
            app.document_viewer
                .current
                .as_ref()
                .is_some_and(|doc| doc.native.as_ref().is_some_and(Option::is_some))
        });
        assert_eq!(
            app.document_page(index).unwrap().native.unwrap().size(),
            [60, 120]
        );
        app.step(1, false);
        app.update_document(&ctx);
        update(&mut app, count_ready);
        let doc = app.document_viewer.current.as_ref().unwrap();
        assert_eq!(doc.page, 0);
        assert_eq!(doc.path.as_ref(), second.as_path());
        assert!(app.photos[doc.key.index].pdf);
    }
}
