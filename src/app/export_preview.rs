use super::*;
use crate::edits::Crop;
use crate::export::{self, Encoding, Format, PngCompression, Recipe, TiffCompression};
use image::{DynamicImage, ImageReader, RgbaImage};
use std::io::BufReader;
use std::sync::mpsc;

#[derive(Clone)]
pub(super) enum ImageSource {
    File(PathBuf),
    Editor {
        pixels: Arc<RgbaImage>,
        region: Option<Crop>,
    },
    #[cfg(windows)]
    Batch {
        path: PathBuf,
        edits: Vec<crate::edits::Edit>,
        metadata: crate::metadata_write::ExportMetadata,
    },
}

impl PartialEq for ImageSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(a), Self::File(b)) => a == b,
            (
                Self::Editor {
                    pixels: a,
                    region: r,
                },
                Self::Editor {
                    pixels: b,
                    region: s,
                },
            ) => Arc::ptr_eq(a, b) && r == s,
            #[cfg(windows)]
            (
                Self::Batch {
                    path: a,
                    edits: b,
                    metadata: c,
                },
                Self::Batch {
                    path: d,
                    edits: e,
                    metadata: f,
                },
            ) => a == d && b == e && c == f,
            _ => false,
        }
    }
}

#[derive(PartialEq)]
struct Request {
    source: ImageSource,
    recipe: Recipe,
    detail: bool,
}

struct ResultFrame {
    before: egui::ColorImage,
    after: egui::ColorImage,
    bytes: u64,
    size: (u32, u32),
}

struct Preview {
    before: TextureHandle,
    after: TextureHandle,
    bytes: u64,
    size: (u32, u32),
}

#[derive(Default)]
pub(super) struct Panel {
    enabled: bool,
    detail: bool,
    current: Option<Request>,
    serial: u64,
    next: Option<Instant>,
    running: Option<(u64, Receiver<Result<ResultFrame, String>>)>,
    result: Option<Result<Preview, String>>,
}

impl Panel {
    #[cfg(feature = "qa")]
    pub(super) fn verify(&mut self) {
        self.enabled = true;
        self.detail = true;
    }

    #[cfg(feature = "qa")]
    pub(super) fn verified_size(&self) -> Option<u64> {
        self.result
            .as_ref()?
            .as_ref()
            .ok()
            .map(|preview| preview.bytes)
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        source: Option<ImageSource>,
        recipe: Recipe,
        checkerboard: egui::TextureId,
    ) {
        ui.horizontal(|ui| {
            ui.add_enabled(
                source.is_some(),
                egui::Checkbox::new(&mut self.enabled, "保存前の画質とファイルサイズを確認"),
            );
            if self.enabled && source.is_some() {
                ui.checkbox(&mut self.detail, "中央を拡大");
            }
        });
        let Some(source) = source.filter(|_| self.enabled) else {
            self.invalidate();
            return;
        };
        let ctx = ui.ctx().clone();
        let request = Request {
            source,
            recipe,
            detail: self.detail,
        };
        let now = Instant::now();
        if self.current.as_ref() != Some(&request) {
            self.current = Some(request);
            self.queue(now);
        }
        if ui.small_button("再計算").clicked() {
            self.queue(now);
        }
        if let Some((serial, receive)) = &self.running
            && let Some(result) = completed(receive)
        {
            if *serial == self.serial {
                self.result = Some(result.map(|frame| Preview {
                    before: ctx.load_texture(
                        "encoding-preview-before",
                        frame.before,
                        egui::TextureOptions::LINEAR,
                    ),
                    after: ctx.load_texture(
                        "encoding-preview-after",
                        frame.after,
                        egui::TextureOptions::LINEAR,
                    ),
                    bytes: frame.bytes,
                    size: frame.size,
                }));
            }
            self.running = None;
        }
        if let Some(when) = self.next
            && self.running.is_none()
        {
            if let Some(delay) = when.checked_duration_since(now) {
                ctx.request_repaint_after(delay);
            } else if let Some(request) = &self.current {
                let source = request.source.clone();
                let (recipe, detail) = (request.recipe, request.detail);
                self.next = None;
                let (send, receive) = mpsc::sync_channel(1);
                let repaint = ctx.clone();
                self.running = Some((self.serial, receive));
                std::thread::spawn(move || {
                    let _ = send.send(render(source, recipe, detail));
                    repaint.request_repaint();
                });
            }
        }
        let mut visible = self.enabled;
        let screen = ctx.content_rect();
        let controls = ui.min_rect();
        let right_space = screen.right() - controls.right() - 24.0;
        let left_space = controls.left() - screen.left() - 24.0;
        let (preview_pos, preview_width) = if right_space >= 260.0 {
            (
                pos2(controls.right() + 14.0, controls.top()),
                right_space.min(450.0),
            )
        } else if left_space >= 260.0 {
            let width = left_space.min(450.0);
            (pos2(controls.left() - width - 14.0, controls.top()), width)
        } else {
            (
                pos2(
                    controls.left() + 14.0,
                    (controls.top() + 45.0).min(screen.bottom() - 255.0),
                ),
                screen.width().min(450.0),
            )
        };
        egui::Window::new("保存前プレビュー")
            .id(ui.scope_id().with("encode-preview"))
            .default_width(preview_width)
            .default_pos(preview_pos)
            .open(&mut visible)
            .show(&ctx, |ui| match &self.result {
                None => {
                    ui.spinner();
                }
                Some(Err(error)) => {
                    ui.label(RichText::new(error).color(accent_color()));
                }
                Some(Ok(preview)) => {
                    let (width, height) = preview.size;
                    ui.label(format!(
                        "{} · {} バイト · {width} × {height} px",
                        recipe.format.label(),
                        grouped(preview.bytes),
                    ));
                    let width =
                        (ui.available_width() - ui.spacing().item_spacing.x).max(80.0) / 2.0;
                    ui.horizontal_top(|ui| {
                        for (label, texture) in
                            [("保存前", &preview.before), ("保存後", &preview.after)]
                        {
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                ui.label(label);
                                let size = texture.size_vec2();
                                let scale = (width / size.x).min(205.0 / size.y).min(1.0);
                                let (rect, _) =
                                    ui.allocate_exact_size(size * scale, Sense::hover());
                                ui.painter().image(
                                    checkerboard,
                                    rect,
                                    Rect::from_min_size(pos2(0.0, 0.0), rect.size() / 18.0),
                                    Color32::WHITE,
                                );
                                ui.painter().image(
                                    texture.id(),
                                    rect,
                                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            });
                        }
                    });
                }
            });
        self.enabled = visible;
    }

    fn queue(&mut self, now: Instant) {
        self.serial = self.serial.wrapping_add(1);
        self.next = Some(now + Duration::from_millis(190));
        self.result = None;
    }

    pub(super) fn invalidate(&mut self) {
        self.current = None;
        self.next = None;
        self.result = None;
        if let Some((_, receive)) = &self.running
            && completed(receive).is_some()
        {
            self.running = None;
        }
    }
}

fn completed(
    receive: &Receiver<Result<ResultFrame, String>>,
) -> Option<Result<ResultFrame, String>> {
    match receive.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("プレビューを作成できませんでした".into())),
    }
}

fn render(source: ImageSource, recipe: Recipe, detail: bool) -> Result<ResultFrame, String> {
    let image = match &source {
        ImageSource::File(path) => {
            export::prepare_image(path, recipe).map_err(|error| error.to_string())?
        }
        ImageSource::Editor { pixels, region } => {
            let rgba = if let Some(region) = region {
                let [x, y, w, h] = region.bounds(pixels.width(), pixels.height());
                image::imageops::crop_imm(&**pixels, x, y, w, h).to_image()
            } else {
                (**pixels).clone()
            };
            DynamicImage::ImageRgba8(rgba)
        }
        #[cfg(windows)]
        ImageSource::Batch { path, edits, .. } => {
            DynamicImage::ImageRgba8(crate::batch_convert::apply(path, edits)?)
        }
    };
    let size = (image.width(), image.height());
    let mut encoded = tempfile::Builder::new()
        .suffix(&format!(".{}", recipe.format.extension()))
        .tempfile()
        .map_err(|error| error.to_string())?;
    export::write_image(&image, &mut encoded, recipe).map_err(|error| error.to_string())?;
    let encoded = encoded.into_temp_path();
    #[cfg(windows)]
    if let ImageSource::Batch { path, metadata, .. } = &source
        && metadata.enabled()
    {
        let program = crate::metadata_write::program().map_err(|error| error.to_string())?;
        metadata
            .copy(&program, path, &encoded)
            .map_err(|error| error.to_string())?;
    }
    let file = std::fs::File::open(&encoded).map_err(|error| error.to_string())?;
    let bytes = file.metadata().map_err(|error| error.to_string())?.len();
    let before = thumbnail(&image, detail);
    drop(image);
    let mut reader = ImageReader::with_format(BufReader::new(file), recipe.format.image_format());
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|error| error.to_string())?;
    let after = thumbnail(&decoded, detail);
    Ok(ResultFrame {
        before,
        after,
        bytes,
        size,
    })
}

fn thumbnail(image: &DynamicImage, detail: bool) -> egui::ColorImage {
    let rgba = if detail {
        let (w, h) = (image.width().min(420), image.height().min(320));
        image
            .crop_imm((image.width() - w) / 2, (image.height() - h) / 2, w, h)
            .into_rgba8()
    } else {
        image.thumbnail(820, 640).into_rgba8()
    };
    egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    )
}

fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut output = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            output.push(',');
        }
        output.push(digit);
    }
    output
}

pub(super) fn encoding_controls(
    ui: &mut Ui,
    format: Format,
    quality: &mut u8,
    encoding: &mut Encoding,
) {
    match format {
        Format::Jpeg => {
            ui.add(egui::Slider::new(quality, 1..=100).text("JPEG画質"));
        }
        Format::Png => {
            ui.horizontal_wrapped(|ui| {
                ui.label("PNG圧縮");
                for (mode, label) in [
                    (PngCompression::Fast, "速い"),
                    (PngCompression::Normal, "標準"),
                    (PngCompression::Best, "高圧縮"),
                ] {
                    ui.selectable_value(&mut encoding.png, mode, label);
                }
            });
        }
        Format::Tiff => {
            ui.horizontal_wrapped(|ui| {
                ui.label("TIFF圧縮");
                for (mode, label) in [
                    (TiffCompression::Uncompressed, "なし"),
                    (TiffCompression::Lzw, "LZW"),
                    (TiffCompression::Deflate, "Deflate"),
                    (TiffCompression::PackBits, "PackBits"),
                ] {
                    ui.selectable_value(&mut encoding.tiff, mode, label);
                }
            });
        }
        Format::Bmp => {}
        Format::Webp => {
            ui.horizontal_wrapped(|ui| {
                ui.label("WebP");
                ui.selectable_value(&mut encoding.webp_lossless, true, "可逆圧縮");
                ui.selectable_value(&mut encoding.webp_lossless, false, "非可逆圧縮");
            });
            if !encoding.webp_lossless {
                ui.add(egui::Slider::new(&mut encoding.webp_quality, 1..=100).text("WebP画質"));
            }
        }
    }
}

pub(super) fn alpha_controls(ui: &mut Ui, format: Option<Format>, encoding: &mut Encoding) {
    if format == Some(Format::Jpeg) {
        ui.label("JPEGでは透明部分を白背景に合成します");
    } else {
        ui.checkbox(&mut encoding.flatten_alpha, "透明部分を白背景に合成")
            .on_hover_text("オフの場合、対応する形式と色深度で透明度を保持します。");
    }
}

pub(super) fn color_depth_controls(
    ui: &mut Ui,
    format: Format,
    encoding: &mut Encoding,
    alpha: bool,
) {
    use export::ColorDepth;
    let flatten = alpha && encoding.flatten_alpha && format != Format::Jpeg;
    let depth = if flatten {
        encoding.depth.without_alpha()
    } else {
        encoding.depth
    };
    let selected = if depth.supported(format) {
        depth
    } else {
        ColorDepth::Original
    };
    egui::ComboBox::from_label("色深度")
        .selected_text(selected.label())
        .show_ui(ui, |ui| {
            for depth in ColorDepth::ALL.into_iter().filter(|depth| {
                depth.supported(format) && (!flatten || *depth == depth.without_alpha())
            }) {
                if ui
                    .selectable_label(depth == selected, depth.label())
                    .clicked()
                {
                    encoding.depth = depth;
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_uses_the_bytes_saved_for_the_same_editor_region() {
        let pixels = Arc::new(RgbaImage::from_fn(90, 60, |x, y| {
            image::Rgba([(x * 13) as u8, (y * 21) as u8, ((x + y) * 9) as u8, 255])
        }));
        let region = Crop {
            left: 0.1,
            right: 0.8,
            top: 0.2,
            bottom: 0.9,
        };
        let source = ImageSource::Editor {
            pixels: Arc::clone(&pixels),
            region: Some(region.clone()),
        };
        let recipe = Recipe {
            format: Format::Jpeg,
            quality: 22,
            ..Default::default()
        };
        let preview = render(source.clone(), recipe, false).unwrap();
        let [x, y, w, h] = region.bounds(pixels.width(), pixels.height());
        let image =
            DynamicImage::ImageRgba8(image::imageops::crop_imm(&*pixels, x, y, w, h).to_image());
        let mut file = tempfile::NamedTempFile::new().unwrap();
        export::write_image(&image, &mut file, recipe).unwrap();
        assert_eq!(preview.size, (w, h));
        assert_eq!(preview.bytes, file.as_file().metadata().unwrap().len());
        assert_ne!(preview.before.pixels, preview.after.pixels);
        let high_quality = render(
            source,
            Recipe {
                quality: 97,
                ..recipe
            },
            false,
        )
        .unwrap();
        assert!(high_quality.bytes > preview.bytes);
    }
}
