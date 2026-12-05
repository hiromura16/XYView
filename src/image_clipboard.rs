use arboard::{Clipboard, ImageData};
use image::RgbaImage;
use std::borrow::Cow;

pub fn receive() -> Result<RgbaImage, String> {
    let mut clipboard =
        Clipboard::new().map_err(|error| format!("クリップボードを開けません ({error})"))?;
    let image = clipboard
        .get_image()
        .map_err(|error| format!("クリップボードの画像を読み込めません ({error})"))?;
    pixels_from(image)
}

fn pixels_from(image: ImageData<'_>) -> Result<RgbaImage, String> {
    let width = u32::try_from(image.width).map_err(|error| error.to_string())?;
    let height = u32::try_from(image.height).map_err(|error| error.to_string())?;
    crate::edits::check_size(width, height).map_err(|error| error.to_string())?;
    RgbaImage::from_raw(width, height, image.bytes.into_owned())
        .ok_or_else(|| "クリップボードの画像データが不足しています".into())
}

pub fn send(image: &RgbaImage) -> Result<(), String> {
    let mut clipboard =
        Clipboard::new().map_err(|error| format!("クリップボードを開けません ({error})"))?;
    clipboard
        .set_image(ImageData {
            width: image.width() as usize,
            height: image.height() as usize,
            bytes: Cow::Borrowed(image.as_raw()),
        })
        .map_err(|error| format!("画像をクリップボードにコピーできません ({error})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_clipboard_rgba_into_editor_pixels() {
        let pixels = pixels_from(ImageData {
            width: 2,
            height: 1,
            bytes: Cow::Borrowed(&[44, 66, 99, 33, 0, 200, 100, 255]),
        })
        .unwrap();
        assert_eq!(pixels[(0, 0)].0, [44, 66, 99, 33]);
        assert_eq!(pixels[(1, 0)].0, [0, 200, 100, 255]);
        assert!(
            pixels_from(ImageData {
                width: 2,
                height: 1,
                bytes: Cow::Borrowed(&[0; 4])
            })
            .is_err()
        );
    }
}
