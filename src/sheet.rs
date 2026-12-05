use crate::photos::Decoder;
use image::{ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder, imageops};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::core::w;

const MAX_EDGE: u64 = 16_384;
const MAX_PIXELS: u64 = 40_000_000;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Contact,
    Horizontal,
    Vertical,
    Mosaic,
}

impl Layout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Contact => "コンタクトシート",
            Self::Horizontal => "横ストリップ",
            Self::Vertical => "縦ストリップ",
            Self::Mosaic => "モザイク（セルいっぱいに配置）",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Recipe {
    pub layout: Layout,
    pub columns: u32,
    pub width: u32,
    pub height: u32,
    pub gap: u32,
    pub names: bool,
    pub font_size: u32,
    pub background: [u8; 3],
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            layout: Layout::Contact,
            columns: 4,
            width: 240,
            height: 180,
            gap: 12,
            names: true,
            font_size: 16,
            background: [247, 248, 250],
        }
    }
}

pub struct Geometry {
    pub width: u32,
    pub height: u32,
    columns: usize,
    label_height: u32,
}

impl Recipe {
    pub fn geometry(self, count: usize) -> Result<Geometry, &'static str> {
        if count == 0 {
            return Err("配置できる静止画がありません");
        }
        let columns = match self.layout {
            Layout::Contact | Layout::Mosaic => (self.columns.max(1) as usize).min(count),
            Layout::Horizontal => count,
            Layout::Vertical => 1,
        };
        let rows = count.div_ceil(columns);
        let label_height = if self.names { self.font_size + 8 } else { 0 };
        let gap = u64::from(self.gap);
        let width = columns as u64 * (u64::from(self.width) + gap) + gap;
        let height = rows as u64 * (u64::from(self.height + label_height) + gap) + gap;
        if width > MAX_EDGE || height > MAX_EDGE || width * height > MAX_PIXELS {
            return Err(
                "出力は各辺16,384ピクセル、合計4,000万画素までです。枚数かセル寸法を減らしてください",
            );
        }
        Ok(Geometry {
            width: width as u32,
            height: height as u32,
            columns,
            label_height,
        })
    }
}

pub fn save(
    recipe: Recipe,
    paths: &[PathBuf],
    target: &Path,
    mut proceed: impl FnMut(usize) -> bool,
) -> Result<(), String> {
    let grid = recipe.geometry(paths.len())?;
    let [red, green, blue] = recipe.background;
    let mut output = RgbaImage::from_pixel(grid.width, grid.height, Rgba([red, green, blue, 255]));
    let mut label = if recipe.names {
        Some(Label::new(
            recipe.width,
            grid.label_height,
            recipe.font_size,
        )?)
    } else {
        None
    };
    let decoder = Decoder::new();
    for (index, path) in paths.iter().enumerate() {
        if !proceed(index) {
            return Err("作成を中止しました".into());
        }
        let edge = recipe.width.max(recipe.height);
        let edge = if recipe.layout == Layout::Mosaic {
            edge.saturating_mul(2)
        } else {
            edge
        };
        let bitmap = if crate::catalog::is_raw(path) {
            decoder.raw(path, edge, true)
        } else {
            decoder.read(path, edge)
        }
        .ok_or_else(|| format!("画像を読み込めません ({})", path.display()))?;
        let column = (index % grid.columns) as u32;
        let row = (index / grid.columns) as u32;
        let left = recipe.gap + column * (recipe.width + recipe.gap);
        let top = recipe.gap + row * (recipe.height + grid.label_height + recipe.gap);
        if recipe.layout == Layout::Mosaic {
            let tile = image::DynamicImage::ImageRgba8(bitmap)
                .resize_to_fill(recipe.width, recipe.height, imageops::FilterType::Triangle)
                .into_rgba8();
            imageops::overlay(&mut output, &tile, i64::from(left), i64::from(top));
        } else {
            let bitmap = if bitmap.width() > recipe.width || bitmap.height() > recipe.height {
                imageops::thumbnail(&bitmap, recipe.width, recipe.height)
            } else {
                bitmap
            };
            imageops::overlay(
                &mut output,
                &bitmap,
                i64::from(left + (recipe.width - bitmap.width()) / 2),
                i64::from(top + (recipe.height - bitmap.height()) / 2),
            );
        }
        if let Some(label) = &mut label
            && let Some(name) = path.file_name()
        {
            label.draw(&mut output, left, top + recipe.height, name)?;
        }
    }
    if !proceed(paths.len()) {
        return Err("作成を中止しました".into());
    }
    let parent = target.parent().ok_or("保存先フォルダを指定してください")?;
    let mut pending = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    PngEncoder::new(pending.as_file_mut())
        .write_image(
            output.as_raw(),
            output.width(),
            output.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| error.to_string())?;
    if !proceed(paths.len()) {
        return Err("作成を中止しました".into());
    }
    pending
        .persist_noclobber(target)
        .map_err(|error| format!("新しいPNGを保存できません ({error})"))?;
    Ok(())
}

pub(crate) fn raster_text(
    text: &str,
    width: u32,
    height: u32,
    size: u32,
    [r, g, b]: [u8; 3],
) -> Result<RgbaImage, String> {
    raster_text_with_flags(
        text,
        width,
        height,
        size,
        [r, g, b],
        DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
    )
}

pub(crate) fn raster_text_block(
    text: &str,
    width: u32,
    height: u32,
    size: u32,
    color: [u8; 3],
) -> Result<RgbaImage, String> {
    use windows::Win32::Graphics::Gdi::{DT_EDITCONTROL, DT_WORDBREAK};
    raster_text_with_flags(
        text,
        width,
        height,
        size,
        color,
        DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL,
    )
}

fn raster_text_with_flags(
    text: &str,
    width: u32,
    height: u32,
    size: u32,
    [r, g, b]: [u8; 3],
    flags: DRAW_TEXT_FORMAT,
) -> Result<RgbaImage, String> {
    let mut label = Label::new(width, height, size)?;
    let coverage = label.mask(std::ffi::OsStr::new(text), flags)?;
    Ok(RgbaImage::from_fn(width, height, |x, y| {
        let alpha = coverage[((y * width + x) * 4) as usize];
        Rgba([r, g, b, alpha])
    }))
}

struct Label {
    dc: HDC,
    bitmap: HGDIOBJ,
    font: HGDIOBJ,
    bits: *mut u8,
    width: u32,
    height: u32,
}

impl Label {
    fn new(width: u32, height: u32, font_size: u32) -> Result<Self, String> {
        // The temporary DC and top-down bitmap belong exclusively to this worker thread.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err("ラベル描画を開始できません".into());
            }
            let mut label = Self {
                dc,
                bitmap: HGDIOBJ::default(),
                font: HGDIOBJ::default(),
                bits: std::ptr::null_mut(),
                width,
                height,
            };
            let mut bits = std::ptr::null_mut();
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            label.bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|error| error.to_string())?
                .into();
            label.bits = bits.cast();
            if label.bits.is_null() || SelectObject(dc, label.bitmap).is_invalid() {
                return Err("ラベル用の画像を準備できません".into());
            }
            label.font = CreateFontW(
                -(font_size as i32),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Yu Gothic UI"),
            )
            .into();
            if label.font.is_invalid() || SelectObject(dc, label.font).is_invalid() {
                return Err("ラベル用のフォントを開けません".into());
            }
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00ff_ffff));
            Ok(label)
        }
    }

    fn draw(
        &mut self,
        output: &mut RgbaImage,
        left: u32,
        top: u32,
        name: &std::ffi::OsStr,
    ) -> Result<(), String> {
        let (width, height) = (self.width, self.height);
        let pixels = self.mask(
            name,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        )?;
        let base = output.get_pixel(left, top).0;
        let foreground = if 54 * u32::from(base[0])
            + 183 * u32::from(base[1])
            + 19 * u32::from(base[2])
            > 32_768
        {
            22
        } else {
            245
        };
        for y in 0..height {
            for x in 0..width {
                let coverage = u32::from(pixels[((y * width + x) * 4) as usize]);
                if coverage > 0 {
                    let pixel = output.get_pixel_mut(left + x, top + y);
                    for channel in &mut pixel.0[..3] {
                        *channel = ((u32::from(*channel) * (255 - coverage)
                            + foreground * coverage)
                            / 255) as u8;
                    }
                }
            }
        }
        Ok(())
    }

    fn mask(&mut self, name: &std::ffi::OsStr, flags: DRAW_TEXT_FORMAT) -> Result<&[u8], String> {
        use std::os::windows::ffi::OsStrExt;
        let mut name: Vec<u16> = name.encode_wide().collect();
        let mut area = RECT {
            left: 2,
            right: self.width as i32 - 2,
            top: 0,
            bottom: self.height as i32,
        };
        let count = (self.width * self.height * 4) as usize;
        unsafe {
            self.bits.write_bytes(0, count);
            if DrawTextW(self.dc, &mut name, &mut area, flags | DT_NOPREFIX) == 0
                || !GdiFlush().as_bool()
            {
                return Err("文字を描画できませんでした".into());
            }
            Ok(std::slice::from_raw_parts(self.bits, count))
        }
    }
}

impl Drop for Label {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_keeps_order_and_draws_labels_without_overwriting_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("朝の写真 & 木.png");
        let second = dir.path().join("夜景.png");
        RgbaImage::from_pixel(8, 8, Rgba([255, 0, 0, 255]))
            .save(&first)
            .unwrap();
        RgbaImage::from_pixel(8, 8, Rgba([0, 0, 255, 255]))
            .save(&second)
            .unwrap();
        let output = dir.path().join("最初の結果.png");
        let recipe = Recipe {
            layout: Layout::Vertical,
            width: 100,
            height: 64,
            gap: 0,
            ..Recipe::default()
        };
        let paths = [first, second];
        save(recipe, &paths, &output, |_| true).unwrap();
        let png = image::open(&output).unwrap().into_rgba8();
        assert_eq!(png.dimensions(), (100, 176));
        assert_eq!(png.get_pixel(50, 32).0, [255, 0, 0, 255]);
        assert_eq!(png.get_pixel(50, 120).0, [0, 0, 255, 255]);
        assert!((64..88).any(|y| (0..100).any(|x| png.get_pixel(x, y).0[0] < 200)));
        let before = std::fs::read(&output).unwrap();
        assert!(save(recipe, &paths, &output, |_| true).is_err());
        assert_eq!(std::fs::read(&output).unwrap(), before);
        assert!(recipe.geometry(50_000).is_err());
    }
}
