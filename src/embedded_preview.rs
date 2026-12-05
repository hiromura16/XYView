use crate::metadata_write::{self, Target};
use image::{
    DynamicImage, ImageFormat, ImageReader, RgbaImage, codecs::jpeg::JpegEncoder,
    metadata::Orientation,
};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn can_extract(path: &Path) -> bool {
    crate::catalog::is_raw(path)
        || matches!(
            crate::catalog::extension(path).as_str(),
            "jpg"
                | "jpeg"
                | "jpe"
                | "jfif"
                | "tif"
                | "tiff"
                | "png"
                | "webp"
                | "heif"
                | "heic"
                | "avif"
        )
}

pub(crate) struct Preview {
    pub label: &'static str,
    pub size: [u32; 2],
    pub bytes: u64,
    pub extension: &'static str,
    rank: u8,
    path: PathBuf,
}

impl Preview {
    pub(crate) fn pixels(&self) -> io::Result<RgbaImage> {
        crate::photos::Decoder::new()
            .read_when_wanted(&self.path, 720, false, &|| true)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "埋め込み画像のプレビューを読み込めません",
                )
            })
    }

    pub(crate) fn save(&self, destination: &Path) -> io::Result<PathBuf> {
        let destination = std::path::absolute(destination)?.with_extension(self.extension);
        if destination.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "保存先に同じ名前のファイルがあります",
            ));
        }
        let folder = destination
            .parent()
            .ok_or_else(|| io::Error::other("保存先フォルダを指定してください"))?;
        let mut pending = tempfile::NamedTempFile::new_in(folder)?;
        io::copy(&mut File::open(&self.path)?, pending.as_file_mut())?;
        pending.as_file().sync_all()?;
        pending
            .persist_noclobber(&destination)
            .map_err(|error| error.error)?;
        Ok(destination)
    }
}

pub(crate) struct PreviewSet {
    pub images: Vec<Preview>,
    _workspace: tempfile::TempDir,
}

impl PreviewSet {
    pub(crate) fn open(source: &Path) -> io::Result<Self> {
        Self::read(&metadata_write::program()?, source)
    }

    fn read(program: &Path, source: &Path) -> io::Result<Self> {
        let workspace = tempfile::tempdir()?;
        metadata_write::extract_embedded_images(program, source, workspace.path())?;
        let mut images: Vec<_> = fs::read_dir(workspace.path())?
            .filter_map(Result::ok)
            .filter_map(|entry| inspect(&entry).ok())
            .collect();
        images.sort_unstable_by(|left, right| {
            left.rank
                .cmp(&right.rank)
                .then_with(|| left.path.cmp(&right.path))
        });
        Ok(Self {
            images,
            _workspace: workspace,
        })
    }
}

fn inspect(entry: &fs::DirEntry) -> io::Result<Preview> {
    let meta = entry.metadata()?;
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = entry.path();
    let (rank, label) = match path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| stem.split('-').next())
    {
        Some("ThumbnailImage") => (0, "JPEGサムネイル"),
        Some("ThumbnailTIFF") => (1, "TIFFサムネイル"),
        Some("PhotoshopThumbnail") => (2, "Photoshopのサムネイル"),
        Some("PreviewImage" | "PreviewTIFF" | "PreviewPNG") => (3, "埋め込みプレビュー"),
        Some("JpgFromRaw") => (4, "RAW内のJPEG"),
        Some("OtherImage") => (5, "追加の埋め込み画像"),
        _ => return Err(io::ErrorKind::Unsupported.into()),
    };
    let reader = ImageReader::open(&path)?.with_guessed_format()?;
    let extension = match reader.format() {
        Some(ImageFormat::Jpeg) => "jpg",
        Some(ImageFormat::Tiff) => "tiff",
        Some(ImageFormat::Png) => "png",
        _ => return Err(io::ErrorKind::Unsupported.into()),
    };
    let (width, height) = reader.into_dimensions().map_err(io::Error::other)?;
    Ok(Preview {
        label,
        size: [width, height],
        bytes: meta.len(),
        extension,
        rank,
        path,
    })
}

pub(crate) struct ThumbnailDraft {
    target: Target,
    orientation: u8,
    jpeg: Vec<u8>,
}

impl ThumbnailDraft {
    pub(crate) fn prepare(path: &Path) -> io::Result<Self> {
        let target = metadata_write::embedded_thumbnail_target(path)?;
        let source = crate::jpeg_transform::Source::open(&target.path)?;
        let orientation = source.exif_orientation();
        let mut image =
            DynamicImage::ImageRgba8(source.preview(crate::jpeg_transform::Turn::CAMERA));
        // The embedded pixels follow the source JPEG's stored axes. Viewers apply IFD1 or IFD0 orientation afterwards.
        let inverse = match orientation {
            6 => Orientation::Rotate270,
            8 => Orientation::Rotate90,
            _ => Orientation::from_exif(orientation).unwrap_or(Orientation::NoTransforms),
        };
        image.apply_orientation(inverse);
        if image.width() > 160 || image.height() > 120 {
            image = image.thumbnail(160, 120);
        }
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 82)
            .encode_image(&image.into_rgb8())
            .map_err(io::Error::other)?;
        metadata_write::ensure_current(&target)?;
        Ok(Self {
            target,
            orientation,
            jpeg,
        })
    }

    pub(crate) fn pixels(&self) -> io::Result<RgbaImage> {
        let mut result = image::load_from_memory_with_format(&self.jpeg, ImageFormat::Jpeg)
            .map_err(io::Error::other)?;
        if let Some(orientation) = Orientation::from_exif(self.orientation) {
            result.apply_orientation(orientation);
        }
        Ok(result.into_rgba8())
    }

    pub(crate) fn apply(&self) -> io::Result<PathBuf> {
        self.write(&metadata_write::program()?)
    }

    fn write(&self, program: &Path) -> io::Result<PathBuf> {
        metadata_write::write_embedded_thumbnail(
            program,
            &self.target,
            &self.jpeg,
            self.orientation,
        )?;
        Ok(self.target.path.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, Rgb, RgbImage};

    #[test]
    fn raw_previews_are_saved_with_their_actual_formats_and_bytes() {
        let (Some(program), Some(fixtures)) = (
            std::env::var_os("XYVIEW_TEST_EXIFTOOL"),
            std::env::var_os("XYVIEW_RAW_TEST_DIR"),
        ) else {
            return;
        };
        let program = Path::new(&program);
        let fixtures = PathBuf::from(fixtures);
        let output = tempfile::tempdir().unwrap();
        for (index, name) in [
            "Sony-a7III.ARW",
            "Nikon-Z6.NEF",
            "Canon-EOS-R.CR3",
            "Ricoh-GR-III.DNG",
        ]
        .into_iter()
        .enumerate()
        {
            let source = fixtures.join(name);
            let size = source.metadata().unwrap().len();
            let images = PreviewSet::read(program, &source).unwrap();
            assert!(images.images.len() >= 2, "{name}");
            let preview = &images.images[0];
            assert!(!preview.size.contains(&0), "{name}");
            assert!(preview.pixels().is_ok(), "{name}");
            let chosen = output.path().join(format!("カメラ出力 {index}.jpg"));
            let saved = preview.save(&chosen).unwrap();
            assert_eq!(
                saved.extension().and_then(|extension| extension.to_str()),
                Some(preview.extension)
            );
            assert_eq!(fs::read(&saved).unwrap(), fs::read(&preview.path).unwrap());
            assert_eq!(
                preview.save(&chosen).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(source.metadata().unwrap().len(), size);
            if name == "Nikon-Z6.NEF" {
                assert_eq!(preview.extension, "tiff");
            }
        }
    }

    #[test]
    fn regeneration_uses_the_main_jpeg_keeps_its_axes_and_preserves_the_first_backup() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("向きのある写真 %d.jpg");
        let mut encoder = JpegEncoder::new_with_quality(File::create(&source).unwrap(), 94);
        encoder
            .set_exif_metadata(vec![
                b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0,
                0, 0, 0,
            ])
            .unwrap();
        encoder
            .encode_image(&RgbImage::from_pixel(240, 160, Rgb([25, 64, 195])))
            .unwrap();
        drop(encoder);
        let first = fs::read(&source).unwrap();
        let main = image::open(&source).unwrap().into_rgb8();
        let mut old = Vec::new();
        JpegEncoder::new_with_quality(&mut old, 91)
            .encode_image(&RgbImage::from_pixel(24, 16, Rgb([220, 24, 15])))
            .unwrap();
        let initial = metadata_write::embedded_thumbnail_target(&source).unwrap();
        metadata_write::write_embedded_thumbnail(program, &initial, &old, 6).unwrap();
        let draft = ThumbnailDraft::prepare(&source).unwrap();
        let upright = draft.pixels().unwrap();
        assert!(upright.height() > upright.width());
        assert!(upright.get_pixel(0, 0).0[2] > 180);
        draft.write(program).unwrap();
        let extracted = PreviewSet::read(program, &source).unwrap();
        let regenerated = &extracted.images[0];
        assert_eq!(regenerated.size[0], 160);
        assert!(regenerated.size[1] <= 120);
        assert_eq!(fs::read(&regenerated.path).unwrap(), draft.jpeg);
        let tags = String::from_utf8(
            crate::metadata::run_tool(
                program,
                std::slice::from_ref(&source),
                &["-n", "-Orientation"],
            )
            .unwrap(),
        )
        .unwrap();
        assert!(tags.contains("\"EXIF:IFD0:Orientation\": 6"), "{tags}");
        assert!(tags.contains("\"EXIF:IFD1:Orientation\": 6"), "{tags}");
        assert_eq!(image::open(&source).unwrap().into_rgb8(), main);
        assert_eq!(
            fs::read(source.with_extension("jpg_original")).unwrap(),
            first
        );
        assert!(draft.write(program).is_err());
    }
}
