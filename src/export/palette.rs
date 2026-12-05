use std::collections::BTreeMap;
use std::io::{self, Write};
use std::ops::Range;

use image::RgbaImage;

use super::PngCompression;

const BINS: usize = 1 << 16;

pub(super) fn write_indexed(
    image: &RgbaImage,
    out: impl Write,
    bits: u8,
    compression: PngCompression,
) -> image::ImageResult<()> {
    let convert_error =
        |error: png::EncodingError| super::encoding_error(image::ImageFormat::Png, error);
    let depth = match bits {
        1 => png::BitDepth::One,
        2 => png::BitDepth::Two,
        4 => png::BitDepth::Four,
        8 => png::BitDepth::Eight,
        _ => return Err(io::Error::other("PNGのインデックスに使えないビット深度です").into()),
    };
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err(io::Error::other("画像の幅と高さが必要です").into());
    }
    let entries = 1 << bits;
    let (colors, indices) = palette(image, entries);
    let mut encoder = png::Encoder::new(out, width, height);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(depth);
    encoder.set_compression(match compression {
        PngCompression::Fast => png::Compression::Fast,
        PngCompression::Normal => png::Compression::Balanced,
        PngCompression::Best => png::Compression::High,
    });
    let rgb: Vec<u8> = colors
        .iter()
        .flat_map(|color| [color[0], color[1], color[2]])
        .collect();
    encoder.set_palette(rgb);
    if let Some(last) = colors.iter().rposition(|color| color[3] != 255) {
        let alpha: Vec<u8> = colors[..=last].iter().map(|color| color[3]).collect();
        encoder.set_trns(alpha);
    }
    let bits = usize::from(bits);
    let width = width as usize;
    let stride = width
        .checked_mul(bits)
        .ok_or_else(|| io::Error::other("画像が大きすぎます"))?
        .div_ceil(8);
    let size = stride
        .checked_mul(height as usize)
        .ok_or_else(|| io::Error::other("画像が大きすぎます"))?;
    let mut packed = vec![0; size];
    for (y, row) in packed.chunks_exact_mut(stride).enumerate() {
        for x in 0..width {
            let start = (y * width + x) * 4;
            let pixel = image.as_raw()[start..start + 4].try_into().unwrap();
            let index = indices.index(pixel);
            let offset = x * bits;
            row[offset / 8] |= index << (8 - bits - offset % 8);
        }
    }
    encoder
        .write_header()
        .map_err(convert_error)?
        .write_image_data(&packed)
        .map_err(convert_error)?;
    Ok(())
}

enum Indices {
    Exact(BTreeMap<[u8; 4], u8>),
    Quantized(Vec<u8>),
}

impl Indices {
    fn index(&self, pixel: [u8; 4]) -> u8 {
        match self {
            Self::Exact(lookup) => lookup[&pixel],
            Self::Quantized(_) if pixel[3] == 0 => 0,
            Self::Quantized(lookup) => lookup[bin(pixel)],
        }
    }
}

fn palette(image: &RgbaImage, limit: usize) -> (Vec<[u8; 4]>, Indices) {
    let mut exact = BTreeMap::new();
    let mut colors = Vec::new();
    for pixel in image.pixels() {
        let slot = exact.entry(pixel.0);
        if let std::collections::btree_map::Entry::Vacant(slot) = slot {
            if colors.len() == limit {
                return quantize(image, limit);
            }
            slot.insert(colors.len() as u8);
            colors.push(pixel.0);
        }
    }
    (colors, Indices::Exact(exact))
}

fn bin(pixel: [u8; 4]) -> usize {
    pixel
        .into_iter()
        .fold(0, |key, channel| (key << 4) | usize::from(channel >> 4))
}

#[derive(Clone, Copy, Default)]
struct Bin {
    count: u64,
    sum: [u64; 4],
}

impl Bin {
    fn center(self) -> [u8; 4] {
        self.sum
            .map(|total| ((total + self.count / 2) / self.count) as u8)
    }
}

struct Sample {
    index: usize,
    channels: Bin,
    color: [u8; 4],
}

struct Group {
    range: Range<usize>,
    population: u64,
    score: u64,
    axis: usize,
}

impl Group {
    fn from_range(samples: &[Sample], range: Range<usize>) -> Self {
        let mut min = [255_u8; 4];
        let mut max = [0_u8; 4];
        let mut population = 0;
        for sample in &samples[range.clone()] {
            population += sample.channels.count;
            for channel in 0..4 {
                min[channel] = min[channel].min(sample.color[channel]);
                max[channel] = max[channel].max(sample.color[channel]);
            }
        }
        let mut axis = 0;
        let mut variation = 0;
        for channel in 0..4 {
            let deviation = u64::from(max[channel] - min[channel]).pow(2);
            if deviation > variation {
                variation = deviation;
                axis = channel;
            }
        }
        let score = if range.len() < 2 {
            0
        } else {
            variation * population
        };
        Self {
            range,
            population,
            score,
            axis,
        }
    }

    fn split(&self, samples: &mut [Sample]) -> [Self; 2] {
        let part = &mut samples[self.range.clone()];
        part.sort_unstable_by_key(|sample| (sample.color[self.axis], sample.index));
        let target = self.population.div_ceil(2);
        let mut count = 0;
        let offset = part
            .iter()
            .position(|sample| {
                count += sample.channels.count;
                count >= target
            })
            .map_or(1, |index| (index + 1).min(part.len() - 1));
        let split = self.range.start + offset;
        [
            Self::from_range(samples, self.range.start..split),
            Self::from_range(samples, split..self.range.end),
        ]
    }
}

fn quantize(image: &RgbaImage, limit: usize) -> (Vec<[u8; 4]>, Indices) {
    let mut bins = vec![Bin::default(); BINS];
    let mut transparent = false;
    for pixel in image.pixels() {
        if pixel[3] == 0 {
            transparent = true;
        } else {
            let sample = &mut bins[bin(pixel.0)];
            sample.count += 1;
            for (sum, channel) in sample.sum.iter_mut().zip(pixel.0) {
                *sum += u64::from(channel);
            }
        }
    }
    let mut colors = Vec::with_capacity(limit);
    if transparent {
        colors.push([0; 4]);
    }
    let mut samples: Vec<_> = bins
        .into_iter()
        .enumerate()
        .filter_map(|(index, channels)| {
            (channels.count > 0).then(|| Sample {
                index,
                color: channels.center(),
                channels,
            })
        })
        .collect();
    let mut indices = vec![0; BINS];
    if samples.is_empty() {
        return (colors, Indices::Quantized(indices));
    }

    let mut groups = vec![Group::from_range(&samples, 0..samples.len())];
    while groups.len() + colors.len() < limit {
        let Some((index, _)) = groups
            .iter()
            .enumerate()
            .filter(|(_, group)| group.score > 0)
            .max_by_key(|(_, group)| group.score)
        else {
            break;
        };
        let [left, right] = groups[index].split(&mut samples);
        groups[index] = left;
        groups.push(right);
    }
    let first_color = colors.len();
    for group in groups {
        let mut channels = Bin::default();
        for sample in &samples[group.range] {
            channels.count += sample.channels.count;
            for (sum, value) in channels.sum.iter_mut().zip(sample.channels.sum) {
                *sum += value;
            }
        }
        colors.push(channels.center());
    }
    for sample in samples {
        let color = &sample.color;
        let index = colors[first_color..]
            .iter()
            .enumerate()
            .min_by_key(|(_, target)| {
                target
                    .iter()
                    .zip(color)
                    .map(|(&a, &b)| u32::from(a.abs_diff(b)).pow(2))
                    .sum::<u32>()
            })
            .map_or(first_color, |(i, _)| first_color + i);
        indices[sample.index] = index as u8;
    }
    (colors, Indices::Quantized(indices))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use std::io::Cursor;

    #[test]
    fn quantization_is_deterministic_and_preserves_transparent_background() {
        let original = RgbaImage::from_fn(67, 51, |x, y| {
            if x < 3 {
                Rgba([200, (x * 30) as u8, (y * 3) as u8, 0])
            } else {
                Rgba([(x * 11) as u8, (x * 7 + y) as u8, (y * 17) as u8, 255])
            }
        });
        let encode = || {
            let mut bytes = Vec::new();
            write_indexed(&original, &mut bytes, 4, PngCompression::Fast).unwrap();
            bytes
        };
        let first = encode();
        assert_eq!(first, encode());
        let index = png::Decoder::new(Cursor::new(&first)).read_info().unwrap();
        let colors = index.info().palette.as_ref().unwrap();
        assert_eq!(colors.len() / 3, 16);
        assert_eq!(index.info().trns.as_ref().unwrap().as_ref(), [0]);
        let decoded = image::load_from_memory_with_format(&first, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert!(
            decoded
                .enumerate_pixels()
                .all(|(x, _, pixel)| pixel[3] == if x < 3 { 0 } else { 255 })
        );
    }
}
