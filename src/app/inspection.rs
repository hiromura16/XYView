use super::*;
use image::{Rgba, RgbaImage};
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct Inspection {
    pending: Option<Receiver<ResultFrame>>,
    ready: Option<(u64, usize, Option<Histogram>)>,
    overlay: Option<TextureHandle>,
}

struct ResultFrame {
    folder: u64,
    index: usize,
    values: Option<(Histogram, RgbaImage)>,
}

struct Histogram {
    channels: [[u32; 256]; 4],
    dark: u32,
    bright: u32,
    count: u32,
}

impl Histogram {
    fn measure(pixels: &RgbaImage) -> (Self, RgbaImage) {
        let mut stats = Self {
            channels: [[0; 256]; 4],
            dark: 0,
            bright: 0,
            count: 0,
        };
        let mask = RgbaImage::from_fn(pixels.width(), pixels.height(), |x, y| {
            let [red, green, blue, alpha] = pixels.get_pixel(x, y).0;
            if alpha == 0 {
                return Rgba([0, 0, 0, 0]);
            }
            let luma = (u32::from(red) * 77 + u32::from(green) * 150 + u32::from(blue) * 29) >> 8;
            for (channel, value) in [red, green, blue, luma as u8].into_iter().enumerate() {
                stats.channels[channel][usize::from(value)] += 1;
            }
            stats.count += 1;
            if luma >= 253 {
                stats.bright += 1;
                Rgba([247, 81, 80, 137])
            } else if luma <= 2 {
                stats.dark += 1;
                Rgba([71, 145, 246, 154])
            } else {
                Rgba([0, 0, 0, 0])
            }
        });
        (stats, mask)
    }
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn histogram_ready(&self) -> bool {
        self.inspection
            .ready
            .as_ref()
            .is_some_and(|(_, _, stats)| stats.is_some())
    }

    pub(super) fn histogram_visible(&self) -> bool {
        self.enabled(Feature::Histogram) && self.settings.histogram_visible
    }

    pub(super) fn clip_visible(&self) -> bool {
        self.enabled(Feature::ClippingWarnings) && self.settings.clip_visible
    }

    pub(super) fn inspect_photo(&mut self, ctx: &Context, index: usize) {
        let folder = self.folder_ticket;
        if let Some(pending) = &self.inspection.pending {
            match pending.try_recv() {
                Ok(result) => {
                    self.inspection.pending = None;
                    if result.folder == folder && result.index == index {
                        let (values, overlay) = result.values.unzip();
                        self.inspection.ready = Some((folder, index, values));
                        self.inspection.overlay = overlay.map(|image| {
                            ctx.load_texture(
                                "preview-clipping",
                                egui::ColorImage::from_rgba_unmultiplied(
                                    [image.width() as usize, image.height() as usize],
                                    image.as_raw(),
                                ),
                                egui::TextureOptions::NEAREST,
                            )
                        });
                    }
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.inspection.pending = None,
            }
        }
        if self
            .inspection
            .ready
            .as_ref()
            .is_some_and(|&(ticket, photo, _)| ticket == folder && photo == index)
        {
            return;
        }
        let photo = &self.photos[index];
        let path = Arc::clone(&photo.path);
        let raw = photo.raw;
        let (send, receive) = mpsc::sync_channel(1);
        self.inspection.pending = Some(receive);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let decoder = photos::Decoder::new();
            let picture = if raw {
                decoder.raw(&path, 384, true)
            } else {
                decoder.read(&path, 384)
            };
            let _ = send.send(ResultFrame {
                folder,
                index,
                values: picture.as_ref().map(Histogram::measure),
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn draw_clipping(&self, ui: &Ui, index: usize, rect: Rect) {
        if self.clip_visible()
            && self
                .inspection
                .ready
                .as_ref()
                .is_some_and(|&(ticket, photo, _)| ticket == self.folder_ticket && photo == index)
        {
            if let Some(texture) = &self.inspection.overlay {
                ui.painter().image(
                    texture.id(),
                    rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
    }

    pub(super) fn histogram_ui(&mut self, ui: &mut Ui, index: usize) {
        ui.separator();
        let close = ui
            .horizontal(|ui| {
                ui.strong("ヒストグラム");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.small_button("隠す").clicked()
                })
                .inner
            })
            .inner;
        if close {
            self.settings.histogram_visible = false;
            self.persist();
            return;
        }
        let adjust = self.enabled(Feature::HistogramScale);
        let warn = self.clip_visible();
        let initial = (
            self.settings.histogram_luma,
            self.settings.histogram_log,
            self.settings.histogram_trim,
        );
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.settings.histogram_luma, false, "RGB");
            ui.selectable_value(&mut self.settings.histogram_luma, true, "輝度");
            if adjust {
                ui.checkbox(&mut self.settings.histogram_log, "対数");
                ui.checkbox(&mut self.settings.histogram_trim, "両端を除く");
            }
        });
        let current = (
            self.settings.histogram_luma,
            self.settings.histogram_log,
            self.settings.histogram_trim,
        );
        if initial != current {
            self.persist();
        }
        let Some((_, _, stats)) = self
            .inspection
            .ready
            .as_ref()
            .filter(|&&(ticket, photo, _)| ticket == self.folder_ticket && photo == index)
        else {
            ui.spinner();
            return;
        };
        let Some(stats) = stats.as_ref() else {
            ui.label("ヒストグラムを取得できません");
            return;
        };
        let height = (ui.available_height() - if warn { 20.0 } else { 0.0 }).clamp(44.0, 116.0);
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(area, 4.0, surface_fill());
        for position in [0.25, 0.5, 0.75] {
            let x = area.left() + position * area.width();
            painter.line_segment(
                [pos2(x, area.top()), pos2(x, area.bottom())],
                Stroke::new(1.0, panel_border()),
            );
        }
        let channels: &[usize] = if current.0 { &[3] } else { &[0, 1, 2] };
        let bins = if adjust && current.2 { 1..255 } else { 0..256 };
        let max = channels
            .iter()
            .map(|&channel| {
                stats.channels[channel][bins.clone()]
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(1)
            .max(1) as f32;
        let colors = [
            Color32::from_rgb(245, 104, 117),
            Color32::from_rgb(110, 222, 151),
            Color32::from_rgb(100, 173, 255),
            text_ink(),
        ];
        for &channel in channels {
            let points = bins
                .clone()
                .map(|bin| {
                    let count = stats.channels[channel][bin] as f32;
                    let level = if adjust && current.1 {
                        count.ln_1p() / max.ln_1p()
                    } else {
                        count / max
                    };
                    pos2(
                        area.left() + bin as f32 * area.width() / 255.0,
                        area.bottom() - level * (area.height() - 3.0),
                    )
                })
                .collect();
            painter.add(egui::Shape::line(points, Stroke::new(1.3, colors[channel])));
        }
        if warn && stats.count > 0 {
            ui.label(format!(
                "黒つぶれ {:.1}%  ·  白飛び {:.1}%",
                100.0 * f64::from(stats.dark) / f64::from(stats.count),
                100.0 * f64::from(stats.bright) / f64::from(stats.count),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_four_channels_and_marks_only_extreme_visible_pixels() {
        let samples = [
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [84, 186, 22, 255],
            [255, 255, 255, 0],
        ];
        let pixels = RgbaImage::from_fn(4, 1, |x, _| Rgba(samples[x as usize]));
        let (stats, overlay) = Histogram::measure(&pixels);
        assert_eq!((stats.count, stats.dark, stats.bright), (3, 1, 1));
        assert_eq!(stats.channels[0][84], 1);
        assert_eq!(stats.channels[1][186], 1);
        assert_eq!(stats.channels[2][22], 1);
        assert_eq!(stats.channels[3][255], 1);
        assert_ne!(overlay.get_pixel(0, 0).0[3], 0);
        assert_ne!(overlay.get_pixel(1, 0).0[3], 0);
        assert_eq!(overlay.get_pixel(2, 0).0[3], 0);
        assert_eq!(overlay.get_pixel(3, 0).0[3], 0);
    }
}
