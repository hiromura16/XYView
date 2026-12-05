use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;

use exr::meta::attribute::{Chromaticities, Text};
use exr::meta::header::Header;
use exr::prelude::*;
use image::codecs::hdr::HdrDecoder;
use image::{DynamicImage, ImageDecoder, Rgba, RgbaImage};

const MAX_EDGE: u32 = 32_768;
const MAX_SOURCE_PIXELS: u64 = 100_000_000;
const MAX_OUTPUT_PIXELS: u64 = 40_000_000;
const MAX_RGBE_PIXELS: u64 = 33_554_432;
const RGBE_HEADER_LIMIT: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    OpenExr,
    Radiance,
}

impl Format {
    pub(crate) fn from_lowercase(extension: &str) -> Option<Self> {
        match extension {
            "exr" => Some(Self::OpenExr),
            "hdr" | "rgbe" | "pic" => Some(Self::Radiance),
            _ => None,
        }
    }

    pub(crate) fn for_extension(extension: &OsStr) -> Option<Self> {
        if extension.eq_ignore_ascii_case("exr") {
            Some(Self::OpenExr)
        } else if ["hdr", "rgbe", "pic"]
            .iter()
            .any(|kind| extension.eq_ignore_ascii_case(kind))
        {
            Some(Self::Radiance)
        } else {
            None
        }
    }

    pub(crate) fn for_path(path: &Path) -> Option<Self> {
        Self::for_extension(path.extension()?)
    }

    pub(crate) fn properties(
        self,
        path: &Path,
        wanted: &dyn Fn() -> bool,
    ) -> Option<((u32, u32), u16)> {
        let file = Input::open(path, wanted)?;
        match self {
            Self::OpenExr => {
                let reader = exr::block::read(BufReader::new(file), false).ok()?;
                let source = ExrSource::find(reader.headers())?;
                Some((source.extent, source.bits))
            }
            Self::Radiance => Some((radiance_decoder(file)?.dimensions(), 32)),
        }
    }

    pub(crate) fn read(
        self,
        path: &Path,
        edge: u32,
        wanted: &dyn Fn() -> bool,
    ) -> Option<RgbaImage> {
        let file = Input::open(path, wanted)?;
        match self {
            Self::OpenExr => read_exr(file, edge, wanted),
            Self::Radiance => read_radiance(file, edge, wanted),
        }
    }
}

struct Input<'a> {
    file: File,
    wanted: &'a dyn Fn() -> bool,
}

impl<'a> Input<'a> {
    fn open(path: &Path, wanted: &'a dyn Fn() -> bool) -> Option<Self> {
        if !wanted() {
            return None;
        }
        Some(Self {
            file: File::open(path).ok()?,
            wanted,
        })
    }

    fn checked(&mut self) -> io::Result<&mut File> {
        if (self.wanted)() {
            Ok(&mut self.file)
        } else {
            Err(io::Error::other("image decode cancelled"))
        }
    }
}

impl Read for Input<'_> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.checked()?.read(data)
    }
}

impl Seek for Input<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.checked()?.seek(position)
    }
}

type Extent = (u32, u32);

fn area((width, height): Extent) -> u64 {
    u64::from(width) * u64::from(height)
}

fn valid_extent(extent: Extent, max_pixels: u64) -> bool {
    extent.0 <= MAX_EDGE && extent.1 <= MAX_EDGE && area(extent) > 0 && area(extent) <= max_pixels
}

fn fit((width, height): Extent, edge: u32) -> Option<Extent> {
    let longest = width.max(height);
    let edge = edge.min(longest);
    let rescale = |side| {
        ((u64::from(side) * u64::from(edge) + u64::from(longest) / 2) / u64::from(longest)).max(1)
            as u32
    };
    if longest == 0 || edge == 0 {
        return None;
    }
    let extent = (rescale(width), rescale(height));
    valid_extent(extent, MAX_OUTPUT_PIXELS).then_some(extent)
}

enum Channels {
    Rgb([Text; 3]),
    Luma(Text),
}

struct ExrSource {
    extent: Extent,
    offset: (i64, i64),
    channels: Channels,
    alpha: Text,
    bits: u16,
    to_srgb: Option<Matrix>,
}

impl ExrSource {
    fn find(headers: &[Header]) -> Option<Self> {
        // Bound the offset tables and the number of layers considered before decoding any pixels.
        if headers.len() > 128
            || headers
                .iter()
                .try_fold(0usize, |total, header| {
                    total
                        .checked_add(header.chunk_count)
                        .filter(|&count| count <= 2_000_000)
                })
                .is_none()
        {
            return None;
        }
        let (header, (channels, alpha, bits)) = [b'R', b'Y'].into_iter().find_map(|primary| {
            headers
                .iter()
                .filter(|header| !header.deep)
                .find_map(|header| channel_group(header, primary).map(|group| (header, group)))
        })?;
        let display = header.shared_attributes.display_window;
        let extent = (
            display.size.width().try_into().ok()?,
            display.size.height().try_into().ok()?,
        );
        let data_extent = (
            header.layer_size.width().try_into().ok()?,
            header.layer_size.height().try_into().ok()?,
        );
        if !valid_extent(extent, MAX_SOURCE_PIXELS)
            || !valid_extent(data_extent, MAX_SOURCE_PIXELS)
            || header.channels.bytes_per_pixel > 1024
            || header.max_block_byte_size() > 64 * 1024 * 1024
        {
            return None;
        }
        let data = header.own_attributes.layer_position;
        let to_srgb = match channels {
            Channels::Rgb(_) => header.shared_attributes.chromaticities.and_then(to_srgb),
            Channels::Luma(_) => None,
        };
        Some(Self {
            extent,
            offset: (
                i64::from(data.x()) - i64::from(display.position.x()),
                i64::from(data.y()) - i64::from(display.position.y()),
            ),
            channels,
            alpha,
            bits,
            to_srgb,
        })
    }
}

fn channel_group(header: &Header, primary: u8) -> Option<(Channels, Text, u16)> {
    let find = |name: &Text| {
        header
            .channels
            .find_index_of_channel(name)
            .map(|index| &header.channels.list[index])
            .filter(|channel| channel.sampling == Vec2(1, 1))
    };
    for channel in &header.channels.list {
        let Some(prefix) = channel.name.as_slice().strip_suffix(&[primary]) else {
            continue;
        };
        if (!prefix.is_empty() && !prefix.ends_with(b".")) || channel.sampling != Vec2(1, 1) {
            continue;
        }
        let qualified = |part| Text::from_slice_unchecked(&[prefix, &[part]].concat());
        let mut alpha = qualified(b'A');
        let mut bytes = channel.sample_type.bytes_per_sample();
        let channels = if primary == b'R' {
            let green = qualified(b'G');
            let blue = qualified(b'B');
            let (Some(g), Some(b)) = (find(&green), find(&blue)) else {
                continue;
            };
            bytes += g.sample_type.bytes_per_sample() + b.sample_type.bytes_per_sample();
            Channels::Rgb([channel.name.clone(), green, blue])
        } else {
            Channels::Luma(channel.name.clone())
        };
        if let Some(a) = find(&alpha) {
            bytes += a.sample_type.bytes_per_sample();
        } else {
            alpha = Text::from("");
        }
        return Some((channels, alpha, (8 * bytes) as u16));
    }
    None
}

fn read_exr(file: Input<'_>, edge: u32, wanted: &dyn Fn() -> bool) -> Option<RgbaImage> {
    let reader = exr::block::read(BufReader::new(file), false).ok()?;
    let source = ExrSource::find(reader.headers())?;
    let size = fit(source.extent, edge)?;
    let image = match source.channels {
        Channels::Rgb([red, green, blue]) => {
            read()
                .no_deep_data()
                .largest_resolution_level()
                .specific_channels()
                .required(red)
                .required(green)
                .required(blue)
                .optional(source.alpha, 1.0_f32)
                .collect_pixels(
                    |_, _| Canvas::new(source.extent, size, source.offset),
                    |canvas, at, (r, g, b, a): (f32, f32, f32, f32)| canvas.add(at, [r, g, b, a]),
                )
                .first_valid_layer()
                .all_attributes()
                .non_parallel()
                .from_chunks(reader)
                .ok()?
                .layer_data
                .channel_data
                .pixels
        }
        Channels::Luma(luma) => {
            read()
                .no_deep_data()
                .largest_resolution_level()
                .specific_channels()
                .required(luma)
                .optional(source.alpha, 1.0_f32)
                .collect_pixels(
                    |_, _| Canvas::new(source.extent, size, source.offset),
                    |canvas, at, (y, a): (f32, f32)| canvas.add(at, [y, y, y, a]),
                )
                .first_valid_layer()
                .all_attributes()
                .non_parallel()
                .from_chunks(reader)
                .ok()?
                .layer_data
                .channel_data
                .pixels
        }
    };
    image.render(source.to_srgb, wanted)
}

struct Canvas {
    input: Extent,
    output: Extent,
    offset: (i64, i64),
    pixels: Vec<[f32; 4]>,
}

impl Canvas {
    fn new(input: Extent, output: Extent, offset: (i64, i64)) -> Self {
        Self {
            input,
            output,
            offset,
            pixels: vec![[0.0; 4]; area(output) as usize],
        }
    }

    fn add(&mut self, at: Vec2<usize>, pixel: [f32; 4]) {
        let x = at.x() as i64 + self.offset.0;
        let y = at.y() as i64 + self.offset.1;
        if x < 0 || y < 0 || x >= i64::from(self.input.0) || y >= i64::from(self.input.1) {
            return;
        }
        let x = x as u32 * self.output.0 / self.input.0;
        let y = y as u32 * self.output.1 / self.input.1;
        let at = (y * self.output.0 + x) as usize;
        let [r, g, b, a] = pixel;
        let pixel = [finite(r), finite(g), finite(b), finite(a).clamp(0.0, 1.0)];
        for (sum, value) in self.pixels[at].iter_mut().zip(pixel) {
            *sum += value;
        }
    }

    fn render(self, transform: Option<Matrix>, wanted: &dyn Fn() -> bool) -> Option<RgbaImage> {
        let mut output = RgbaImage::new(self.output.0, self.output.1);
        // OpenEXR permits color at zero alpha. Keep it visible when the whole image has zero coverage.
        let color_only = !self.pixels.iter().any(|pixel| pixel[3] > 0.0)
            && self
                .pixels
                .iter()
                .any(|pixel| pixel[..3].iter().any(|sample| *sample != 0.0));
        let span = |offset: u32, input: u32, output: u32| {
            ((offset + 1) * input).div_ceil(output) - (offset * input).div_ceil(output)
        };
        for ((x, y, dest), [r, g, b, alpha]) in output.enumerate_pixels_mut().zip(self.pixels) {
            if x == 0 && !wanted() {
                return None;
            }
            let count = span(x, self.input.0, self.output.0) * span(y, self.input.1, self.output.1);
            if alpha > 0.0 {
                // EXR color samples are already multiplied by alpha. Undo this after resampling.
                *dest = display(
                    [r / alpha, g / alpha, b / alpha],
                    alpha / count as f32,
                    transform,
                );
            } else if color_only {
                *dest = display([r, g, b].map(|value| value / count as f32), 1.0, transform);
            }
        }
        Some(output)
    }
}

fn radiance_decoder(file: Input<'_>) -> Option<HdrDecoder<BufReader<Input<'_>>>> {
    let mut reader = BufReader::with_capacity(RGBE_HEADER_LIMIT, file);
    let header = reader.fill_buf().ok()?;
    let blank_line = header.windows(2).any(|pair| pair == b"\n\n");
    if !blank_line {
        return None;
    }
    if header.starts_with(b"#?RADIANCE") {
        HdrDecoder::new(reader).ok()
    } else if header.starts_with(b"#?RGBE")
        || header
            .windows(22)
            .any(|bytes| bytes == b"FORMAT=32-bit_rle_rgbe")
    {
        HdrDecoder::new_nonstrict(reader).ok()
    } else {
        None
    }
}

fn read_radiance(file: Input<'_>, edge: u32, wanted: &dyn Fn() -> bool) -> Option<RgbaImage> {
    let decoder = radiance_decoder(file)?;
    let extent = decoder.dimensions();
    if !valid_extent(extent, MAX_RGBE_PIXELS) {
        return None;
    }
    let target = fit(extent, edge)?;
    let transform = decoder
        .metadata()
        .custom_attributes
        .iter()
        .find(|(key, _)| key == "PRIMARIES")
        .and_then(|(_, values)| {
            let values = values
                .split_whitespace()
                .map(str::parse)
                .collect::<std::result::Result<Vec<f32>, _>>()
                .ok()?;
            let &[rx, ry, gx, gy, bx, by, wx, wy] = values.as_slice() else {
                return None;
            };
            to_srgb(Chromaticities {
                red: Vec2(rx, ry),
                green: Vec2(gx, gy),
                blue: Vec2(bx, by),
                white: Vec2(wx, wy),
            })
        });
    let DynamicImage::ImageRgb32F(pixels) = DynamicImage::from_decoder(decoder).ok()? else {
        return None;
    };
    if !wanted() {
        return None;
    }
    if target != extent {
        let mut canvas = Canvas::new(extent, target, (0, 0));
        for (x, y, &image::Rgb([r, g, b])) in pixels.enumerate_pixels() {
            if x == 0 && !wanted() {
                return None;
            }
            canvas.add(Vec2(x as usize, y as usize), [r, g, b, 1.0]);
        }
        return canvas.render(transform, wanted);
    }
    let mut output = RgbaImage::new(target.0, target.1);
    for ((x, _, dest), &image::Rgb(rgb)) in output.enumerate_pixels_mut().zip(pixels.pixels()) {
        if x == 0 && !wanted() {
            return None;
        }
        *dest = display(rgb, 1.0, transform);
    }
    Some(output)
}

type Matrix = [[f32; 3]; 3];
type Color = [f32; 3];

fn dot(a: Color, b: Color) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Color, b: Color) -> Color {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn apply(matrix: Matrix, vector: Color) -> Color {
    matrix.map(|row| dot(row, vector))
}

fn transpose([a, b, c]: Matrix) -> Matrix {
    std::array::from_fn(|i| [a[i], b[i], c[i]])
}

fn to_srgb(color: Chromaticities) -> Option<Matrix> {
    // Normalize the primary columns against the file's white point, then adapt to sRGB D65.
    let primary = |xy: Vec2<f32>| [xy.x(), xy.y(), 1.0 - xy.x() - xy.y()];
    let [r, g, b] = [color.red, color.green, color.blue].map(primary);
    let white = primary(color.white).map(|v| v / color.white.y());
    let det = dot(r, cross(g, b));
    if det.abs() < 1e-6 || !det.is_finite() || white.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let scale = [cross(g, b), cross(b, r), cross(r, g)].map(|v| dot(v, white) / det);
    const BRADFORD: Matrix = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    const INVERSE_BRADFORD: Matrix = [
        [0.986993, -0.147054, 0.159963],
        [0.432305, 0.51836, 0.049291],
        [-0.008529, 0.040043, 0.968487],
    ];
    const XYZ_TO_SRGB: Matrix = [
        [3.240454, -1.537139, -0.498531],
        [-0.969266, 1.876011, 0.041556],
        [0.055643, -0.204026, 1.057225],
    ];
    // These primaries label channels as CIE XYZ tristimulus values directly.
    if [r, g, b] == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
        return Some(XYZ_TO_SRGB);
    }
    let src = apply(BRADFORD, white);
    let dst = apply(BRADFORD, [0.95047, 1.0, 1.08883]);
    if src.iter().any(|v| v.abs() < 1e-6) {
        return None;
    }
    let columns = std::array::from_fn(|i| {
        let cone = apply(BRADFORD, [r, g, b][i].map(|v| v * scale[i]));
        let adapted = apply(
            INVERSE_BRADFORD,
            std::array::from_fn(|j| cone[j] * dst[j] / src[j]),
        );
        apply(XYZ_TO_SRGB, adapted)
    });
    columns
        .iter()
        .flatten()
        .all(|v| v.is_finite())
        .then(|| transpose(columns))
}

fn finite(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-1.0e20, 1.0e20)
    }
}

fn display(mut rgb: Color, alpha: f32, transform: Option<Matrix>) -> Rgba<u8> {
    rgb = rgb.map(finite);
    if let Some(matrix) = transform {
        rgb = apply(matrix, rgb);
    }
    rgb = rgb.map(|value| finite(value).max(0.0));
    let luminance = dot(rgb, [0.2126, 0.7152, 0.0722]);
    let scale = 1.0 / (1.0 + luminance).max(rgb[0].max(rgb[1]).max(rgb[2]));
    const STEPS: usize = 8192;
    static SRGB: OnceLock<[u8; STEPS + 1]> = OnceLock::new();
    let srgb = SRGB.get_or_init(|| {
        std::array::from_fn(|step| {
            let linear = step as f32 / STEPS as f32;
            let encoded = if linear <= 0.0031308 {
                12.92 * linear
            } else {
                1.055 * linear.powf(1.0 / 2.4) - 0.055
            };
            (255.0 * encoded).round() as u8
        })
    });
    let channels = rgb.map(|value| srgb[(value * scale * STEPS as f32).round() as usize]);
    Rgba([
        channels[0],
        channels[1],
        channels[2],
        (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::hdr::HdrEncoder;

    #[test]
    fn radiance_preserves_highlight_steps_when_resized_for_the_grid() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("夕景.HDR");
        let values = [0.0, 0.18, 2.0, 16.0];
        let pixels: Vec<_> = (0..32)
            .map(|position| image::Rgb([values[position / 2 % 4]; 3]))
            .collect();
        HdrEncoder::new(File::create(&path).unwrap())
            .encode(&pixels, 8, 4)
            .unwrap();
        let format = Format::for_path(&path).unwrap();
        assert_eq!(format.properties(&path, &|| true), Some(((8, 4), 32)));
        let full = format.read(&path, 8, &|| true).unwrap();
        let thumbnail = format.read(&path, 4, &|| true).unwrap();
        assert_eq!(thumbnail.dimensions(), (4, 2));
        let tones: Vec<_> = (0..4)
            .map(|x| {
                let pixel = thumbnail.get_pixel(x, 0);
                assert_eq!(pixel, full.get_pixel(x * 2, 0));
                pixel[0]
            })
            .collect();
        assert_eq!(tones[0], 0);
        assert!(tones.windows(2).all(|values| values[0] < values[1]));
        assert_eq!(format.read(&path, 4, &|| false), None);

        let legacy = path.with_extension("rgbe");
        let bytes = std::fs::read(&path).unwrap();
        let body = bytes.strip_prefix(b"#?RADIANCE").unwrap();
        std::fs::write(&legacy, [b"#?RGBE".as_slice(), body].concat()).unwrap();
        assert_eq!(format.read(&legacy, 4, &|| true).unwrap(), thumbnail);
    }

    #[test]
    fn exr_uses_the_display_window_and_unpremultiplies_layered_rgb() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("layered.exr");
        let layer = SpecificChannels::build()
            .with_channel("beauty.R")
            .with_channel("beauty.G")
            .with_channel("beauty.B")
            .with_channel("beauty.A")
            .with_pixel_fn(|p: Vec2<usize>| {
                let alpha = if p.x() < 4 { 0.5 } else { 1.0 };
                (0.8_f32 * alpha, 0.2_f32 * alpha, 0.1_f32 * alpha, alpha)
            });
        Image::from_channels((8, 4), layer)
            .write()
            .non_parallel()
            .to_file(&path)
            .unwrap();
        let format = Format::for_path(&path).unwrap();
        assert_eq!(format.properties(&path, &|| true), Some(((8, 4), 128)));
        let image = format.read(&path, 4, &|| true).unwrap();
        let exact = format.read(&path, 8, &|| true).unwrap();
        let translucent = image.get_pixel(0, 0);
        let opaque = image.get_pixel(3, 0);
        assert_eq!(&translucent.0[..3], &opaque.0[..3]);
        assert_eq!((translucent[3], opaque[3]), (128, 255));
        assert_eq!(translucent, exact.get_pixel(0, 0));

        let luma = path.with_file_name("luminance.exr");
        let layer = SpecificChannels::build()
            .with_channel("Y")
            .with_pixel_fn(|p: Vec2<usize>| (p.x() as f32,));
        Image::from_channels((8, 4), layer)
            .write()
            .non_parallel()
            .to_file(&luma)
            .unwrap();
        let image = format.read(&luma, 8, &|| true).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0, 0, 0, 255]);
        let [r, g, b, _] = image.get_pixel(7, 0).0;
        assert!(r > 200 && r == g && r == b);
    }

    #[test]
    fn reads_real_hdr_images_and_applies_exr_chromaticities() {
        let Some(root) = std::env::var_os("XYVIEW_TEST_HDR_FIXTURES").map(std::path::PathBuf::from)
        else {
            return;
        };
        for name in [
            "Carrots.exr",
            "Desk.exr",
            "DisplayWindow.exr",
            "GoldenGate.exr",
            "Memorial.exr",
            "Memorial.hdr",
        ] {
            let path = root.join(name);
            let codec = Format::for_path(&path).unwrap();
            let (extent, bits) = codec
                .properties(&path, &|| true)
                .unwrap_or_else(|| panic!("header: {name}"));
            let preview = codec
                .read(&path, 192, &|| true)
                .unwrap_or_else(|| panic!("thumbnail: {name}"));
            let large = codec
                .read(&path, 1536, &|| true)
                .unwrap_or_else(|| panic!("viewer: {name}"));
            assert_eq!(preview.dimensions(), fit(extent, 192).unwrap());
            assert_eq!(large.dimensions(), fit(extent, 1536).unwrap());
            assert!(bits >= 16);
            let peak = preview
                .pixels()
                .flat_map(|pixel| pixel.0[..3].iter().copied())
                .max()
                .unwrap();
            assert!(peak > 15, "{name}: brightest sample {peak}");
        }
        let known = ["Rec709.exr", "XYZ.exr"].map(|name| {
            Format::OpenExr
                .read(&root.join(name), 192, &|| true)
                .unwrap()
        });
        assert_eq!(known[0].dimensions(), known[1].dimensions());
        let error = known[0]
            .as_raw()
            .iter()
            .zip(known[1].as_raw())
            .map(|(&left, &right)| u64::from(left.abs_diff(right)))
            .sum::<u64>();
        assert!(
            error < 3 * known[0].as_raw().len() as u64,
            "color mismatch: {error}"
        );

        #[cfg(windows)]
        {
            use crate::batch_convert::{Input, Recipe, save};
            use crate::export::Format as OutputFormat;
            let destination = tempfile::tempdir().unwrap();
            let inputs = ["Carrots.exr", "Memorial.hdr"].map(|name| Input::file(root.join(name)));
            let originals = inputs
                .each_ref()
                .map(|input| std::fs::read(&input.path).unwrap());
            for (format, extension) in [(OutputFormat::Png, "png"), (OutputFormat::Jpeg, "jpg")] {
                let recipe = Recipe {
                    format: Some(format),
                    ..Default::default()
                };
                let report = save(&inputs, &recipe, destination.path(), true, |_| true).unwrap();
                assert_eq!((report.files, report.failed), (2, 0), "{:?}", report.issues);
                for (stem, extent) in [("Carrots", (600, 400)), ("Memorial", (512, 768))] {
                    let path = destination.path().join(format!("{stem}.{extension}"));
                    assert_eq!(image::image_dimensions(path).unwrap(), extent);
                }
            }
            for (input, original) in inputs.iter().zip(originals) {
                assert_eq!(std::fs::read(&input.path).unwrap(), original);
            }
        }
    }
}
