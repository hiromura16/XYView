use image::{DynamicImage, Rgba, RgbaImage, imageops};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod drawing;
mod filters;
mod regions;
mod tones;
pub use drawing::{DrawPoint, DrawShape, Drawing, Geometry, ShapeKind, ShapeStyle};
pub use filters::{EdgeMode, FrameStyle, NoiseMode, PictureFrame};
pub use regions::{AlphaMode, CropSize, FixedCrop};
pub(crate) use tones::CURVE_POINTS;

pub const MAX_EDGE: u32 = 16_384;
const MAX_PIXELS: u64 = 40_000_000;

pub fn read(path: &Path) -> Result<RgbaImage, String> {
    let decoder = crate::photos::Decoder::new();
    let (width, height) = decoder
        .dimensions(path)
        .ok_or("画像の大きさを読み込めません")?;
    check_size(width, height).map_err(|error| error.to_string())?;
    let edge = width.max(height);
    let image = if crate::catalog::is_raw(path) {
        crate::raw::develop_original(path, edge)
    } else {
        decoder.read(path, edge.saturating_add(1))
    };
    image.ok_or_else(|| "画像を読み込めませんでした".into())
}

#[derive(Clone, Copy, Deserialize, Serialize, Default, PartialEq, Eq)]
pub enum Resample {
    Nearest,
    Linear,
    #[default]
    Lanczos,
}

impl Resample {
    pub const ALL: [Self; 3] = [Self::Nearest, Self::Linear, Self::Lanczos];

    pub fn label(self) -> &'static str {
        match self {
            Self::Nearest => "最近傍",
            Self::Linear => "線形",
            Self::Lanczos => "Lanczos",
        }
    }

    fn filter(self) -> imageops::FilterType {
        match self {
            Self::Nearest => imageops::FilterType::Nearest,
            Self::Linear => imageops::FilterType::Triangle,
            Self::Lanczos => imageops::FilterType::Lanczos3,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, Default, PartialEq, Eq)]
pub enum ResizeMode {
    #[default]
    Fit,
    Fill,
    Stretch,
    LongEdge,
    ShortEdge,
}

impl ResizeMode {
    pub const ALL: [Self; 5] = [
        Self::Fit,
        Self::Fill,
        Self::Stretch,
        Self::LongEdge,
        Self::ShortEdge,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fit => "枠に収める",
            Self::Fill => "枠を埋める",
            Self::Stretch => "指定幅・高さに変形",
            Self::LongEdge => "長辺を指定",
            Self::ShortEdge => "短辺を指定",
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, Default, PartialEq, Eq)]
pub enum ColorMode {
    #[default]
    Original,
    Gray,
    BlackWhite,
    Invert,
    Sepia,
}

impl ColorMode {
    pub const ALL: [Self; 5] = [
        Self::Original,
        Self::Gray,
        Self::BlackWhite,
        Self::Invert,
        Self::Sepia,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "カラー",
            Self::Gray => "グレースケール",
            Self::BlackWhite => "白黒二値",
            Self::Invert => "色反転",
            Self::Sepia => "セピア",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Crop {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Watermark {
    pub text: String,
    pub logo: Option<PathBuf>,
    pub use_logo: bool,
    pub size: u32,
    pub opacity: u8,
    pub margin: u32,
    pub position: [u8; 2],
    pub color: [u8; 3],
}

impl Default for Watermark {
    fn default() -> Self {
        Self {
            text: String::new(),
            logo: None,
            use_logo: false,
            size: 42,
            opacity: 60,
            margin: 20,
            position: [2, 2],
            color: [255; 3],
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub enum Edit {
    Orientation {
        degrees: f32,
        flip_x: bool,
        flip_y: bool,
    },
    Crop(Crop),
    FixedCrop(FixedCrop),
    Trim {
        tolerance: u8,
    },
    Resize {
        width: u32,
        height: u32,
        mode: ResizeMode,
        filter: Resample,
        shrink_only: bool,
        enlarge_only: bool,
    },
    Canvas {
        width: u32,
        height: u32,
        placement: [u8; 2],
        background: [u8; 4],
    },
    Tone {
        brightness: i32,
        contrast: f32,
        gamma: f32,
    },
    Color {
        hue: i32,
        saturation: f32,
        balance: [i16; 3],
    },
    Levels {
        black: u8,
        white: u8,
        automatic: bool,
    },
    Curves {
        values: [u8; 5],
    },
    AutoContrast {
        clip: f32,
    },
    WhiteBalance {
        warmth: f32,
        tint: f32,
    },
    ShadowsHighlights {
        shadows: f32,
        highlights: f32,
    },
    ColorMode {
        mode: ColorMode,
        threshold: u8,
    },
    Detail {
        blur: f32,
        sharpen: f32,
    },
    Denoise {
        mode: NoiseMode,
        radius: u8,
        sensitivity: u8,
        strength: u8,
    },
    Edges {
        mode: EdgeMode,
        threshold: u8,
        color: [u8; 3],
        strength: u8,
    },
    Border {
        pixels: u32,
        color: [u8; 4],
    },
    Frame(PictureFrame),
    Background {
        color: [u8; 3],
    },
    Alpha {
        mode: AlphaMode,
        color: [u8; 3],
        tolerance: u8,
        feather: u8,
    },
    RedEye {
        regions: Vec<Crop>,
        strength: u8,
    },
    Paste {
        #[serde(skip)]
        pixels: PastedPixels,
        left: f32,
        top: f32,
    },
    Watermark(Watermark),
    Draw(Drawing),
}

#[derive(Clone, Default)]
pub struct PastedPixels(pub Arc<RgbaImage>);

impl PartialEq for PastedPixels {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Edit {
    pub fn available() -> [Self; 24] {
        [
            Self::Orientation {
                degrees: 0.0,
                flip_x: false,
                flip_y: false,
            },
            Self::Crop(Crop::default()),
            Self::FixedCrop(FixedCrop::default()),
            Self::Trim { tolerance: 6 },
            Self::Resize {
                width: 1920,
                height: 1080,
                mode: ResizeMode::Fit,
                filter: Resample::Lanczos,
                shrink_only: true,
                enlarge_only: false,
            },
            Self::Canvas {
                width: 1920,
                height: 1080,
                placement: [1, 1],
                background: [255; 4],
            },
            Self::Tone {
                brightness: 0,
                contrast: 0.0,
                gamma: 1.0,
            },
            Self::Color {
                hue: 0,
                saturation: 1.0,
                balance: [0; 3],
            },
            Self::Levels {
                black: 0,
                white: 255,
                automatic: false,
            },
            Self::Curves {
                values: CURVE_POINTS,
            },
            Self::AutoContrast { clip: 0.5 },
            Self::WhiteBalance {
                warmth: 0.0,
                tint: 0.0,
            },
            Self::ShadowsHighlights {
                shadows: 0.0,
                highlights: 0.0,
            },
            Self::ColorMode {
                mode: ColorMode::Original,
                threshold: 128,
            },
            Self::Detail {
                blur: 0.0,
                sharpen: 0.0,
            },
            Self::Denoise {
                mode: NoiseMode::Smooth,
                radius: 2,
                sensitivity: 36,
                strength: 75,
            },
            Self::Edges {
                mode: EdgeMode::Monochrome,
                threshold: 20,
                color: [255, 255, 255],
                strength: 100,
            },
            Self::Border {
                pixels: 16,
                color: [255; 4],
            },
            Self::Frame(PictureFrame::default()),
            Self::Background { color: [255; 3] },
            Self::Alpha {
                mode: AlphaMode::ColorKey,
                color: [255; 3],
                tolerance: 8,
                feather: 16,
            },
            Self::RedEye {
                regions: Vec::new(),
                strength: 90,
            },
            Self::Watermark(Watermark::default()),
            Self::Draw(Drawing::default()),
        ]
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Orientation { .. } => "回転・反転",
            Self::Crop(_) => "切り抜き",
            Self::FixedCrop(_) => "切り抜き（比率・寸法指定）",
            Self::Trim { .. } => "余白を自動で除く",
            Self::Resize { .. } => "サイズ変更",
            Self::Canvas { .. } => "キャンバス",
            Self::Tone { .. } => "明るさ・コントラスト・ガンマ",
            Self::Color { .. } => "色相・彩度・色のバランス",
            Self::Levels { .. } => "レベル補正",
            Self::Curves { .. } => "トーンカーブ",
            Self::AutoContrast { .. } => "自動コントラスト",
            Self::WhiteBalance { .. } => "ホワイトバランス",
            Self::ShadowsHighlights { .. } => "シャドウ・ハイライト",
            Self::ColorMode { .. } => "白黒・色反転・セピア",
            Self::Detail { .. } => "シャープ・ぼかし",
            Self::Denoise { .. } => "ノイズ低減",
            Self::Edges { .. } => "輪郭抽出・重ね合わせ",
            Self::Border { .. } => "縁取り",
            Self::Frame(_) => "写真フレーム",
            Self::Background { .. } => "透明部分の背景と合成",
            Self::Alpha { .. } => "透明度を編集",
            Self::RedEye { .. } => "赤目補正",
            Self::Paste { .. } => "クリップボードの画像を重ねる",
            Self::Watermark(_) => "文字・画像の透かし",
            Self::Draw(_) => "線・図形・吹き出しを描く",
        }
    }

    pub fn apply(&self, mut image: RgbaImage) -> io::Result<RgbaImage> {
        match self {
            Self::Orientation {
                degrees,
                flip_x,
                flip_y,
            } => {
                image = rotate(image, *degrees)?;
                if *flip_x {
                    imageops::flip_horizontal_in_place(&mut image);
                }
                if *flip_y {
                    imageops::flip_vertical_in_place(&mut image);
                }
            }
            Self::Crop(region) => {
                let [x, y, w, h] = region.bounds(image.width(), image.height());
                image = imageops::crop_imm(&image, x, y, w, h).to_image();
            }
            Self::FixedCrop(region) => {
                let [x, y, w, h] = region.bounds(image.width(), image.height())?;
                image = imageops::crop_imm(&image, x, y, w, h).to_image();
            }
            Self::Trim { tolerance } => {
                image = trim(image, *tolerance);
            }
            Self::Resize {
                width,
                height,
                mode,
                filter,
                shrink_only,
                enlarge_only,
            } => {
                let (iw, ih) = image.dimensions();
                let (w, h) = resize_dimensions(iw, ih, *width, *height, *mode);
                if (*shrink_only && (w > iw || h > ih)) || (*enlarge_only && (w < iw || h < ih)) {
                    return Ok(image);
                }
                check_size(w, h)?;
                if *mode == ResizeMode::Fill {
                    image = crop_to_aspect(image, w, h);
                }
                image = imageops::resize(&image, w, h, filter.filter());
            }
            Self::Canvas {
                width,
                height,
                placement,
                background,
            } => {
                image = canvas(image, *width, *height, *placement, *background)?;
            }
            Self::Tone {
                brightness,
                contrast,
                gamma,
            } => {
                let contrast = ((100.0 + contrast.clamp(-100.0, 100.0)) / 100.0).powi(2);
                let mut tones = [0_u8; 256];
                for (index, tone) in tones.iter_mut().enumerate() {
                    let value =
                        ((index as f32 + *brightness as f32) / 255.0 - 0.5) * contrast + 0.5;
                    *tone = (value.clamp(0.0, 1.0).powf(1.0 / gamma.clamp(0.1, 10.0)) * 255.0)
                        .round() as u8;
                }
                map_rgb(&mut image, |rgb| rgb.map(|value| tones[value as usize]));
            }
            Self::Color {
                hue,
                saturation,
                balance,
            } => {
                if *hue != 0 {
                    image = DynamicImage::ImageRgba8(image).huerotate(*hue).into_rgba8();
                }
                map_rgb(&mut image, |rgb| {
                    let gray = f32::from(luma(rgb));
                    std::array::from_fn(|i| {
                        (gray + (f32::from(rgb[i]) - gray) * *saturation + f32::from(balance[i]))
                            .round()
                            .clamp(0.0, 255.0) as u8
                    })
                });
            }
            Self::Levels {
                black,
                white,
                automatic,
            } => {
                let (mut low, mut high) = (*black, *white);
                if *automatic {
                    low = 255;
                    high = 0;
                    for pixel in image.pixels().filter(|pixel| pixel[3] > 0) {
                        for &value in &pixel.0[..3] {
                            low = low.min(value);
                            high = high.max(value);
                        }
                    }
                }
                if high > low {
                    map_rgb(&mut image, |rgb| {
                        rgb.map(|v| {
                            (u16::from(v.clamp(low, high) - low) * 255 / u16::from(high - low))
                                as u8
                        })
                    });
                }
            }
            Self::Curves { values } => tones::curve(&mut image, values),
            Self::AutoContrast { clip } => tones::auto_contrast(&mut image, *clip),
            Self::WhiteBalance { warmth, tint } => tones::white_balance(&mut image, *warmth, *tint),
            Self::ShadowsHighlights {
                shadows,
                highlights,
            } => {
                tones::shadows_highlights(&mut image, *shadows, *highlights);
            }
            Self::ColorMode { mode, threshold } => match mode {
                ColorMode::Original => {}
                ColorMode::Gray => map_rgb(&mut image, |rgb| [luma(rgb); 3]),
                ColorMode::BlackWhite => map_rgb(&mut image, |rgb| {
                    [if luma(rgb) >= *threshold { 255 } else { 0 }; 3]
                }),
                ColorMode::Invert => map_rgb(&mut image, |rgb| rgb.map(|value| 255 - value)),
                ColorMode::Sepia => map_rgb(&mut image, |[r, g, b]| {
                    let [r, g, b] = [r, g, b].map(u32::from);
                    [
                        (393 * r + 769 * g + 189 * b),
                        (349 * r + 686 * g + 168 * b),
                        (272 * r + 534 * g + 131 * b),
                    ]
                    .map(|value| (value / 1000).min(255) as u8)
                }),
            },
            Self::Detail { blur, sharpen } => {
                if *blur > 0.0 {
                    image = imageops::blur(&image, blur.clamp(0.0, 12.0));
                }
                if *sharpen > 0.0 {
                    image = imageops::unsharpen(&image, sharpen.clamp(0.0, 8.0), 1);
                }
            }
            Self::Denoise {
                mode,
                radius,
                sensitivity,
                strength,
            } => {
                image = filters::denoise(image, *mode, *radius, *sensitivity, *strength);
            }
            Self::Edges {
                mode,
                threshold,
                color,
                strength,
            } => {
                image = filters::edges(&image, *mode, *threshold, *color, *strength);
            }
            Self::Border { pixels, color } => {
                let size = pixels.saturating_mul(2);
                let [w, h] = [image.width(), image.height()].map(|edge| edge.saturating_add(size));
                image = canvas(image, w, h, [1, 1], *color)?;
            }
            Self::Frame(options) => {
                image = filters::frame(&image, options)?;
            }
            Self::Background { color: [r, g, b] } => {
                let mut background =
                    RgbaImage::from_pixel(image.width(), image.height(), Rgba([*r, *g, *b, 255]));
                imageops::overlay(&mut background, &image, 0, 0);
                image = background;
            }
            Self::Alpha {
                mode,
                color,
                tolerance,
                feather,
            } => {
                regions::alpha(&mut image, *mode, *color, *tolerance, *feather);
            }
            Self::RedEye { regions, strength } => {
                regions::red_eye(&mut image, regions, *strength);
            }
            Self::Paste { pixels, left, top } => {
                let x = (image.width() as f64 * f64::from(left.clamp(0.0, 1.0))).round() as i64;
                let y = (image.height() as f64 * f64::from(top.clamp(0.0, 1.0))).round() as i64;
                imageops::overlay(&mut image, &*pixels.0, x, y);
            }
            Self::Watermark(recipe) => watermark(&mut image, recipe)?,
            Self::Draw(recipe) => drawing::apply(&mut image, recipe)?,
        }
        Ok(image)
    }
}

fn watermark(image: &mut RgbaImage, recipe: &Watermark) -> io::Result<()> {
    if recipe.opacity == 0 {
        return Ok(());
    }
    let margin = recipe.margin.min(image.width() / 4).min(image.height() / 4);
    let size = recipe
        .size
        .clamp(1, 2048)
        .min(image.width() - 2 * margin)
        .min(image.height() - 2 * margin);
    let (width, height) = (image.width() - 2 * margin, image.height() - 2 * margin);
    let mut stamp = if recipe.use_logo {
        let Some(path) = &recipe.logo else {
            return Ok(());
        };
        crate::photos::Decoder::new()
            .read(path, size)
            .ok_or_else(|| {
                io::Error::other(format!("透かし画像を読み込めません ({})", path.display()))
            })?
    } else {
        let text = recipe.text.trim();
        if text.is_empty() {
            return Ok(());
        }
        text_stamp(recipe, text, width, height, size)?
    };
    let opacity = u16::from(recipe.opacity.min(100));
    for pixel in stamp.pixels_mut() {
        pixel[3] = ((u16::from(pixel[3]) * opacity + 50) / 100) as u8;
    }
    let [horizontal, vertical] = recipe.position.map(|n| u32::from(n.min(2)));
    let x = margin + (width - stamp.width()) * horizontal / 2;
    let y = margin + (height - stamp.height()) * vertical / 2;
    imageops::overlay(image, &stamp, i64::from(x), i64::from(y));
    Ok(())
}

#[cfg(windows)]
fn text_stamp(
    recipe: &Watermark,
    text: &str,
    width: u32,
    height: u32,
    size: u32,
) -> io::Result<RgbaImage> {
    let size = size.min(512);
    let width = width.min(
        (text.chars().count().min(200) as u32)
            .saturating_mul(size)
            .saturating_add(8),
    );
    let height = height.min(size + 12);
    if width < 8 || height < 8 {
        return Err(io::Error::other(
            "画像が小さく、透かしの文字を描画できません",
        ));
    }
    let text = text
        .chars()
        .take(200)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>();
    let stamp = crate::sheet::raster_text(&text, width, height, size, recipe.color)
        .map_err(io::Error::other)?;
    Ok(trim(stamp, 0))
}

#[cfg(not(windows))]
fn text_stamp(_: &Watermark, _: &str, _: u32, _: u32, _: u32) -> io::Result<RgbaImage> {
    Err(io::Error::other("文字の透かしにはWindowsが必要です"))
}

fn luma([r, g, b]: [u8; 3]) -> u8 {
    ((54 * u16::from(r) + 183 * u16::from(g) + 19 * u16::from(b) + 128) / 256) as u8
}

fn map_rgb(image: &mut RgbaImage, apply: impl Fn([u8; 3]) -> [u8; 3]) {
    for pixel in image.pixels_mut() {
        let Rgba([r, g, b, a]) = *pixel;
        let [r, g, b] = apply([r, g, b]);
        *pixel = Rgba([r, g, b, a]);
    }
}

pub(crate) fn check_size(width: u32, height: u32) -> io::Result<()> {
    if width == 0
        || height == 0
        || width > MAX_EDGE
        || height > MAX_EDGE
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        Err(io::Error::other(
            "画像は各辺16,384ピクセル、合計4,000万画素までです",
        ))
    } else {
        Ok(())
    }
}

fn canvas(
    image: RgbaImage,
    width: u32,
    height: u32,
    [x, y]: [u8; 2],
    background: [u8; 4],
) -> io::Result<RgbaImage> {
    check_size(width, height)?;
    let mut canvas = RgbaImage::from_pixel(width, height, Rgba(background));
    let left = (i64::from(width) - i64::from(image.width())) * i64::from(x.min(2)) / 2;
    let top = (i64::from(height) - i64::from(image.height())) * i64::from(y.min(2)) / 2;
    imageops::overlay(&mut canvas, &image, left, top);
    Ok(canvas)
}

fn trim(image: RgbaImage, tolerance: u8) -> RgbaImage {
    let (width, height) = image.dimensions();
    let background = image.get_pixel(0, 0).0;
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel.0 == background || (pixel[3] == 0 && background[3] == 0) {
            continue;
        }
        if pixel
            .0
            .iter()
            .zip(&background)
            .all(|(&a, &b)| a.abs_diff(b) <= tolerance)
        {
            continue;
        }
        bounds = Some(bounds.map_or((x, y, x, y), |(l, t, r, b)| {
            (l.min(x), t.min(y), r.max(x), b.max(y))
        }));
    }
    match bounds {
        Some((l, t, r, b)) if (r - l + 1, b - t + 1) != (width, height) => {
            imageops::crop_imm(&image, l, t, r - l + 1, b - t + 1).to_image()
        }
        _ => image,
    }
}

fn resize_dimensions(w: u32, h: u32, width: u32, height: u32, mode: ResizeMode) -> (u32, u32) {
    let ratio_w = f64::from(width) / f64::from(w);
    let ratio_h = f64::from(height) / f64::from(h);
    let ratio = match mode {
        ResizeMode::Stretch | ResizeMode::Fill => return (width, height),
        ResizeMode::Fit => ratio_w.min(ratio_h),
        ResizeMode::LongEdge => f64::from(width) / f64::from(w.max(h)),
        ResizeMode::ShortEdge => f64::from(width) / f64::from(w.min(h)),
    };
    (
        (f64::from(w) * ratio).round().max(1.0) as u32,
        (f64::from(h) * ratio).round().max(1.0) as u32,
    )
}

fn crop_to_aspect(image: RgbaImage, width: u32, height: u32) -> RgbaImage {
    let (iw, ih) = image.dimensions();
    let result = f64::from(width) / f64::from(height);
    let w = (f64::from(ih) * result).round().clamp(1.0, f64::from(iw)) as u32;
    let h = (f64::from(iw) / result).round().clamp(1.0, f64::from(ih)) as u32;
    imageops::crop_imm(&image, (iw - w) / 2, (ih - h) / 2, w, h).to_image()
}

fn rotate(image: RgbaImage, degrees: f32) -> io::Result<RgbaImage> {
    match degrees.rem_euclid(360.0) {
        0.0 => return Ok(image),
        90.0 => return Ok(imageops::rotate90(&image)),
        180.0 => return Ok(imageops::rotate180(&image)),
        270.0 => return Ok(imageops::rotate270(&image)),
        _ => {}
    }
    let (sin, cos) = f64::from(degrees).to_radians().sin_cos();
    let (iw, ih) = (f64::from(image.width()), f64::from(image.height()));
    let w = (iw * cos.abs() + ih * sin.abs()).ceil() as u32;
    let h = (iw * sin.abs() + ih * cos.abs()).ceil() as u32;
    check_size(w, h)?;
    let (center_x, center_y) = ((f64::from(w) - 1.0) / 2.0, (f64::from(h) - 1.0) / 2.0);
    Ok(RgbaImage::from_fn(w, h, |x, y| {
        let (x, y) = (f64::from(x) - center_x, f64::from(y) - center_y);
        let u = x * cos + y * sin + (iw - 1.0) / 2.0;
        let v = -x * sin + y * cos + (ih - 1.0) / 2.0;
        interpolate(&image, u, v)
    }))
}

fn interpolate(image: &RgbaImage, x: f64, y: f64) -> Rgba<u8> {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let (x, y) = (x - f64::from(ix), y - f64::from(iy));
    let mut blend = [0.0; 4];
    for (x_offset, y_offset, weight) in [
        (0, 0, (1.0 - x) * (1.0 - y)),
        (1, 0, x * (1.0 - y)),
        (0, 1, (1.0 - x) * y),
        (1, 1, x * y),
    ] {
        let (x, y) = (ix + x_offset, iy + y_offset);
        if x < 0 || y < 0 {
            continue;
        }
        let Some(pixel) = image.get_pixel_checked(x as u32, y as u32) else {
            continue;
        };
        let alpha = f64::from(pixel[3]) * weight;
        blend[3] += alpha;
        for c in 0..3 {
            blend[c] += f64::from(pixel[c]) * alpha;
        }
    }
    let alpha = blend[3];
    if alpha <= 0.0 {
        return Rgba([0, 0, 0, 0]);
    }
    Rgba([
        (blend[0] / alpha).round() as u8,
        (blend[1] / alpha).round() as u8,
        (blend[2] / alpha).round() as u8,
        alpha.round() as u8,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn renders_a_japanese_text_watermark_at_the_requested_opacity_and_position() {
        let background = Rgba([20, 22, 24, 255]);
        let image = RgbaImage::from_pixel(320, 170, background);
        let watermark = Watermark {
            text: "試し刷り & 2026".into(),
            size: 20,
            margin: 10,
            opacity: 50,
            ..Watermark::default()
        };
        let result = Edit::Watermark(watermark).apply(image).unwrap();
        let changed: Vec<_> = result
            .enumerate_pixels()
            .filter(|(_, _, pixel)| **pixel != background)
            .collect();
        assert!(!changed.is_empty());
        assert!(
            changed
                .iter()
                .all(|&(x, y, pixel)| x < 310 && y < 160 && y > 120 && pixel[0] <= 140)
        );
    }

    #[test]
    fn crop_resize_rotate_and_canvas_preserve_pixel_order_and_alpha() {
        let mut image = RgbaImage::from_pixel(20, 16, Rgba([0, 0, 0, 0]));
        for y in 5..11 {
            for x in 8..12 {
                image.put_pixel(x, y, Rgba([255, 0, 0, 255]));
            }
        }
        let image = Edit::Trim { tolerance: 0 }.apply(image).unwrap();
        assert_eq!(image.dimensions(), (4, 6));
        let image = Edit::Orientation {
            degrees: 90.0,
            flip_x: false,
            flip_y: false,
        }
        .apply(image)
        .unwrap();
        let image = Edit::Resize {
            width: 12,
            height: 0,
            mode: ResizeMode::LongEdge,
            filter: Resample::Nearest,
            shrink_only: false,
            enlarge_only: false,
        }
        .apply(image)
        .unwrap();
        assert_eq!(image.dimensions(), (12, 8));
        let image = Edit::Canvas {
            width: 20,
            height: 16,
            placement: [1, 1],
            background: [0, 0, 0, 0],
        }
        .apply(image)
        .unwrap();
        assert_eq!(*image.get_pixel(4, 4), Rgba([255, 0, 0, 255]));
        assert_eq!(image.get_pixel(3, 4)[3], 0);
        let image = Edit::Orientation {
            degrees: 45.0,
            flip_x: false,
            flip_y: false,
        }
        .apply(image)
        .unwrap();
        assert_eq!(image.dimensions(), (26, 26));
        assert_eq!(image.get_pixel(0, 0)[3], 0);
        assert_eq!(image.get_pixel(13, 13)[0], 255);
    }
}
