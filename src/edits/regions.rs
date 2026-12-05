use super::Crop;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum CropSize {
    #[default]
    Ratio,
    Pixels,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct FixedCrop {
    pub region: Crop,
    pub size: CropSize,
    pub ratio: [u32; 2],
    pub pixels: [u32; 2],
}

impl Default for FixedCrop {
    fn default() -> Self {
        Self {
            region: Crop::default(),
            size: CropSize::Ratio,
            ratio: [1, 1],
            pixels: [100, 100],
        }
    }
}

impl Crop {
    pub(crate) fn bounds(&self, width: u32, height: u32) -> [u32; 4] {
        let first = |edge: u32, progress: f32| {
            ((edge as f64 * f64::from(progress.clamp(0.0, 1.0)) + 0.000_5).floor() as u32)
                .min(edge - 1)
        };
        let last = |edge: u32, progress: f32, start: u32| {
            ((edge as f64 * f64::from(progress.clamp(0.0, 1.0)) - 0.000_5).ceil() as u32)
                .clamp(start + 1, edge)
        };
        let (x, y) = (first(width, self.left), first(height, self.top));
        [
            x,
            y,
            last(width, self.right, x) - x,
            last(height, self.bottom, y) - y,
        ]
    }
}

impl FixedCrop {
    pub(crate) fn bounds(&self, width: u32, height: u32) -> io::Result<[u32; 4]> {
        let [x, y, sw, sh] = self.region.bounds(width, height);
        let [w, h] = match self.size {
            CropSize::Ratio => {
                let [a, b] = self.ratio;
                if a == 0 || b == 0 {
                    return Err(io::Error::other("縦横比には1以上の値を指定してください"));
                }
                let divisor = gcd(a, b);
                let (rw, rh) = (a / divisor, b / divisor);
                let factor = (sw / rw).min(sh / rh);
                [rw * factor, rh * factor]
            }
            CropSize::Pixels => self.pixels,
        };
        if w == 0 || h == 0 || w > width || h > height {
            return Err(io::Error::other(
                "切り抜く範囲が指定の比率またはピクセル寸法より小さすぎます",
            ));
        }
        let left = (x + sw / 2).saturating_sub(w / 2).min(width - w);
        let top = (y + sh / 2).saturating_sub(h / 2).min(height - h);
        Ok([left, top, w, h])
    }
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b > 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum AlphaMode {
    #[default]
    ColorKey,
    Opaque,
    Luminance,
    Invert,
}

pub(super) fn alpha(
    image: &mut RgbaImage,
    mode: AlphaMode,
    color: [u8; 3],
    tolerance: u8,
    feather: u8,
) {
    for pixel in image.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        pixel[3] = match mode {
            AlphaMode::Opaque => 255,
            AlphaMode::Luminance => super::luma([r, g, b]),
            AlphaMode::Invert => 255 - a,
            AlphaMode::ColorKey => {
                let [kr, kg, kb] = color;
                let distance = r.abs_diff(kr).max(g.abs_diff(kg)).max(b.abs_diff(kb));
                let step = u32::from(distance.saturating_sub(tolerance));
                let feather = u32::from(feather.max(1));
                ((u32::from(a) * step.min(feather) + feather / 2) / feather) as u8
            }
        };
    }
}

pub(super) fn red_eye(image: &mut RgbaImage, regions: &[Crop], strength: u8) {
    let (width, height) = image.dimensions();
    for region in regions {
        let [left, top, w, h] = region.bounds(width, height);
        for y in 0..h {
            let dy = (2.0 * y as f32 + 1.0) / h as f32 - 1.0;
            for x in 0..w {
                let dx = (2.0 * x as f32 + 1.0) / w as f32 - 1.0;
                let edge = ((1.0 - dx * dx - dy * dy) * 4.0).clamp(0.0, 1.0);
                if edge == 0.0 {
                    continue;
                }
                let pixel = image.get_pixel_mut(left + x, top + y);
                let [r, g, b, _] = pixel.0;
                let difference = r.saturating_sub(g.max(b));
                if difference > 12 {
                    let redness = f32::from(difference.saturating_sub(12)).min(32.0) / 32.0;
                    let weight = edge * redness * f32::from(strength.min(100)) / 100.0;
                    let neutral = (f32::from(g) + f32::from(b)) / 2.0;
                    pixel[0] = (f32::from(r) + (neutral - f32::from(r)) * weight).round() as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::Edit;
    use image::Rgba;

    #[test]
    fn fixed_crop_presets_preserve_ratio_and_pin_exact_size_inside_source() {
        let preset: FixedCrop = serde_json::from_str(r#"{"ratio":[160,90]}"#).unwrap();
        let result = Edit::FixedCrop(preset)
            .apply(RgbaImage::new(55, 42))
            .unwrap();
        assert_eq!(result.dimensions(), (48, 27));
        let preset = FixedCrop {
            region: Crop {
                left: 0.85,
                top: 0.8,
                ..Default::default()
            },
            size: CropSize::Pixels,
            pixels: [25, 16],
            ..Default::default()
        };
        assert_eq!(preset.bounds(55, 42).unwrap(), [30, 26, 25, 16]);
        assert!(preset.bounds(20, 42).is_err());
    }

    #[test]
    fn color_key_uses_existing_alpha_and_opaque_restores_the_original_channels() {
        let mut image = RgbaImage::from_fn(3, 1, |x, _| {
            Rgba(
                [
                    [250, 250, 250, 211],
                    [240, 250, 250, 128],
                    [220, 250, 250, 73],
                ][x as usize],
            )
        });
        alpha(&mut image, AlphaMode::ColorKey, [250; 3], 5, 10);
        assert_eq!(image[(0, 0)][3], 0);
        assert_eq!(image[(1, 0)][3], 64);
        assert_eq!(image[(2, 0)][3], 73);
        alpha(&mut image, AlphaMode::Opaque, [0; 3], 0, 0);
        assert_eq!(image[(1, 0)].0, [240, 250, 250, 255]);
    }

    #[test]
    fn eye_correction_uses_selected_ellipsis_and_preserves_other_pixels() {
        let red = Rgba([211, 43, 51, 181]);
        let mut image = RgbaImage::from_pixel(30, 20, red);
        image[(13, 10)] = Rgba([60, 80, 90, 123]);
        let eye = Crop {
            left: 0.3,
            top: 0.25,
            right: 0.7,
            bottom: 0.75,
        };
        red_eye(&mut image, &[eye], 100);
        assert_eq!(image[(14, 9)].0, [47, 43, 51, 181]);
        assert_eq!(image[(13, 10)].0, [60, 80, 90, 123]);
        assert_eq!(image[(9, 5)], red);
        assert_eq!(image[(2, 2)], red);
    }
}
