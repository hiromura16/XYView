use super::{luma, map_rgb};
use image::RgbaImage;

pub(crate) const CURVE_POINTS: [u8; 5] = [0, 64, 128, 192, 255];

pub(super) fn white_balance(image: &mut RgbaImage, warmth: f32, tint: f32) {
    if warmth == 0.0 && tint == 0.0 {
        return;
    }
    let warmth = warmth.clamp(-100.0, 100.0) / 100.0;
    let tint = tint.clamp(-100.0, 100.0) / 100.0;
    let gains = [
        warmth * 0.75 + tint * 0.25,
        -tint * 0.5,
        -warmth * 0.75 + tint * 0.25,
    ]
    .map(f32::exp2);
    let channels: [[u8; 256]; 3] = gains.map(|gain| {
        std::array::from_fn(|value| {
            let srgb = value as f32 / 255.0;
            let linear = if srgb <= 0.04045 {
                srgb / 12.92
            } else {
                ((srgb + 0.055) / 1.055).powf(2.4)
            } * gain;
            let srgb = if linear <= 0.0031308 {
                linear * 12.92
            } else {
                1.055 * linear.powf(1.0 / 2.4) - 0.055
            };
            (srgb * 255.0).round().clamp(0.0, 255.0) as u8
        })
    });
    map_rgb(image, |rgb| {
        std::array::from_fn(|i| channels[i][rgb[i] as usize])
    });
}

pub(super) fn shadows_highlights(image: &mut RgbaImage, shadows: f32, highlights: f32) {
    if shadows == 0.0 && highlights == 0.0 {
        return;
    }
    let shadows = shadows.clamp(-100.0, 100.0) / 100.0;
    let highlights = highlights.clamp(-100.0, 100.0) / 100.0;
    let curve: [u8; 256] = std::array::from_fn(|value| {
        let y = value as f32 / 255.0;
        let low = 1.8 * y * (1.0 - y).powi(4);
        let high = 1.8 * y.powi(4) * (1.0 - y);
        ((y + shadows * low + highlights * high) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    });
    apply_luminance_curve(image, &curve);
}

pub(super) fn auto_contrast(image: &mut RgbaImage, clip: f32) {
    let mut histogram = [0_u64; 256];
    let mut total = 0_u64;
    for pixel in image.pixels() {
        let [r, g, b, alpha] = pixel.0;
        if alpha != 0 {
            histogram[luma([r, g, b]) as usize] += 1;
            total += 1;
        }
    }
    let tail = (total as f32 * (clip.clamp(0.0, 5.0) / 100.0)) as u64;
    let weight = |count: &mut u64, sample: &u64| {
        *count += sample;
        Some(*count)
    };
    let black = histogram
        .iter()
        .scan(0, weight)
        .position(|count| count > tail);
    let white = histogram
        .iter()
        .rev()
        .scan(0, weight)
        .position(|count| count > tail)
        .map(|i| 255 - i);
    if let (Some(black), Some(white)) = (black, white)
        && black < white
    {
        let curve = std::array::from_fn(|value| {
            let value = value.clamp(black, white) - black;
            ((value * 255 + (white - black) / 2) / (white - black)) as u8
        });
        apply_luminance_curve(image, &curve);
    }
}

fn apply_luminance_curve(image: &mut RgbaImage, curve: &[u8; 256]) {
    map_rgb(image, |rgb| {
        let base = u32::from(luma(rgb));
        let target = u32::from(curve[base as usize]);
        if target < base {
            rgb.map(|value| ((u32::from(value) * target + base / 2) / base) as u8)
        } else if target > base {
            let distance = 255 - base;
            rgb.map(|value| {
                let value = u32::from(value);
                (value + ((255 - value) * (target - base) + distance / 2) / distance) as u8
            })
        } else {
            rgb
        }
    });
}

pub(super) fn curve(image: &mut RgbaImage, values: &[u8; 5]) {
    let mut table = [0_u8; 256];
    for (range, values) in CURVE_POINTS.windows(2).zip(values.windows(2)) {
        let start = range[0] as usize;
        let end = range[1] as usize;
        let width = end - start;
        for (step, output) in table[start..=end].iter_mut().enumerate() {
            let first = values[0] as usize * (width - step);
            let second = values[1] as usize * step;
            *output = ((first + second + width / 2) / width) as u8;
        }
    }
    map_rgb(image, |rgb| rgb.map(|channel| table[channel as usize]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn white_balance_preserves_alpha_and_adjusts_the_expected_channels() {
        let original = Rgba([100, 100, 100, 91]);
        let mut image = RgbaImage::from_pixel(1, 1, original);
        white_balance(&mut image, 0.0, 0.0);
        assert_eq!(*image.get_pixel(0, 0), original);
        white_balance(&mut image, 70.0, 0.0);
        let [red, green, blue, alpha] = image.get_pixel(0, 0).0;
        assert!(red > green && green > blue);
        assert_eq!(alpha, 91);
    }

    #[test]
    fn tonal_adjustments_control_brightness_and_ignore_transparent_outliers() {
        let mut image = RgbaImage::from_fn(5, 1, |x, _| {
            let (value, alpha) = [(0, 0), (40, 255), (120, 100), (216, 255), (255, 0)][x as usize];
            Rgba([value, value, value, alpha])
        });
        let original = image.clone();
        shadows_highlights(&mut image, 60.0, -60.0);
        assert!(image[(1, 0)][0] > 40);
        assert!(image[(3, 0)][0] < 216);
        curve(&mut image, &CURVE_POINTS);
        assert_eq!(image[(2, 0)][3], 100);
        curve(&mut image, &[0, 64, 156, 192, 255]);
        assert!(image[(2, 0)][0] > 120);

        let mut image = original;
        auto_contrast(&mut image, 0.0);
        assert_eq!(image[(1, 0)].0, [0, 0, 0, 255]);
        assert_eq!(image[(3, 0)].0, [255, 255, 255, 255]);
    }
}
