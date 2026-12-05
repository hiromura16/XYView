use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum NoiseMode {
    #[default]
    Smooth,
    Speckles,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum EdgeMode {
    #[default]
    Monochrome,
    Overlay,
}

pub(super) fn denoise(
    mut image: RgbaImage,
    mode: NoiseMode,
    radius: u8,
    sensitivity: u8,
    strength: u8,
) -> RgbaImage {
    if strength == 0 {
        return image;
    }
    match mode {
        NoiseMode::Smooth => {
            let radius = i64::from(radius.clamp(1, 5));
            let weights: [u32; 256] = std::array::from_fn(|difference| {
                let distance = difference as u32;
                let range = u32::from(sensitivity.max(1));
                let close = range.saturating_sub(distance) * 16 / range;
                close * close
            });
            let across = RgbaImage::from_fn(image.width(), image.height(), |x, y| {
                bilateral_pixel(&image, x, y, radius, &weights, true)
            });
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                *pixel = mix(
                    *pixel,
                    bilateral_pixel(&across, x, y, radius, &weights, false),
                    strength,
                );
            }
            image
        }
        NoiseMode::Speckles => RgbaImage::from_fn(image.width(), image.height(), |x, y| {
            let center = *image.get_pixel(x, y);
            if center[3] == 0 {
                return center;
            }
            let mut peers = [(0, center); 9];
            let mut count = 0;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let pixel = sample(&image, x, y, dx, dy);
                    if pixel[3] > 0 {
                        peers[count] = (luma(pixel), pixel);
                        count += 1;
                    }
                }
            }
            let (_, median) = peers[..count]
                .select_nth_unstable_by_key(count / 2, |(value, _)| *value)
                .1;
            mix(center, *median, strength)
        }),
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum FrameStyle {
    #[default]
    Matte,
    Double,
    Shadow,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct PictureFrame {
    pub style: FrameStyle,
    pub rim: u32,
    pub inset: u32,
    pub outer: [u8; 4],
    pub inner: [u8; 4],
}

impl Default for PictureFrame {
    fn default() -> Self {
        Self {
            style: FrameStyle::Matte,
            rim: 14,
            inset: 20,
            outer: [30, 29, 27, 255],
            inner: [245, 242, 233, 255],
        }
    }
}

pub(super) fn frame(image: &RgbaImage, options: &PictureFrame) -> std::io::Result<RgbaImage> {
    let pad = options.rim.saturating_add(options.inset);
    let extra = match options.style {
        FrameStyle::Matte => options.inset / 2,
        _ => 0,
    };
    let width = image.width().saturating_add(pad.saturating_mul(2));
    let height = image
        .height()
        .saturating_add(pad.saturating_mul(2))
        .saturating_add(extra);
    super::check_size(width, height)?;
    let mut framed = match options.style {
        FrameStyle::Matte | FrameStyle::Double => RgbaImage::from_fn(width, height, |x, y| {
            let edge = x.min(y).min(width - 1 - x).min(height - 1 - y);
            let color = match options.style {
                FrameStyle::Double
                    if edge >= pad.saturating_sub(options.inset.div_ceil(3)) && edge < pad =>
                {
                    options.inner
                }
                FrameStyle::Matte if edge >= options.rim => options.inner,
                _ => options.outer,
            };
            Rgba(color)
        }),
        FrameStyle::Shadow => {
            let blur = options.inset.min(30);
            let offset = options.rim.min(30);
            let min = pad.saturating_add(offset);
            let right = min + image.width().saturating_sub(1);
            let bottom = min + image.height().saturating_sub(1);
            RgbaImage::from_fn(width, height, |x, y| {
                let dx = x.abs_diff(x.clamp(min, right));
                let dy = y.abs_diff(y.clamp(min, bottom));
                let distance = dx.max(dy);
                let amount = if distance == 0 {
                    options.inner[3]
                } else if blur == 0 || distance >= blur {
                    0
                } else {
                    (u32::from(options.inner[3]) * (blur - distance) / blur) as u8
                };
                let mut background = Rgba(options.outer);
                if amount > 0 {
                    use image::Pixel;
                    let [r, g, b, _] = options.inner;
                    background.blend(&Rgba([r, g, b, amount]));
                }
                background
            })
        }
    };
    image::imageops::overlay(&mut framed, image, i64::from(pad), i64::from(pad));
    Ok(framed)
}

fn luma(Rgba([r, g, b, _]): Rgba<u8>) -> u8 {
    super::luma([r, g, b])
}

fn sample(image: &RgbaImage, x: u32, y: u32, dx: i64, dy: i64) -> Rgba<u8> {
    let x = (i64::from(x) + dx).clamp(0, i64::from(image.width()) - 1) as u32;
    let y = (i64::from(y) + dy).clamp(0, i64::from(image.height()) - 1) as u32;
    *image.get_pixel(x, y)
}

fn bilateral_pixel(
    image: &RgbaImage,
    x: u32,
    y: u32,
    radius: i64,
    weights: &[u32; 256],
    horizontal: bool,
) -> Rgba<u8> {
    let center = *image.get_pixel(x, y);
    if center[3] == 0 {
        return center;
    }
    let center_luma = luma(center);
    let mut totals = [0_u32; 3];
    let mut sum = 0;
    for offset in -radius..=radius {
        let (dx, dy) = if horizontal { (offset, 0) } else { (0, offset) };
        let peer = sample(image, x, y, dx, dy);
        let difference = center_luma.abs_diff(luma(peer));
        let weight =
            weights[difference as usize] * (radius + 1 - offset.abs()) as u32 * u32::from(peer[3]);
        sum += weight;
        for (total, channel) in totals.iter_mut().zip(peer.0) {
            *total += u32::from(channel) * weight;
        }
    }
    let [r, g, b] = totals.map(|total| ((total + sum / 2) / sum) as u8);
    Rgba([r, g, b, center[3]])
}

fn mix(base: Rgba<u8>, target: Rgba<u8>, amount: u8) -> Rgba<u8> {
    let amount = u32::from(amount.min(100));
    Rgba(std::array::from_fn(|channel| {
        if channel == 3 {
            base[3]
        } else {
            ((u32::from(base[channel]) * (100 - amount) + u32::from(target[channel]) * amount + 50)
                / 100) as u8
        }
    }))
}

pub(super) fn edges(
    image: &RgbaImage,
    mode: EdgeMode,
    threshold: u8,
    color: [u8; 3],
    strength: u8,
) -> RgbaImage {
    RgbaImage::from_fn(image.width(), image.height(), |x, y| {
        let pixel = *image.get_pixel(x, y);
        let center = i32::from(luma(pixel));
        let value = |dx, dy| {
            let peer = sample(image, x, y, dx, dy);
            if peer[3] == 0 {
                center
            } else {
                i32::from(luma(peer))
            }
        };
        let (nw, n, ne) = (value(-1, -1), value(0, -1), value(1, -1));
        let (w, e) = (value(-1, 0), value(1, 0));
        let (sw, s, se) = (value(-1, 1), value(0, 1), value(1, 1));
        let gx = (ne + 2 * e + se) - (nw + 2 * w + sw);
        let gy = (sw + 2 * s + se) - (nw + 2 * n + ne);
        let raw = ((gx.abs() + gy.abs()) / 4).min(255) as u8;
        let contrast = u32::from(raw.saturating_sub(threshold)) * 255
            / u32::from(255_u8.saturating_sub(threshold).max(1));
        match mode {
            EdgeMode::Monochrome => {
                let line = (contrast * u32::from(strength.min(100)) / 100) as u8;
                Rgba([line, line, line, pixel[3]])
            }
            EdgeMode::Overlay => {
                let [r, g, b] = color;
                mix(
                    pixel,
                    Rgba([r, g, b, pixel[3]]),
                    (contrast * u32::from(strength.min(100)) / 255) as u8,
                )
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_frame_preset_survives_reopening_settings() {
        let root = tempfile::tempdir().unwrap();
        let frame = crate::edits::Edit::Frame(PictureFrame {
            style: FrameStyle::Double,
            rim: 9,
            inset: 23,
            outer: [40, 20, 10, 255],
            inner: [200, 190, 160, 147],
        });
        let mut settings = crate::settings::Settings::default();
        settings
            .effect_presets
            .insert("展示用".into(), frame.clone());
        settings.save(Some(root.path())).unwrap();
        let reopened = crate::settings::Settings::load(Some(root.path()));
        assert!(reopened.effect_presets.get("展示用") == Some(&frame));
    }

    #[test]
    fn denoising_removes_impulses_and_preserves_edges_and_alpha() {
        let mut image = RgbaImage::from_fn(12, 7, |x, _| {
            let gray = if x < 6 { 34 } else { 205 };
            Rgba([gray, gray, gray, 137])
        });
        image[(3, 3)] = Rgba([253, 253, 253, 90]);
        let fixed = denoise(image, NoiseMode::Speckles, 1, 20, 100);
        assert_eq!(fixed[(3, 3)].0, [34, 34, 34, 90]);
        assert_eq!(fixed[(5, 3)][0], 34);
        let mut image = fixed;
        image[(3, 3)] = Rgba([43, 43, 43, 90]);
        let smooth = denoise(image, NoiseMode::Smooth, 2, 22, 100);
        assert!(smooth[(3, 3)][0] < 43);
        assert_eq!(smooth[(5, 3)][0], 34);
        assert_eq!(smooth[(6, 3)][0], 205);
        assert_eq!(smooth[(3, 3)][3], 90);
    }

    #[test]
    fn extracts_a_step_edge_and_overlays_color_at_the_same_coordinates() {
        let image = RgbaImage::from_fn(9, 7, |x, _| {
            let gray = if x < 4 { 15 } else { 230 };
            Rgba([gray, gray, gray, 188])
        });
        let outline = edges(&image, EdgeMode::Monochrome, 30, [0, 0, 0], 100);
        assert_eq!(outline[(2, 3)].0, [0, 0, 0, 188]);
        assert!(outline[(3, 3)][0] > 150);
        let colored = edges(&image, EdgeMode::Overlay, 30, [250, 0, 0], 100);
        assert_eq!(colored[(2, 3)], image[(2, 3)]);
        assert!(colored[(3, 3)][0] > 150);
        assert_eq!(colored[(3, 3)][3], 188);
    }

    #[test]
    fn frame_styles_place_mat_stripe_and_shadow_outside_the_original() {
        let source = RgbaImage::from_pixel(20, 13, Rgba([100, 32, 28, 255]));
        let outer = [233, 227, 216, 255];
        let inner = [25, 24, 20, 153];
        for style in [FrameStyle::Matte, FrameStyle::Double, FrameStyle::Shadow] {
            let rendered = frame(
                &source,
                &PictureFrame {
                    style,
                    rim: 5,
                    inset: 6,
                    outer,
                    inner,
                },
            )
            .unwrap();
            assert_eq!(
                rendered.dimensions(),
                (42, 35 + if style == FrameStyle::Matte { 3 } else { 0 })
            );
            assert_eq!(rendered[(0, 0)].0, outer);
            assert_eq!(rendered[(11, 11)], source[(0, 0)]);
            match style {
                FrameStyle::Matte => assert_eq!(rendered[(5, 5)].0, inner),
                FrameStyle::Double => assert_eq!(rendered[(10, 10)].0, inner),
                FrameStyle::Shadow => assert_ne!(rendered[(33, 20)].0, outer),
            }
        }
    }
}
