use std::fs;
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use eframe::egui::Context;
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};

mod palette;

#[derive(Clone, Copy, Default, Eq, PartialEq, Deserialize, Serialize)]
pub enum Format {
    #[default]
    Jpeg,
    Png,
    Webp,
    Tiff,
    Bmp,
}

impl Format {
    pub fn available(bmp: bool) -> impl Iterator<Item = Self> {
        [Self::Jpeg, Self::Png, Self::Webp, Self::Tiff]
            .into_iter()
            .chain(bmp.then_some(Self::Bmp))
    }

    pub fn enabled(self, bmp: bool) -> bool {
        bmp || self != Self::Bmp
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Webp => "WebP",
            Self::Tiff => "TIFF",
            Self::Bmp => "BMP",
        }
    }

    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Tiff => "tiff",
            Self::Bmp => "bmp",
        }
    }

    pub(crate) fn image_format(self) -> ImageFormat {
        match self {
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Png => ImageFormat::Png,
            Self::Webp => ImageFormat::WebP,
            Self::Tiff => ImageFormat::Tiff,
            Self::Bmp => ImageFormat::Bmp,
        }
    }

    pub(crate) fn existing(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "jpeg" | "jpg" | "jfif" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            "webp" => Some(Self::Webp),
            "tiff" | "tif" => Some(Self::Tiff),
            "bmp" => Some(Self::Bmp),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub enum Transform {
    #[default]
    Unchanged,
    Left,
    Right,
    Half,
    FlipHorizontal,
    FlipVertical,
}

impl Transform {
    pub const ALL: [Self; 6] = [
        Self::Unchanged,
        Self::Left,
        Self::Right,
        Self::Half,
        Self::FlipHorizontal,
        Self::FlipVertical,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Unchanged => "元の向き",
            Self::Left => "左に90°",
            Self::Right => "右に90°",
            Self::Half => "180°",
            Self::FlipHorizontal => "左右反転",
            Self::FlipVertical => "上下反転",
        }
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Deserialize, Serialize)]
pub enum PngCompression {
    #[default]
    Fast,
    Normal,
    Best,
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Deserialize, Serialize)]
pub enum TiffCompression {
    #[default]
    Uncompressed,
    Lzw,
    Deflate,
    PackBits,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum ColorDepth {
    #[default]
    Original,
    Gray8,
    Gray16,
    GrayAlpha8,
    GrayAlpha16,
    Rgb8,
    Rgb16,
    Rgba8,
    Rgba16,
    Palette2,
    Palette4,
    Palette16,
    Palette256,
}

impl ColorDepth {
    pub const ALL: [Self; 13] = [
        Self::Original,
        Self::Gray8,
        Self::Gray16,
        Self::GrayAlpha8,
        Self::GrayAlpha16,
        Self::Rgb8,
        Self::Rgb16,
        Self::Rgba8,
        Self::Rgba16,
        Self::Palette2,
        Self::Palette4,
        Self::Palette16,
        Self::Palette256,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "元の色深度",
            Self::Gray8 => "グレー 8 bit",
            Self::Gray16 => "グレー 16 bit",
            Self::GrayAlpha8 => "グレー＋透明度 各8 bit",
            Self::GrayAlpha16 => "グレー＋透明度 各16 bit",
            Self::Rgb8 => "RGB 各8 bit",
            Self::Rgb16 => "RGB 各16 bit",
            Self::Rgba8 => "RGBA 各8 bit",
            Self::Rgba16 => "RGBA 各16 bit",
            Self::Palette2 => "インデックス 2色・1 bit",
            Self::Palette4 => "インデックス 4色・2 bit",
            Self::Palette16 => "インデックス 16色・4 bit",
            Self::Palette256 => "インデックス 256色・8 bit",
        }
    }

    pub fn supported(self, format: Format) -> bool {
        match format {
            Format::Png => true,
            Format::Tiff => {
                !matches!(self, Self::GrayAlpha8 | Self::GrayAlpha16)
                    && self.palette_bits().is_none()
            }
            Format::Jpeg => matches!(self, Self::Original | Self::Gray8 | Self::Rgb8),
            Format::Webp => matches!(self, Self::Original | Self::Rgb8 | Self::Rgba8),
            Format::Bmp => matches!(
                self,
                Self::Original | Self::Gray8 | Self::Rgb8 | Self::Rgba8
            ),
        }
    }

    fn palette_bits(self) -> Option<u8> {
        match self {
            Self::Palette2 => Some(1),
            Self::Palette4 => Some(2),
            Self::Palette16 => Some(4),
            Self::Palette256 => Some(8),
            _ => None,
        }
    }

    pub fn without_alpha(self) -> Self {
        match self {
            Self::GrayAlpha8 => Self::Gray8,
            Self::GrayAlpha16 => Self::Gray16,
            Self::Rgba8 => Self::Rgb8,
            Self::Rgba16 => Self::Rgb16,
            _ => self,
        }
    }

    fn convert(self, image: &DynamicImage) -> Option<DynamicImage> {
        use image::ColorType;
        let requested = match self {
            Self::Gray8 => ColorType::L8,
            Self::Gray16 => ColorType::L16,
            Self::GrayAlpha8 => ColorType::La8,
            Self::GrayAlpha16 => ColorType::La16,
            Self::Rgb8 => ColorType::Rgb8,
            Self::Rgb16 => ColorType::Rgb16,
            Self::Rgba8 => ColorType::Rgba8,
            Self::Rgba16 => ColorType::Rgba16,
            _ => return None,
        };
        if image.color() == requested {
            return None;
        }
        Some(match self {
            Self::Gray8 => DynamicImage::ImageLuma8(image.to_luma8()),
            Self::Gray16 => DynamicImage::ImageLuma16(image.to_luma16()),
            Self::GrayAlpha8 => DynamicImage::ImageLumaA8(image.to_luma_alpha8()),
            Self::GrayAlpha16 => DynamicImage::ImageLumaA16(image.to_luma_alpha16()),
            Self::Rgb8 => DynamicImage::ImageRgb8(image.to_rgb8()),
            Self::Rgb16 => DynamicImage::ImageRgb16(image.to_rgb16()),
            Self::Rgba8 => DynamicImage::ImageRgba8(image.to_rgba8()),
            Self::Rgba16 => DynamicImage::ImageRgba16(image.to_rgba16()),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct Encoding {
    pub png: PngCompression,
    pub tiff: TiffCompression,
    pub webp_lossless: bool,
    pub webp_quality: u8,
    pub depth: ColorDepth,
    pub flatten_alpha: bool,
}

impl Default for Encoding {
    fn default() -> Self {
        Self {
            png: PngCompression::Fast,
            tiff: TiffCompression::Uncompressed,
            webp_lossless: true,
            webp_quality: 85,
            depth: ColorDepth::Original,
            flatten_alpha: false,
        }
    }
}

impl Encoding {
    pub fn enabled_options(self, compression: bool, depth: bool, alpha: bool) -> Self {
        let mut options = if compression { self } else { Self::default() };
        options.depth = if depth {
            self.depth
        } else {
            ColorDepth::Original
        };
        options.flatten_alpha = alpha && self.flatten_alpha;
        options
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Recipe {
    pub format: Format,
    pub transform: Transform,
    pub longest_edge: u32,
    pub brightness: i32,
    pub contrast: f32,
    pub quality: u8,
    pub encoding: Encoding,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            format: Format::Jpeg,
            transform: Transform::Unchanged,
            longest_edge: 0,
            brightness: 0,
            contrast: 0.0,
            quality: 90,
            encoding: Encoding::default(),
        }
    }
}

#[derive(Default)]
pub struct Progress {
    pub written: usize,
    pub failures: Vec<String>,
    pub failed: usize,
    pub total: usize,
}

pub fn start(
    photos: Vec<PathBuf>,
    directory: PathBuf,
    recipe: Recipe,
    repaint: Context,
) -> Receiver<Progress> {
    let (send, receive) = mpsc::sync_channel(2);
    std::thread::spawn(move || {
        let total = photos.len();
        let mut progress = Progress {
            total,
            ..Default::default()
        };
        for (number, path) in photos.iter().enumerate() {
            match write_copy(path, &directory, recipe) {
                Ok(_) => progress.written += 1,
                Err(error) => {
                    progress.failed += 1;
                    if progress.failures.len() < 10 {
                        progress
                            .failures
                            .push(format!("{}: {error}", path.display()));
                    }
                }
            }
            if (number + 1) % 8 == 0 || number + 1 == total {
                let update = Progress {
                    written: progress.written,
                    failed: progress.failed,
                    failures: progress.failures.clone(),
                    total,
                };
                if send.send(update).is_err() {
                    break;
                }
                repaint.request_repaint();
            }
        }
    });
    receive
}

pub(crate) fn prepare_image(path: &Path, recipe: Recipe) -> image::ImageResult<DynamicImage> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(224 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    image = match recipe.transform {
        Transform::Unchanged => image,
        Transform::Left => image.rotate270(),
        Transform::Right => image.rotate90(),
        Transform::Half => image.rotate180(),
        Transform::FlipHorizontal => image.fliph(),
        Transform::FlipVertical => image.flipv(),
    };
    let edge = recipe.longest_edge;
    if edge != 0 && image.width().max(image.height()) > edge {
        image = image.resize(edge, edge, image::imageops::FilterType::Triangle);
    }
    if recipe.brightness != 0 {
        image = image.brighten(recipe.brightness);
    }
    if recipe.contrast != 0.0 {
        image = image.adjust_contrast(recipe.contrast);
    }
    Ok(image)
}

fn write_copy(
    path: &Path,
    directory: &Path,
    recipe: Recipe,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let image = prepare_image(path, recipe)?;
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    write_image(&image, &mut temporary, recipe)?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = recipe.format.extension();
    for number in 0..10_000 {
        let suffix = if number == 0 {
            String::new()
        } else {
            format!(" ({number})")
        };
        let target = directory.join(format!("{stem}{suffix}.{extension}"));
        match temporary.persist_noclobber(&target) {
            Ok(_) => return Ok(target),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                temporary = error.file
            }
            Err(error) => return Err(error.error.into()),
        }
    }
    Err(io::Error::other("空いている出力ファイル名を確保できません").into())
}

pub(crate) fn write_image(
    image: &DynamicImage,
    file: &mut tempfile::NamedTempFile,
    recipe: Recipe,
) -> image::ImageResult<()> {
    encode_image(image, BufWriter::new(file.as_file_mut()), recipe)
}

pub(crate) fn encode_image(
    image: &DynamicImage,
    mut out: impl Write + Seek,
    recipe: Recipe,
) -> image::ImageResult<()> {
    let flatten = recipe.encoding.flatten_alpha && recipe.format != Format::Jpeg;
    let requested_depth = if flatten {
        recipe.encoding.depth.without_alpha()
    } else {
        recipe.encoding.depth
    };
    let depth = if requested_depth.supported(recipe.format) {
        requested_depth
    } else {
        ColorDepth::Original
    };
    let flattened = if flatten {
        flatten_on_white(image)
    } else {
        None
    };
    let image = flattened.as_ref().unwrap_or(image);
    if let Some(bits) = depth.palette_bits() {
        let converted;
        let rgba = if let Some(rgba) = image.as_rgba8() {
            rgba
        } else {
            converted = image.to_rgba8();
            &converted
        };
        palette::write_indexed(rgba, &mut out, bits, recipe.encoding.png)?;
        out.flush()?;
        return Ok(());
    }
    let converted = (recipe.format != Format::Jpeg)
        .then(|| depth.convert(image))
        .flatten();
    let image = converted.as_ref().unwrap_or(image);
    match recipe.format {
        Format::Png if recipe.encoding.png == PngCompression::Fast => {
            image.write_to(&mut out, ImageFormat::Png)?;
        }
        Format::Png => {
            use image::codecs::png::{CompressionType, FilterType, PngEncoder};
            let compression = match recipe.encoding.png {
                PngCompression::Fast => CompressionType::Fast,
                PngCompression::Normal => CompressionType::Default,
                PngCompression::Best => CompressionType::Best,
            };
            let encoder = PngEncoder::new_with_quality(&mut out, compression, FilterType::Adaptive);
            match image {
                DynamicImage::ImageRgb32F(_) => {
                    DynamicImage::ImageRgb16(image.to_rgb16()).write_with_encoder(encoder)?
                }
                DynamicImage::ImageRgba32F(_) => {
                    DynamicImage::ImageRgba16(image.to_rgba16()).write_with_encoder(encoder)?
                }
                _ => image.write_with_encoder(encoder)?,
            }
        }
        Format::Webp if recipe.encoding.webp_lossless => {
            image.write_to(&mut out, ImageFormat::WebP)?;
        }
        Format::Webp => {
            let rgb;
            let rgba;
            let encoder = if flatten {
                let pixels = if let Some(pixels) = image.as_rgb8() {
                    pixels
                } else {
                    rgb = image.to_rgb8();
                    &rgb
                };
                webp::Encoder::from_rgb(pixels.as_raw(), pixels.width(), pixels.height())
            } else {
                let pixels = if let Some(pixels) = image.as_rgba8() {
                    pixels
                } else {
                    rgba = image.to_rgba8();
                    &rgba
                };
                webp::Encoder::from_rgba(pixels.as_raw(), pixels.width(), pixels.height())
            };
            let result = encoder
                .encode_simple(false, f32::from(recipe.encoding.webp_quality.min(100)))
                .map_err(|error| {
                    encoding_error(ImageFormat::WebP, io::Error::other(format!("{error:?}")))
                })?;
            out.write_all(&result)?;
        }
        Format::Tiff if recipe.encoding.tiff == TiffCompression::Uncompressed => {
            image.write_to(&mut out, ImageFormat::Tiff)?;
        }
        Format::Tiff => encode_compressed_tiff(image, &mut out, recipe.encoding.tiff)?,
        Format::Bmp => match image.color() {
            image::ColorType::L8 | image::ColorType::Rgb8 | image::ColorType::Rgba8 => {
                image.write_to(&mut out, ImageFormat::Bmp)?;
            }
            color if color.has_alpha() => {
                DynamicImage::ImageRgba8(image.to_rgba8()).write_to(&mut out, ImageFormat::Bmp)?;
            }
            _ => {
                DynamicImage::ImageRgb8(image.to_rgb8()).write_to(&mut out, ImageFormat::Bmp)?;
            }
        },
        Format::Jpeg => {
            let canvas = image::RgbImage::from_fn(image.width(), image.height(), |x, y| {
                use image::GenericImageView;
                let [r, g, b, alpha] = image.get_pixel(x, y).0;
                image::Rgb(
                    [r, g, b].map(|value| white_sample(value.into(), alpha.into(), 255) as u8),
                )
            });
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, recipe.quality);
            if depth == ColorDepth::Gray8 {
                let gray = DynamicImage::ImageRgb8(canvas).into_luma8();
                encoder.encode_image(&gray)?;
            } else {
                encoder.encode_image(&canvas)?;
            }
        }
    }
    out.flush()?;
    Ok(())
}

fn white_sample(value: u32, alpha: u32, white: u32) -> u32 {
    (value * alpha + white * (white - alpha) + white / 2) / white
}

fn flatten_on_white(image: &DynamicImage) -> Option<DynamicImage> {
    use image::{ImageBuffer, Luma, Rgb};
    let (width, height) = (image.width(), image.height());
    Some(match image {
        DynamicImage::ImageLumaA8(source) => {
            DynamicImage::ImageLuma8(ImageBuffer::from_fn(width, height, |x, y| {
                let [value, alpha] = source.get_pixel(x, y).0;
                Luma([white_sample(value.into(), alpha.into(), 255) as u8])
            }))
        }
        DynamicImage::ImageLumaA16(source) => {
            DynamicImage::ImageLuma16(ImageBuffer::from_fn(width, height, |x, y| {
                let [value, alpha] = source.get_pixel(x, y).0;
                Luma([white_sample(value.into(), alpha.into(), 65_535) as u16])
            }))
        }
        DynamicImage::ImageRgba8(source) => {
            DynamicImage::ImageRgb8(ImageBuffer::from_fn(width, height, |x, y| {
                let [r, g, b, alpha] = source.get_pixel(x, y).0;
                Rgb([r, g, b].map(|value| white_sample(value.into(), alpha.into(), 255) as u8))
            }))
        }
        DynamicImage::ImageRgba16(source) => {
            DynamicImage::ImageRgb16(ImageBuffer::from_fn(width, height, |x, y| {
                let [r, g, b, alpha] = source.get_pixel(x, y).0;
                Rgb([r, g, b].map(|value| white_sample(value.into(), alpha.into(), 65_535) as u16))
            }))
        }
        DynamicImage::ImageRgba32F(source) => {
            DynamicImage::ImageRgb32F(ImageBuffer::from_fn(width, height, |x, y| {
                let [r, g, b, alpha] = source.get_pixel(x, y).0;
                let alpha = alpha.clamp(0.0, 1.0);
                Rgb([r, g, b].map(|value| value * alpha + 1.0 - alpha))
            }))
        }
        _ => return None,
    })
}

fn encoding_error(
    format: ImageFormat,
    error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
) -> ImageError {
    ImageError::Encoding(image::error::EncodingError::new(format.into(), error))
}

fn encode_compressed_tiff(
    image: &DynamicImage,
    out: impl Write + Seek,
    option: TiffCompression,
) -> image::ImageResult<()> {
    use tiff::encoder::{Compression, DeflateLevel, TiffEncoder, colortype};
    let compression = match option {
        TiffCompression::Uncompressed => Compression::Uncompressed,
        TiffCompression::Lzw => Compression::Lzw,
        TiffCompression::Deflate => Compression::Deflate(DeflateLevel::Balanced),
        TiffCompression::PackBits => Compression::Packbits,
    };
    let mut encoder = TiffEncoder::new(out)
        .map_err(|error| encoding_error(ImageFormat::Tiff, error))?
        .with_compression(compression);
    let (width, height) = (image.width(), image.height());
    let result = match image {
        DynamicImage::ImageLuma8(image) => {
            encoder.write_image::<colortype::Gray8>(width, height, image.as_raw())
        }
        DynamicImage::ImageLuma16(image) => {
            encoder.write_image::<colortype::Gray16>(width, height, image.as_raw())
        }
        DynamicImage::ImageRgb8(image) => {
            encoder.write_image::<colortype::RGB8>(width, height, image.as_raw())
        }
        DynamicImage::ImageRgb16(image) => {
            encoder.write_image::<colortype::RGB16>(width, height, image.as_raw())
        }
        DynamicImage::ImageRgb32F(image) => {
            encoder.write_image::<colortype::RGB32Float>(width, height, image.as_raw())
        }
        DynamicImage::ImageRgba8(image) => {
            encoder.write_image::<colortype::RGBA8>(width, height, image.as_raw())
        }
        DynamicImage::ImageRgba16(image) => {
            encoder.write_image::<colortype::RGBA16>(width, height, image.as_raw())
        }
        DynamicImage::ImageRgba32F(image) => {
            encoder.write_image::<colortype::RGBA32Float>(width, height, image.as_raw())
        }
        DynamicImage::ImageLumaA16(_) => {
            encoder.write_image::<colortype::RGBA16>(width, height, image.to_rgba16().as_raw())
        }
        _ => encoder.write_image::<colortype::RGBA8>(width, height, image.to_rgba8().as_raw()),
    };
    result.map_err(|error| encoding_error(ImageFormat::Tiff, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_composites_transparency_only_when_selected_and_keeps_sixteen_bit_precision() {
        let pixels = image::RgbaImage::from_fn(4, 2, |x, _| {
            image::Rgba(if x < 2 {
                [0, 0, 0, 0]
            } else {
                [0, 40, 200, 128]
            })
        });
        let rgba = DynamicImage::ImageRgba8(pixels);
        let encode = |image: &DynamicImage, format: Format, encoding: Encoding| {
            let mut file = std::io::Cursor::new(Vec::new());
            encode_image(
                image,
                &mut file,
                Recipe {
                    format,
                    encoding,
                    ..Default::default()
                },
            )
            .unwrap();
            image::load_from_memory_with_format(&file.into_inner(), format.image_format()).unwrap()
        };
        for (format, lossy) in [
            (Format::Png, false),
            (Format::Tiff, false),
            (Format::Webp, false),
            (Format::Webp, true),
        ] {
            let mut options = Encoding {
                webp_lossless: !lossy,
                webp_quality: 100,
                ..Default::default()
            };
            assert!(encode(&rgba, format, options).color().has_alpha());
            options.flatten_alpha = true;
            let flattened = encode(&rgba, format, options);
            assert!(!flattened.color().has_alpha());
            if !lossy {
                let pixels = flattened.into_rgb8();
                assert_eq!(pixels.get_pixel(0, 0).0, [255, 255, 255]);
                assert_eq!(pixels.get_pixel(2, 0).0, [127, 147, 227]);
            }
        }
        let rgba16 = DynamicImage::ImageRgba16(image::ImageBuffer::from_pixel(
            4,
            2,
            image::Rgba([0, 8192, 65_535, 32768]),
        ));
        let options = Encoding {
            depth: ColorDepth::Rgba16,
            flatten_alpha: true,
            ..Default::default()
        };
        let output = encode(&rgba16, Format::Png, options);
        assert_eq!(output.color(), image::ColorType::Rgb16);
        assert_eq!(
            output.as_rgb16().unwrap().get_pixel(0, 0).0,
            [32767, 36863, 65535]
        );
        let disabled = options.enabled_options(false, true, false);
        assert!(encode(&rgba16, Format::Png, disabled).color().has_alpha());
    }

    #[test]
    fn indexed_png_round_trips_the_palette_and_padding_for_each_bit_depth() {
        let colors = [[210, 12, 30, 255], [44, 54, 211, 80]];
        let original =
            image::RgbaImage::from_fn(13, 7, |x, y| image::Rgba(colors[((x + y) % 2) as usize]));
        let image = DynamicImage::ImageRgba8(original.clone());
        for (mode, bits) in [
            (ColorDepth::Palette2, png::BitDepth::One),
            (ColorDepth::Palette4, png::BitDepth::Two),
            (ColorDepth::Palette16, png::BitDepth::Four),
            (ColorDepth::Palette256, png::BitDepth::Eight),
        ] {
            let mut file = std::io::Cursor::new(Vec::new());
            let recipe = Recipe {
                format: Format::Png,
                encoding: Encoding {
                    depth: mode,
                    ..Default::default()
                },
                ..Default::default()
            };
            encode_image(&image, &mut file, recipe).unwrap();
            let data = file.into_inner();
            let reader = png::Decoder::new(std::io::Cursor::new(&data))
                .read_info()
                .unwrap();
            assert_eq!(reader.info().color_type, png::ColorType::Indexed);
            assert_eq!(reader.info().bit_depth, bits);
            assert_eq!(reader.info().palette.as_ref().unwrap().len(), 6);
            assert_eq!(reader.info().trns.as_ref().unwrap().as_ref(), [255, 80]);
            assert_eq!(
                image::load_from_memory_with_format(&data, ImageFormat::Png)
                    .unwrap()
                    .into_rgba8(),
                original
            );
        }
    }

    #[test]
    fn applies_selected_color_components_and_sixteen_bit_depth_to_saved_files() {
        let source = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            31,
            20,
            image::Rgba([200, 100, 42, 125]),
        ));
        for (format, depth, expected) in [
            (Format::Jpeg, ColorDepth::Gray8, image::ColorType::L8),
            (Format::Png, ColorDepth::GrayAlpha16, image::ColorType::La16),
            (Format::Tiff, ColorDepth::Rgba16, image::ColorType::Rgba16),
        ] {
            let mut file = std::io::Cursor::new(Vec::new());
            encode_image(
                &source,
                &mut file,
                Recipe {
                    format,
                    encoding: Encoding {
                        depth,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
            .unwrap();
            let decoded =
                image::load_from_memory_with_format(&file.into_inner(), format.image_format())
                    .unwrap();
            assert_eq!(decoded.color(), expected);
            assert_eq!(decoded.width(), 31);
        }
    }

    #[test]
    fn bmp_writes_standard_rgb_and_alpha_bitmap_headers() {
        let pixel = image::Rgba([200, 100, 42, 125]);
        let source = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(31, 20, pixel));
        for (depth, bits, expected_alpha) in [
            (ColorDepth::Gray8, 8, 255),
            (ColorDepth::Rgb8, 24, 255),
            (ColorDepth::Rgba8, 32, 125),
            (ColorDepth::Original, 32, 125),
        ] {
            let mut file = std::io::Cursor::new(Vec::new());
            encode_image(
                &source,
                &mut file,
                Recipe {
                    format: Format::Bmp,
                    encoding: Encoding {
                        depth,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
            .unwrap();
            let bytes = file.into_inner();
            assert_eq!(&bytes[..2], b"BM");
            assert_eq!(u16::from_le_bytes([bytes[28], bytes[29]]), bits);
            let decoded = image::load_from_memory_with_format(&bytes, ImageFormat::Bmp)
                .unwrap()
                .into_rgba8();
            assert_eq!(decoded.dimensions(), (31, 20));
            assert_eq!(decoded.get_pixel(0, 0).0[3], expected_alpha);
            if depth != ColorDepth::Gray8 {
                assert_eq!(&decoded.get_pixel(0, 0).0[..3], &pixel.0[..3]);
            }
        }
    }

    #[test]
    fn compression_choices_round_trip_pixels_and_set_tiff_tags() {
        let pixels = image::ImageBuffer::from_fn(64, 42, |x, y| {
            image::Rgba([(x * y) as u16 * 12, 59500, 8300, (x * 1000) as u16])
        });
        let image = DynamicImage::ImageRgba16(pixels.clone());
        for (tiff, tag) in [
            (TiffCompression::Uncompressed, 1),
            (TiffCompression::Lzw, 5),
            (TiffCompression::Deflate, 8),
            (TiffCompression::PackBits, 32773),
        ] {
            let mut encoded = std::io::Cursor::new(Vec::new());
            let recipe = Recipe {
                format: Format::Tiff,
                encoding: Encoding {
                    tiff,
                    ..Default::default()
                },
                ..Default::default()
            };
            encode_image(&image, &mut encoded, recipe).unwrap();
            let input = encoded.into_inner();
            let mut decoder = tiff::decoder::Decoder::new(std::io::Cursor::new(&input)).unwrap();
            assert_eq!(
                decoder.get_tag_u32(tiff::tags::Tag::Compression).unwrap(),
                tag
            );
            assert_eq!(
                image::load_from_memory_with_format(&input, ImageFormat::Tiff)
                    .unwrap()
                    .into_rgba16(),
                pixels
            );
        }
        for png in [
            PngCompression::Fast,
            PngCompression::Normal,
            PngCompression::Best,
        ] {
            let mut encoded = std::io::Cursor::new(Vec::new());
            encode_image(
                &image,
                &mut encoded,
                Recipe {
                    format: Format::Png,
                    encoding: Encoding {
                        png,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                image::load_from_memory_with_format(&encoded.into_inner(), ImageFormat::Png)
                    .unwrap()
                    .into_rgba16(),
                pixels
            );
        }
    }

    #[test]
    fn webp_lossy_quality_changes_size_and_preserves_the_alpha_channel() {
        let pixels = image::RgbaImage::from_fn(320, 220, |x, y| {
            image::Rgba([
                (x * 13 + y) as u8,
                (y * 11 + x) as u8,
                (x * y * 7) as u8,
                ((x + y) % 200 + 55) as u8,
            ])
        });
        let image = DynamicImage::ImageRgba8(pixels.clone());
        let encode = |encoding| {
            let mut encoded = std::io::Cursor::new(Vec::new());
            encode_image(
                &image,
                &mut encoded,
                Recipe {
                    format: Format::Webp,
                    encoding,
                    ..Default::default()
                },
            )
            .unwrap();
            encoded.into_inner()
        };
        let low = encode(Encoding {
            webp_lossless: false,
            webp_quality: 22,
            ..Default::default()
        });
        let high = encode(Encoding {
            webp_lossless: false,
            webp_quality: 92,
            ..Default::default()
        });
        assert!(high.len() > low.len());
        let decoded = image::load_from_memory_with_format(&low, ImageFormat::WebP)
            .unwrap()
            .into_rgba8();
        assert!(
            decoded
                .pixels()
                .zip(pixels.pixels())
                .all(|(left, right)| left[3] == right[3])
        );
        let lossless = encode(Encoding::default());
        assert_eq!(
            image::load_from_memory_with_format(&lossless, ImageFormat::WebP)
                .unwrap()
                .into_rgba8(),
            pixels
        );
    }

    #[test]
    fn export_into_same_directory_leaves_source_intact() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("原本.png");
        image::RgbaImage::new(40, 20).save(&original).unwrap();
        let bytes = fs::read(&original).unwrap();
        let recipe = Recipe {
            format: Format::Png,
            transform: Transform::Right,
            longest_edge: 20,
            ..Default::default()
        };
        let written = write_copy(&original, dir.path(), recipe).unwrap();
        assert_ne!(original, written);
        assert_eq!(image::image_dimensions(written).unwrap(), (10, 20));
        assert_eq!(bytes, fs::read(original).unwrap());
    }
}
