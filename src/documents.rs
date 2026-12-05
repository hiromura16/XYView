use crate::photos::{Decoder, TiffFrames};
use image::{
    ImageEncoder, RgbImage, Rgba, RgbaImage, codecs::jpeg::JpegEncoder, codecs::png::PngEncoder,
};
use std::fs::File;
use std::io::{self, BufWriter, Seek, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Graphics::Imaging::BitmapEncoder;
use windows::Storage::Streams::{DataReader, IRandomAccessStream, InMemoryRandomAccessStream};
use windows::Win32::System::Com::STGM_READ;
use windows::Win32::System::WinRT::{
    CreateRandomAccessStreamOnFile, RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
};
use windows::core::PCWSTR;

pub const MAX_PAGES: usize = 1000;
pub const MAX_EDGE: u32 = 6000;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Pdf,
    Tiff,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Tiff => "TIFF",
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Tiff => "tiff",
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "pdf" => Some(Self::Pdf),
            "tiff" | "tif" => Some(Self::Tiff),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Recipe {
    pub format: Format,
    pub edge: u32,
    pub jpeg_quality: u8,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            format: Format::Pdf,
            edge: 2400,
            jpeg_quality: 90,
        }
    }
}

pub fn create(
    recipe: Recipe,
    photos: &[PathBuf],
    target: &Path,
    mut proceed: impl FnMut(usize) -> bool,
) -> io::Result<()> {
    if !(1..=MAX_PAGES).contains(&photos.len()) {
        return Err(io::Error::other(
            "作成するページ数は1〜1,000の範囲にしてください",
        ));
    }
    let mut pending = tempfile::NamedTempFile::new_in(
        target
            .parent()
            .ok_or_else(|| io::Error::other("保存先を確認してください"))?,
    )?;
    let mut writer = Writer::new(recipe.format, photos.len(), pending.as_file_mut())?;
    let decoder = Decoder::new();
    let edge = recipe.edge.clamp(1, MAX_EDGE);
    for (index, path) in photos.iter().enumerate() {
        if !proceed(index) {
            return Err(cancelled());
        }
        let image = if crate::catalog::is_raw(path) {
            decoder.raw(path, edge, false)
        } else {
            decoder.read(path, edge)
        }
        .ok_or_else(|| io::Error::other(format!("画像を読み込めません ({})", path.display())))?;
        writer.page(index, &image, recipe.jpeg_quality)?;
    }
    writer.finish()?;
    if !proceed(photos.len()) {
        return Err(cancelled());
    }
    pending
        .persist_noclobber(target)
        .map_err(|failure| failure.error)?;
    Ok(())
}

enum Writer<'a> {
    Pdf(PdfWriter<'a>),
    Tiff(tiff::encoder::TiffEncoder<&'a mut File>),
}

impl<'a> Writer<'a> {
    fn new(format: Format, pages: usize, file: &'a mut File) -> io::Result<Self> {
        match format {
            Format::Pdf => Ok(Self::Pdf(PdfWriter::new(BufWriter::new(file), pages)?)),
            Format::Tiff => Ok(Self::Tiff(
                tiff::encoder::TiffEncoder::new(file)
                    .map_err(io::Error::other)?
                    .with_compression(tiff::encoder::Compression::Deflate(
                        tiff::encoder::DeflateLevel::Fast,
                    )),
            )),
        }
    }

    fn page(&mut self, index: usize, image: &RgbaImage, quality: u8) -> io::Result<()> {
        match self {
            Self::Pdf(pdf) => pdf.page(index, image, quality),
            Self::Tiff(tiff) => tiff
                .write_image::<tiff::encoder::colortype::RGBA8>(
                    image.width(),
                    image.height(),
                    image.as_raw(),
                )
                .map_err(io::Error::other),
        }
    }

    fn finish(self) -> io::Result<()> {
        match self {
            Self::Pdf(pdf) => pdf.finish(),
            Self::Tiff(_) => Ok(()),
        }
    }
}

struct PdfWriter<'a> {
    file: BufWriter<&'a mut File>,
    offsets: Vec<u64>,
}

impl<'a> PdfWriter<'a> {
    fn new(mut file: BufWriter<&'a mut File>, pages: usize) -> io::Result<Self> {
        file.write_all(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")?;
        let mut pdf = Self {
            file,
            offsets: vec![0; 3 + pages * 3],
        };
        pdf.object(1)?;
        pdf.file
            .write_all(b"<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")?;
        pdf.object(2)?;
        write!(pdf.file, "<< /Type /Pages /Count {pages} /Kids [")?;
        for index in 0..pages {
            write!(pdf.file, " {} 0 R", 3 + index * 3)?;
        }
        pdf.file.write_all(b" ] >>\nendobj\n")?;
        Ok(pdf)
    }

    fn object(&mut self, id: usize) -> io::Result<()> {
        self.offsets[id] = self.file.stream_position()?;
        writeln!(self.file, "{id} 0 obj")
    }

    fn page(&mut self, index: usize, image: &RgbaImage, quality: u8) -> io::Result<()> {
        let page = 3 + index * 3;
        let contents = page + 1;
        let bitmap = page + 2;
        let (width, height) = image.dimensions();
        let (paper_w, paper_h) = if width > height {
            (841.89, 595.28)
        } else {
            (595.28, 841.89)
        };
        let zoom = f64::min(
            (paper_w - 36.0) / f64::from(width),
            (paper_h - 36.0) / f64::from(height),
        );
        let (w, h) = (zoom * f64::from(width), zoom * f64::from(height));
        let (x, y) = ((paper_w - w) / 2.0, (paper_h - h) / 2.0);
        self.object(page)?;
        writeln!(
            self.file,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {paper_w:.2} {paper_h:.2}] /Resources << /XObject << /Photo {bitmap} 0 R >> >> /Contents {contents} 0 R >>\nendobj"
        )?;
        let commands = format!("q\n{w:.4} 0 0 {h:.4} {x:.4} {y:.4} cm\n/Photo Do\nQ\n");
        self.object(contents)?;
        self.stream("", commands.as_bytes())?;
        let rgb = RgbImage::from_fn(width, height, |x, y| {
            let Rgba([red, green, blue, alpha]) = *image.get_pixel(x, y);
            let alpha = u16::from(alpha);
            image::Rgb(
                [red, green, blue]
                    .map(|color| ((u16::from(color) * alpha + 255 * (255 - alpha)) / 255) as u8),
            )
        });
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, quality.clamp(1, 100))
            .encode(rgb.as_raw(), width, height, image::ExtendedColorType::Rgb8)
            .map_err(io::Error::other)?;
        self.object(bitmap)?;
        self.stream(&format!(" /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode"), &jpeg)
    }

    fn stream(&mut self, dictionary: &str, bytes: &[u8]) -> io::Result<()> {
        writeln!(
            self.file,
            "<< /Length {}{dictionary} >>\nstream",
            bytes.len()
        )?;
        self.file.write_all(bytes)?;
        self.file.write_all(b"\nendstream\nendobj\n")
    }

    fn finish(mut self) -> io::Result<()> {
        let xref = self.file.stream_position()?;
        if xref >= 10_000_000_000 {
            return Err(io::Error::other("PDFが最大サイズを超えました"));
        }
        let entries = self.offsets.len();
        writeln!(self.file, "xref\n0 {entries}\n0000000000 65535 f ")?;
        for &offset in &self.offsets[1..] {
            writeln!(self.file, "{offset:010} 00000 n ")?;
        }
        writeln!(
            self.file,
            "trailer\n<< /Size {entries} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
        )?;
        self.file.flush()
    }
}

pub(crate) struct Pages {
    source: PageSource,
}

enum PageSource {
    Pdf(PdfDocument, Apartment),
    Tiff(TiffFrames),
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

impl Pages {
    pub(crate) fn open(source: &Path) -> io::Result<Self> {
        let source = match Format::from_path(source) {
            Some(Format::Tiff) => TiffFrames::open(source)
                .map(PageSource::Tiff)
                .ok_or_else(|| io::Error::other("TIFFを開けません"))?,
            Some(Format::Pdf) => {
                unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(io::Error::other)?;
                let apartment = Apartment;
                let wide: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
                let stream: IRandomAccessStream =
                    unsafe { CreateRandomAccessStreamOnFile(PCWSTR(wide.as_ptr()), STGM_READ.0) }
                        .map_err(io::Error::other)?;
                let doc = PdfDocument::LoadFromStreamAsync(&stream)
                    .and_then(|action| action.join())
                    .map_err(io::Error::other)?;
                PageSource::Pdf(doc, apartment)
            }
            None => return Err(io::Error::other("PDFまたはTIFFを選んでください")),
        };
        Ok(Self { source })
    }

    pub(crate) fn count(&self) -> io::Result<u32> {
        match &self.source {
            PageSource::Pdf(doc, _) => doc.PageCount().map_err(io::Error::other),
            PageSource::Tiff(tiff) => tiff
                .count()
                .ok_or_else(|| io::Error::other("TIFFのページ数を確認できません")),
        }
    }

    pub(crate) fn read(&self, index: u32, edge: u32) -> Option<RgbaImage> {
        match &self.source {
            PageSource::Pdf(doc, _) => {
                let mut bitmap = Vec::new();
                pdf_page(
                    doc,
                    index,
                    edge,
                    BitmapEncoder::BmpEncoderId().ok()?,
                    &mut bitmap,
                )
                .ok()?;
                Some(
                    image::load_from_memory_with_format(&bitmap, image::ImageFormat::Bmp)
                        .ok()?
                        .into_rgba8(),
                )
            }
            PageSource::Tiff(tiff) => tiff.read(index, edge),
        }
    }

    pub(crate) fn original(&self, index: u32, limit: u32) -> Option<RgbaImage> {
        match &self.source {
            PageSource::Tiff(tiff) => tiff.original(index, limit),
            PageSource::Pdf(..) => None,
        }
    }

    fn write_png(&self, index: u32, edge: u32, file: &mut File) -> io::Result<()> {
        match &self.source {
            PageSource::Pdf(doc, _) => pdf_page(
                doc,
                index,
                edge,
                BitmapEncoder::PngEncoderId().map_err(io::Error::other)?,
                file,
            )
            .map_err(io::Error::other),
            PageSource::Tiff(tiff) => {
                let image = tiff
                    .read(index, edge)
                    .ok_or_else(|| io::Error::other("TIFFのページを読み込めません"))?;
                PngEncoder::new(file)
                    .write_image(
                        image.as_raw(),
                        image.width(),
                        image.height(),
                        image::ExtendedColorType::Rgba8,
                    )
                    .map_err(io::Error::other)
            }
        }
    }
}

fn pdf_page(
    doc: &PdfDocument,
    index: u32,
    edge: u32,
    encoder: windows::core::GUID,
    output: &mut impl Write,
) -> windows::core::Result<()> {
    let page = doc.GetPage(index)?;
    let size = page.Size()?;
    let stream = InMemoryRandomAccessStream::new()?;
    let options = PdfPageRenderOptions::new()?;
    let scale = edge as f32 / size.Width.max(size.Height).max(1.0);
    options.SetDestinationWidth((size.Width * scale).round().clamp(1.0, edge as f32) as u32)?;
    options.SetDestinationHeight((size.Height * scale).round().clamp(1.0, edge as f32) as u32)?;
    options.SetBitmapEncoderId(encoder)?;
    page.RenderWithOptionsToStreamAsync(&stream, &options)?
        .join()?;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    let mut remaining = stream.Size()?;
    let mut bytes = vec![0; 64 * 1024];
    while remaining > 0 {
        let read = reader
            .LoadAsync(remaining.min(bytes.len() as u64) as u32)?
            .join()? as usize;
        if read == 0 {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_FAIL,
                "PDFページの読み込みが途中で終了しました",
            ));
        }
        reader.ReadBytes(&mut bytes[..read])?;
        output
            .write_all(&bytes[..read])
            .map_err(windows::core::Error::from)?;
        remaining -= read as u64;
    }
    Ok(())
}

pub fn extract(
    source: &Path,
    folder: &Path,
    first: u32,
    last: Option<u32>,
    edge: u32,
    mut proceed: impl FnMut(usize) -> bool,
) -> io::Result<usize> {
    let doc = Pages::open(source)?;
    let count = doc.count()?;
    let last = last.unwrap_or(count);
    if first == 0 || last > count || first > last || (last - first) as usize >= MAX_PAGES {
        return Err(io::Error::other(format!(
            "全{count}ページです。1〜1,000ページ分の有効な範囲を指定してください"
        )));
    }
    let name = source
        .file_stem()
        .ok_or_else(|| io::Error::other("ファイル名を読み込めません"))?;
    let width = count.to_string().len().max(3);
    let targets = (first..=last)
        .map(|page| {
            let mut filename = name.to_owned();
            filename.push(format!("-page-{page:0width$}.png"));
            folder.join(filename)
        })
        .collect::<Vec<_>>();
    if let Some(path) = targets.iter().find(|path| path.exists()) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("同名ファイルがあります ({})", path.display()),
        ));
    }
    let mut pending = Vec::with_capacity(targets.len());
    for index in 0..targets.len() {
        if !proceed(index) {
            return Err(cancelled());
        }
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        doc.write_png(
            first + index as u32 - 1,
            edge.clamp(1, MAX_EDGE),
            file.as_file_mut(),
        )?;
        pending.push(file.into_temp_path());
    }
    if !proceed(targets.len()) {
        return Err(cancelled());
    }
    for (index, (file, target)) in pending.into_iter().zip(&targets).enumerate() {
        file.persist_noclobber(target).map_err(|failure| {
            io::Error::other(format!(
                "{index}枚まで保存しました。{} ({})",
                target.display(),
                failure.error
            ))
        })?;
    }
    Ok(targets.len())
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "処理を中止しました")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_and_extracts_ordered_pdf_and_tiff_pages() {
        let folder = tempfile::tempdir().unwrap();
        let first = folder.path().join("横長.png");
        let second = folder.path().join("縦長.png");
        RgbaImage::from_pixel(120, 60, Rgba([220, 40, 30, 255]))
            .save(&first)
            .unwrap();
        RgbaImage::from_pixel(60, 120, Rgba([40, 90, 210, 255]))
            .save(&second)
            .unwrap();
        for format in [Format::Pdf, Format::Tiff] {
            let filename = format!("写真一覧-{}", format.label());
            let target = folder
                .path()
                .join(format!("{filename}.{}", format.suffix()));
            let photos = [first.clone(), second.clone()];
            create(
                Recipe {
                    format,
                    ..Recipe::default()
                },
                &photos,
                &target,
                |_| true,
            )
            .unwrap();
            assert_eq!(Pages::open(&target).unwrap().count().unwrap(), 2);
            let gallery = Decoder::new().read(&target, 192).unwrap();
            assert!(gallery.width() > gallery.height());
            assert!(gallery.get_pixel(gallery.width() / 2, gallery.height() / 2)[0] > 190);
            let second_page = Pages::open(&target).unwrap().read(1, 320).unwrap();
            assert!(second_page.width() < second_page.height());
            assert!(
                second_page.get_pixel(second_page.width() / 2, second_page.height() / 2)[2] > 190
            );
            if let Some(directory) = std::env::var_os("XYVIEW_TEST_DOCUMENT_FIXTURES") {
                let directory = PathBuf::from(directory);
                std::fs::create_dir_all(&directory).unwrap();
                std::fs::copy(&target, directory.join(target.file_name().unwrap())).unwrap();
            }
            assert_eq!(
                extract(&target, folder.path(), 2, Some(2), 300, |_| true).unwrap(),
                1
            );
            let output = folder.path().join(format!("{filename}-page-002.png"));
            let bitmap = image::open(&output).unwrap().into_rgba8();
            assert!(bitmap.width() < bitmap.height());
            assert!(bitmap.get_pixel(bitmap.width() / 2, bitmap.height() / 2)[2] > 190);
            assert!(extract(&target, folder.path(), 1, None, 300, |_| true).is_err());
            assert!(
                !folder
                    .path()
                    .join(format!("{filename}-page-001.png"))
                    .exists()
            );
        }
    }
}
