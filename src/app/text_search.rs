use super::*;
use crate::ocr::{self, Hit};

#[derive(Default)]
pub(super) struct TextSearch {
    pub(super) open: bool,
    query: String,
    selected_only: bool,
    task: Option<ocr::Search>,
    progress: Option<ocr::Progress>,
    hits: Vec<Hit>,
    pub(super) filter: Option<BTreeSet<usize>>,
    shown: Option<Hit>,
}

impl Browser {
    pub(super) fn text_search_reset(&mut self) {
        self.ocr.task = None;
        self.ocr.progress = None;
        self.ocr.hits.clear();
        self.ocr.filter = None;
        self.ocr.shown = None;
    }

    pub(super) fn text_search_updates(&mut self, ctx: &Context) {
        if !self.enabled(Feature::OcrSearch) {
            if self.ocr.task.is_some() || self.ocr.filter.is_some() {
                self.text_search_reset();
                self.sort_and_filter();
            }
            return;
        }
        let Some(task) = &self.ocr.task else { return };
        for _ in 0..4 {
            match task.events.try_recv() {
                Ok(mut update) => {
                    let finished = update.finished;
                    self.ocr.hits.append(&mut update.hits);
                    self.ocr.progress = Some(update);
                    ctx.request_repaint();
                    if finished {
                        self.ocr.task = None;
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.ocr.task = None;
                    break;
                }
            }
        }
    }

    pub(super) fn text_search_ui(&mut self, ctx: &Context) {
        if !self.ocr.open || !self.enabled(Feature::OcrSearch) {
            return;
        }
        let mut open = true;
        let mut start = false;
        let mut stop = false;
        let mut filter_change = None;
        let mut view = None;
        egui::Window::new("画像の文字を検索")
            .open(&mut open)
            .default_width(590.0)
            .show(ctx, |ui| {
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.ocr.query)
                        .desired_width(f32::INFINITY)
                        .hint_text("探したい文字を入力"),
                );
                self.keyboard_editing |= input.has_focus();
                ui.horizontal_wrapped(|ui| {
                    let saved = self.settings.ocr_locale;
                    egui::ComboBox::from_label("認識する言語")
                        .selected_text(saved.label())
                        .show_ui(ui, |ui| {
                            for choice in ocr::Locale::CHOICES {
                                ui.selectable_value(
                                    &mut self.settings.ocr_locale,
                                    choice,
                                    choice.label(),
                                );
                            }
                        });
                    if self.settings.ocr_locale != saved {
                        self.persist();
                    }
                    ui.checkbox(&mut self.ocr.selected_only, "選択した画像だけ");
                    if self.ocr.task.is_some() {
                        stop = ui.button("中止").clicked();
                    } else {
                        start = ui
                            .add_enabled(
                                !self.ocr.query.trim().is_empty() && !self.order.is_empty(),
                                egui::Button::new("検索"),
                            )
                            .clicked()
                            || !self.ocr.query.trim().is_empty()
                                && input.lost_focus()
                                && ui.input(|input| input.key_pressed(Key::Enter));
                    }
                });
                if let Some(progress) = &self.ocr.progress {
                    ui.label(format!(
                        "{} / {} 件を確認 · {} 件に一致",
                        progress.examined,
                        progress.total,
                        self.ocr.hits.len()
                    ));
                    if progress.unread > 0 {
                        ui.label(
                            RichText::new(format!("読み取れなかった画像 {} 件", progress.unread))
                                .color(muted_text()),
                        );
                    }
                    if let Some(error) = &progress.error {
                        ui.label(RichText::new(error).color(accent_color()));
                    }
                    if progress.finished && progress.error.is_none() {
                        let mut filtered = self.ocr.filter.is_some();
                        if ui
                            .checkbox(&mut filtered, "一致したファイルだけを一覧に表示")
                            .changed()
                        {
                            filter_change = Some(filtered);
                        }
                    }
                }
                egui::ScrollArea::vertical().max_height(360.0).show_rows(
                    ui,
                    42.0,
                    self.ocr.hits.len(),
                    |ui, visible| {
                        for hit in &self.ocr.hits[visible] {
                            if ui
                                .add(egui::Button::new(&self.photos[hit.index].name).truncate())
                                .clicked()
                            {
                                view = Some(hit.clone());
                            }
                            ui.add(
                                egui::Label::new(RichText::new(&hit.excerpt).color(muted_text()))
                                    .truncate(),
                            );
                        }
                    },
                );
            });
        self.ocr.open = open;
        if stop || !open {
            self.ocr.task = None;
        }
        if let Some(filtered) = filter_change {
            self.ocr.filter = filtered.then(|| self.ocr.hits.iter().map(|hit| hit.index).collect());
            self.sort_and_filter();
        }
        if let Some(hit) = view {
            self.open_text_hit(hit);
        }
        if start {
            self.start_text_search(ctx);
        }
    }

    fn start_text_search(&mut self, ctx: &Context) {
        self.ocr.filter = None;
        self.sort_and_filter();
        let files: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|index| !self.ocr.selected_only || self.selected.contains(index))
            .filter(|&index| self.photos[index].is_still())
            .map(|index| (index, Arc::clone(&self.photos[index].path)))
            .collect();
        self.ocr.hits.clear();
        self.ocr.progress = Some(ocr::Progress {
            total: files.len(),
            ..Default::default()
        });
        let cache = if self.enabled(Feature::OcrCache) {
            self.state.clone()
        } else {
            None
        };
        self.ocr.task = Some(ocr::start(
            files,
            self.ocr.query.clone(),
            self.settings.ocr_locale,
            cache,
            ctx,
        ));
    }

    fn open_text_hit(&mut self, hit: Hit) {
        if let Some(position) = self.order.iter().position(|&index| index == hit.index) {
            self.ocr.shown = Some(hit);
            self.open_photo(position);
            if self.viewer.is_some() {
                self.ocr.open = false;
            }
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_text_search(&mut self, ctx: &Context) {
        if self.probe.is_some()
            && self.changes.is_none()
            && !self.order.is_empty()
            && self.ocr.progress.is_none()
        {
            if let Some(query) = crate::qa::text_search() {
                self.ocr.open = true;
                self.ocr.query = query;
                self.ocr.selected_only = false;
                self.start_text_search(ctx);
            }
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn text_search_ready(&self) -> bool {
        self.ocr
            .progress
            .as_ref()
            .is_some_and(|progress| progress.finished)
            && !self.ocr.hits.is_empty()
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_open_text_result(&mut self) {
        if let Some(hit) = self.ocr.hits.first().cloned() {
            self.open_text_hit(hit);
        }
    }

    pub(super) fn text_highlight(&self, ui: &Ui, index: usize, area: Rect, image: Rect, turns: u8) {
        if !self.enabled(Feature::OcrHighlight) {
            return;
        }
        if let Some(hit) = self.ocr.shown.as_ref().filter(|hit| hit.index == index) {
            let painter = ui.painter().with_clip_rect(area);
            let project = |x, y| {
                let (x, y) = match turns {
                    1 => (1.0 - y, x),
                    2 => (1.0 - x, 1.0 - y),
                    3 => (y, 1.0 - x),
                    _ => (x, y),
                };
                image.min + vec2(x * image.width(), y * image.height())
            };
            for &[x, y, right, bottom] in &hit.bounds {
                let rect = Rect::from_two_pos(project(x, y), project(right, bottom));
                painter.rect_filled(rect, 2.0, Color32::from_rgba_unmultiplied(255, 184, 58, 65));
                painter.rect_stroke(
                    rect,
                    2.0,
                    Stroke::new(1.5, accent_color()),
                    StrokeKind::Inside,
                );
            }
        }
    }
}
