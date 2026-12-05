use crate::photos::Decoder;
use image::RgbaImage;
use std::path::PathBuf;
use windows::Win32::Foundation::{GlobalFree, HWND};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows::Win32::UI::Controls::Dialogs::*;
use windows::core::w;

#[derive(Clone, Copy)]
pub struct Options {
    pub margin_mm: f64,
    pub fill: bool,
    pub grayscale: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            margin_mm: 12.0,
            fill: false,
            grayscale: false,
        }
    }
}

pub struct Printer(HDC);

// The print dialog gives us an owned DC. The main thread hands it off without using it again.
unsafe impl Send for Printer {}

impl Drop for Printer {
    fn drop(&mut self) {
        let _ = unsafe { DeleteDC(self.0) };
    }
}

pub fn select(owner: HWND) -> Result<Option<Printer>, String> {
    let mut dialog = PRINTDLGW {
        lStructSize: std::mem::size_of::<PRINTDLGW>() as u32,
        hwndOwner: owner,
        Flags: PD_RETURNDC
            | PD_USEDEVMODECOPIESANDCOLLATE
            | PD_NOSELECTION
            | PD_NOPAGENUMS
            | PD_HIDEPRINTTOFILE
            | PD_DISABLEPRINTTOFILE,
        nCopies: 1,
        ..Default::default()
    };
    let selected = unsafe { PrintDlgW(&mut dialog).as_bool() };
    let error = if selected {
        0
    } else {
        unsafe { CommDlgExtendedError() }.0
    };
    for memory in [dialog.hDevNames, dialog.hDevMode] {
        if !memory.is_invalid() {
            let _ = unsafe { GlobalFree(Some(memory)) };
        }
    }
    let printer = (!dialog.hDC.is_invalid()).then(|| Printer(dialog.hDC));
    if selected {
        return printer
            .map(Some)
            .ok_or_else(|| "プリンター設定を取得できません".into());
    }
    if error == 0 {
        Ok(None)
    } else {
        Err(format!("印刷画面を開けません ({error:#x})"))
    }
}

pub fn print(
    printer: Printer,
    options: Options,
    paths: &[PathBuf],
    proceed: impl FnMut(usize) -> bool,
) -> Result<(), String> {
    print_document(
        printer,
        options,
        paths,
        windows::core::PCWSTR::null(),
        proceed,
    )
}

fn print_document(
    printer: Printer,
    options: Options,
    paths: &[PathBuf],
    destination: windows::core::PCWSTR,
    mut proceed: impl FnMut(usize) -> bool,
) -> Result<(), String> {
    let surface = Surface::for_printer(printer.0, options.margin_mm)?;
    let info = DOCINFOW {
        cbSize: std::mem::size_of::<DOCINFOW>() as i32,
        lpszDocName: w!("XYView 写真"),
        lpszOutput: destination,
        ..Default::default()
    };
    if unsafe { StartDocW(printer.0, &info) } <= 0 {
        return Err("印刷ジョブを開始できませんでした".into());
    }
    let mut document = Document(printer.0, false);
    let decoder = Decoder::new();
    for (index, path) in paths.iter().enumerate() {
        if !proceed(index) {
            return Err("印刷処理を中止しました".into());
        }
        let edge = surface.width.max(surface.height).clamp(256, 6000) as u32;
        let image = if crate::catalog::is_raw(path) {
            decoder.raw(path, edge, false)
        } else {
            decoder.read(path, edge)
        }
        .ok_or_else(|| format!("画像を読み込めません ({})", path.display()))?;
        if unsafe { StartPage(printer.0) } <= 0 {
            return Err("用紙を開始できませんでした".into());
        }
        draw(printer.0, surface, image, options)?;
        if unsafe { EndPage(printer.0) } <= 0 {
            return Err("ページを送信できませんでした".into());
        }
    }
    if !proceed(paths.len()) {
        return Err("印刷処理を中止しました".into());
    }
    if unsafe { EndDoc(printer.0) } <= 0 {
        return Err("印刷ジョブを送信できませんでした".into());
    }
    document.1 = true;
    Ok(())
}

struct Document(HDC, bool);

impl Drop for Document {
    fn drop(&mut self) {
        if !self.1 {
            let _ = unsafe { AbortDoc(self.0) };
        }
    }
}

#[derive(Clone, Copy)]
struct Surface {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    dpi_x: i32,
    dpi_y: i32,
}

impl Surface {
    fn for_printer(dc: HDC, margin_mm: f64) -> Result<Self, String> {
        let capabilities = |cap| unsafe { GetDeviceCaps(Some(dc), cap) };
        let dpi_x = capabilities(LOGPIXELSX);
        let dpi_y = capabilities(LOGPIXELSY);
        let offset_x = capabilities(PHYSICALOFFSETX);
        let offset_y = capabilities(PHYSICALOFFSETY);
        let width = capabilities(HORZRES);
        let height = capabilities(VERTRES);
        let physical_w = capabilities(PHYSICALWIDTH).max(width + offset_x);
        let physical_h = capabilities(PHYSICALHEIGHT).max(height + offset_y);
        let mx = (margin_mm / 25.4 * f64::from(dpi_x)).round() as i32;
        let my = (margin_mm / 25.4 * f64::from(dpi_y)).round() as i32;
        let left = (mx - offset_x).max(0);
        let top = (my - offset_y).max(0);
        let right = (physical_w - mx - offset_x).min(width);
        let bottom = (physical_h - my - offset_y).min(height);
        if right <= left || bottom <= top || dpi_x <= 0 || dpi_y <= 0 {
            return Err("用紙に印刷できる領域がありません。用紙と余白を確認してください".into());
        }
        Ok(Self {
            left,
            top,
            width: right - left,
            height: bottom - top,
            dpi_x,
            dpi_y,
        })
    }
}

fn draw(dc: HDC, surface: Surface, mut image: RgbaImage, options: Options) -> Result<(), String> {
    let (width, height) = image.dimensions();
    let (area, crop) = positions(surface, width, height, options.fill);
    for pixel in image.pixels_mut() {
        let [mut r, mut g, mut b, a] = pixel.0;
        if options.grayscale {
            let value = (54 * u16::from(r) + 183 * u16::from(g) + 19 * u16::from(b)) / 256;
            [r, g, b] = [value as u8; 3];
        }
        let alpha = u16::from(a);
        pixel.0 = [b, g, r, 255]
            .map(|channel| ((alpha * u16::from(channel) + (255 - alpha) * 255) / 255) as u8);
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biBitCount: 32,
            biPlanes: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    let copied = unsafe {
        SetStretchBltMode(dc, HALFTONE);
        StretchDIBits(
            dc,
            area[0],
            area[1],
            area[2],
            area[3],
            crop[0],
            crop[1],
            crop[2],
            crop[3],
            Some(image.as_raw().as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        )
    };
    if copied == GDI_ERROR || copied == 0 {
        Err("印刷ページへ画像を配置できませんでした".into())
    } else {
        Ok(())
    }
}

fn positions(surface: Surface, width: u32, height: u32, fill: bool) -> ([i32; 4], [i32; 4]) {
    let (width, height) = (width as i32, height as i32);
    let image_aspect = f64::from(width) / f64::from(height);
    let page_aspect = (f64::from(surface.width) / f64::from(surface.dpi_x))
        / (f64::from(surface.height) / f64::from(surface.dpi_y));
    if fill {
        let crop_width = (f64::from(height) * page_aspect)
            .round()
            .clamp(1.0, f64::from(width)) as i32;
        let crop_height = (f64::from(width) / page_aspect)
            .round()
            .clamp(1.0, f64::from(height)) as i32;
        (
            [surface.left, surface.top, surface.width, surface.height],
            [
                (width - crop_width) / 2,
                (height - crop_height) / 2,
                crop_width,
                crop_height,
            ],
        )
    } else {
        let scale = image_aspect / page_aspect;
        let w = (f64::from(surface.width) * scale.min(1.0)).round().max(1.0) as i32;
        let h = (f64::from(surface.height) / scale.max(1.0))
            .round()
            .max(1.0) as i32;
        (
            [
                surface.left + (surface.width - w) / 2,
                surface.top + (surface.height - h) / 2,
                w,
                h,
            ],
            [0, 0, width, height],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_physical_aspect_ratio_and_centers_prints() {
        let surface = Surface {
            left: 12,
            top: 14,
            width: 600,
            height: 600,
            dpi_x: 600,
            dpi_y: 300,
        };
        assert_eq!(
            positions(surface, 100, 100, false),
            ([12, 164, 600, 300], [0, 0, 100, 100])
        );
        assert_eq!(
            positions(surface, 100, 100, true),
            ([12, 14, 600, 600], [25, 0, 50, 100])
        );
    }

    #[test]
    fn sends_two_pages_to_the_local_virtual_pdf_printer() {
        use std::os::windows::ffi::OsStrExt;
        if std::env::var_os("XYVIEW_TEST_PDF_PRINTER").is_none() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("テスト印刷.pdf");
        let wide: Vec<u16> = output.as_os_str().encode_wide().chain(Some(0)).collect();
        let input = temp.path().join("写真.png");
        RgbaImage::from_pixel(120, 100, image::Rgba([210, 50, 60, 255]))
            .save(&input)
            .unwrap();
        let dc = unsafe { CreateDCW(w!("WINSPOOL"), w!("Microsoft Print to PDF"), None, None) };
        assert!(
            !dc.is_invalid(),
            "The local virtual PDF printer is unavailable"
        );
        let options = Options {
            grayscale: true,
            ..Options::default()
        };
        print_document(
            Printer(dc),
            options,
            &[input.clone(), input],
            windows::core::PCWSTR(wide.as_ptr()),
            |_| true,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while !output.is_file() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        assert_eq!(
            crate::documents::extract(&output, temp.path(), 1, None, 300, |_| true).unwrap(),
            2
        );
        let rendered = image::open(temp.path().join("テスト印刷-page-001.png"))
            .unwrap()
            .into_rgb8();
        let [r, g, b] = rendered
            .get_pixel(rendered.width() / 2, rendered.height() / 2)
            .0;
        assert!(r < 200 && r.abs_diff(g) < 3 && r.abs_diff(b) < 3);
    }
}
