use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage, metadata::Orientation,
};

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(crate) struct Turn {
    swap: bool,
    flip_x: bool,
    flip_y: bool,
}

impl Turn {
    pub(crate) const CAMERA: Self = Self::new(false, false, false);
    pub(crate) const OPTIONS: [(Self, &'static str); 6] = [
        (Self::CAMERA, "撮影時の向きに補正"),
        (Self::new(true, true, false), "右に90°"),
        (Self::new(true, false, true), "左に90°"),
        (Self::new(false, true, true), "180°回転"),
        (Self::new(false, true, false), "左右反転"),
        (Self::new(false, false, true), "上下反転"),
    ];

    const fn new(swap: bool, flip_x: bool, flip_y: bool) -> Self {
        Self {
            swap,
            flip_x,
            flip_y,
        }
    }

    fn from_orientation(orientation: Orientation) -> Self {
        match orientation {
            Orientation::NoTransforms => Self::CAMERA,
            Orientation::FlipHorizontal => Self::new(false, true, false),
            Orientation::FlipVertical => Self::new(false, false, true),
            Orientation::Rotate180 => Self::new(false, true, true),
            Orientation::Rotate90FlipH => Self::new(true, false, false),
            Orientation::Rotate90 => Self::new(true, true, false),
            Orientation::Rotate270FlipH => Self::new(true, true, true),
            Orientation::Rotate270 => Self::new(true, false, true),
        }
    }

    fn orientation(self) -> Orientation {
        match (self.swap, self.flip_x, self.flip_y) {
            (false, false, false) => Orientation::NoTransforms,
            (false, true, false) => Orientation::FlipHorizontal,
            (false, false, true) => Orientation::FlipVertical,
            (false, true, true) => Orientation::Rotate180,
            (true, false, false) => Orientation::Rotate90FlipH,
            (true, true, false) => Orientation::Rotate90,
            (true, true, true) => Orientation::Rotate270FlipH,
            (true, false, true) => Orientation::Rotate270,
        }
    }

    fn then(self, next: Self) -> Self {
        let [flip_x, flip_y] = next.axes([self.flip_x, self.flip_y]);
        Self::new(
            self.swap ^ next.swap,
            flip_x ^ next.flip_x,
            flip_y ^ next.flip_y,
        )
    }

    fn axes<T>(self, [x, y]: [T; 2]) -> [T; 2] {
        if self.swap { [y, x] } else { [x, y] }
    }

    fn switches(self) -> &'static [&'static str] {
        match self.orientation() {
            Orientation::NoTransforms => &[],
            Orientation::FlipHorizontal => &["-flip", "horizontal"],
            Orientation::FlipVertical => &["-flip", "vertical"],
            Orientation::Rotate180 => &["-rotate", "180"],
            Orientation::Rotate90FlipH => &["-transpose"],
            Orientation::Rotate90 => &["-rotate", "90"],
            Orientation::Rotate270FlipH => &["-transverse"],
            Orientation::Rotate270 => &["-rotate", "270"],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    pub(crate) fn whole([width, height]: [u32; 2]) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    pub(crate) fn align_origin(&mut self, [step_x, step_y]: [u32; 2]) {
        let extra_x = self.x % step_x;
        let extra_y = self.y % step_y;
        self.x -= extra_x;
        self.y -= extra_y;
        self.width += extra_x;
        self.height += extra_y;
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Geometry {
    pub full: [u32; 2],
    pub trimmed: [u32; 2],
    pub block: [u32; 2],
}

impl Geometry {
    pub(crate) fn size(self, trim: bool) -> [u32; 2] {
        if trim { self.trimmed } else { self.full }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    transform: Turn,
    crop: Option<Region>,
    trim: bool,
    pub size: [u32; 2],
}

#[derive(Clone, Copy, Debug)]
struct Header {
    size: [u32; 2],
    block: [u32; 2],
}

pub(crate) struct Source {
    pub path: PathBuf,
    stamp: (u64, SystemTime),
    header: Header,
    orientation: Turn,
    preview: RgbaImage,
}

impl Source {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        if !fs::symlink_metadata(&path)?.is_file() {
            return Err(invalid("JPEGの通常ファイルを選んでください"));
        }
        let mut file = BufReader::new(File::open(&path)?);
        let stamp = file_stamp(file.get_ref())?;
        let header = read_header(&mut file)?;
        file.seek(SeekFrom::End(-2))?;
        let mut end = [0; 2];
        file.read_exact(&mut end)?;
        if end != [0xff, 0xd9] {
            return Err(invalid(
                "JPEGの後に付加データがあるか、画像の末尾が破損しています",
            ));
        }
        file.rewind()?;
        let mut decoder = ImageReader::with_format(file, ImageFormat::Jpeg)
            .into_decoder()
            .map_err(io::Error::other)?;
        let orientation = Turn::from_orientation(decoder.orientation().map_err(io::Error::other)?);
        drop(decoder);
        let preview = crate::photos::Decoder::new()
            .read_when_wanted(&path, 720, false, &|| true)
            .ok_or_else(|| invalid("JPEGのプレビューを読み込めません"))?;
        if file_stamp(&File::open(&path)?)? != stamp {
            return Err(invalid("読み込み中にJPEGが変更されました"));
        }
        Ok(Self {
            path,
            stamp,
            header,
            orientation,
            preview,
        })
    }

    pub(crate) fn preview(&self, turn: Turn) -> RgbaImage {
        let mut image = DynamicImage::ImageRgba8(self.preview.clone());
        image.apply_orientation(turn.orientation());
        image.into_rgba8()
    }

    pub(crate) fn exif_orientation(&self) -> u8 {
        self.orientation.orientation().to_exif()
    }

    pub(crate) fn geometry(&self, turn: Turn) -> Geometry {
        let transform = self.orientation.then(turn);
        let full = transform.axes(self.header.size);
        let block = transform.axes(self.header.block);
        let mut trimmed = full;
        if transform.flip_x {
            trimmed[0] -= full[0] % block[0];
        }
        if transform.flip_y {
            trimmed[1] -= full[1] % block[1];
        }
        Geometry {
            full,
            trimmed,
            block,
        }
    }

    pub(crate) fn plan(&self, turn: Turn, crop: Option<Region>, trim: bool) -> io::Result<Plan> {
        let geometry = self.geometry(turn);
        if geometry.full != geometry.trimmed && !trim {
            return Err(invalid(
                "端に不完全なブロックがあります。端を取り除く設定を選ぶと補正できます。",
            ));
        }
        let mut size = geometry.size(trim);
        if size.contains(&0) {
            return Err(invalid("この向きでは、端を取り除くと画像が残りません"));
        }
        let transform = self.orientation.then(turn);
        if let Some(region) = crop {
            if region.width == 0
                || region.height == 0
                || region.x.saturating_add(region.width) > size[0]
                || region.y.saturating_add(region.height) > size[1]
            {
                return Err(invalid("切り抜き範囲を画像の内側に指定してください"));
            }
            if region.x % geometry.block[0] != 0 || region.y % geometry.block[1] != 0 {
                return Err(invalid(
                    "切り抜き範囲の左上をJPEGのブロック境界にそろえてください",
                ));
            }
            size = [region.width, region.height];
        } else if self.orientation == Turn::CAMERA && turn == Turn::CAMERA {
            return Err(invalid("回転、反転、切り抜きのいずれかを選んでください"));
        }
        Ok(Plan {
            transform,
            crop,
            trim: trim && geometry.full != geometry.trimmed,
            size,
        })
    }

    pub(crate) fn save(&self, plan: Plan, destination: &Path) -> io::Result<PathBuf> {
        let jpegtran = std::env::current_exe()?
            .with_file_name("jpegtran")
            .join("jpegtran.exe");
        let exiftool = crate::metadata_write::program()?;
        self.save_with(&jpegtran, &exiftool, plan, destination)
    }

    fn save_with(
        &self,
        jpegtran: &Path,
        exiftool: &Path,
        plan: Plan,
        destination: &Path,
    ) -> io::Result<PathBuf> {
        if !jpegtran.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "同梱の jpegtran が見つかりません",
            ));
        }
        let destination = std::path::absolute(destination)?;
        if destination.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "保存先に同名のファイルがあります。別の名前を選んでください。",
            ));
        }
        let input = File::open(&self.path)?;
        self.ensure_current(&input)?;
        let folder = destination
            .parent()
            .ok_or_else(|| invalid("保存先フォルダを指定してください"))?;
        let temporary = tempfile::Builder::new()
            .suffix(".jpg")
            .tempfile_in(folder)?;
        run_jpegtran(jpegtran, &input, temporary.as_file(), plan)?;
        self.ensure_current(&input)?;
        let pending = temporary.into_temp_path();
        crate::metadata_write::finish_lossless_jpeg(exiftool, &pending, plan.size)?;
        let mut output = BufReader::new(
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pending)?,
        );
        if read_header(&mut output)?.size != plan.size {
            return Err(invalid("保存結果の寸法が指定した範囲と一致しません"));
        }
        output.get_ref().sync_all()?;
        output.rewind()?;
        let mut decoder = ImageReader::with_format(output, ImageFormat::Jpeg)
            .into_decoder()
            .map_err(io::Error::other)?;
        if decoder.orientation().map_err(io::Error::other)? != Orientation::NoTransforms {
            return Err(invalid("保存結果に補正前のEXIFの向きが残っています"));
        }
        drop(decoder);
        pending
            .persist_noclobber(&destination)
            .map_err(|error| error.error)?;
        Ok(destination)
    }

    fn ensure_current(&self, input: &File) -> io::Result<()> {
        if file_stamp(input)? != self.stamp || file_stamp(&File::open(&self.path)?)? != self.stamp {
            return Err(invalid(
                "画像が変更されました。開き直してから保存してください。",
            ));
        }
        Ok(())
    }
}

pub(crate) fn is_jpeg(path: &Path) -> bool {
    matches!(
        crate::catalog::extension(path).as_str(),
        "jpg" | "jpeg" | "jpe" | "jfif"
    )
}

fn file_stamp(file: &File) -> io::Result<(u64, SystemTime)> {
    let metadata = file.metadata()?;
    Ok((metadata.len(), metadata.modified()?))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_header(file: &mut (impl Read + Seek)) -> io::Result<Header> {
    let mut soi = [0; 2];
    file.read_exact(&mut soi)?;
    if soi != [0xff, 0xd8] {
        return Err(invalid("対応するJPEGファイルを開いてください"));
    }
    let mut header = None;
    loop {
        let mut byte = [0; 1];
        file.read_exact(&mut byte)?;
        if byte[0] != 0xff {
            return Err(invalid("JPEGヘッダーが破損しています"));
        }
        while byte[0] == 0xff {
            file.read_exact(&mut byte)?;
        }
        let marker = byte[0];
        if marker == 0xda {
            return header.ok_or_else(|| invalid("対応する8ビットJPEGの画像情報が見つかりません"));
        }
        if matches!(marker, 0x00 | 0xd0..=0xd9) {
            return Err(invalid("JPEGヘッダーが破損しています"));
        }
        if marker == 0x01 {
            continue;
        }
        let mut length = [0; 2];
        file.read_exact(&mut length)?;
        let length = usize::from(u16::from_be_bytes(length))
            .checked_sub(2)
            .ok_or_else(|| invalid("JPEGヘッダーが破損しています"))?;
        match marker {
            0xc0..=0xc2 => {
                let mut info = vec![0; length];
                file.read_exact(&mut info)?;
                header = Some(frame_header(&info)?);
            }
            0xe2 if length >= 4 => {
                let mut signature = [0; 4];
                file.read_exact(&mut signature)?;
                if signature == *b"MPF\0" {
                    return Err(invalid(
                        "複数画像を含むJPEGはロスレス編集に対応していません",
                    ));
                }
                file.seek(SeekFrom::Current((length - 4) as i64))?;
            }
            _ => {
                file.seek(SeekFrom::Current(length as i64))?;
            }
        }
    }
}

fn frame_header(info: &[u8]) -> io::Result<Header> {
    let &[8, h1, h2, w1, w2, components, ref channels @ ..] = info else {
        return Err(invalid("対応する8ビットJPEGの画像情報が見つかりません"));
    };
    let size = [
        u32::from(u16::from_be_bytes([w1, w2])),
        u32::from(u16::from_be_bytes([h1, h2])),
    ];
    if !matches!(components, 1 | 3 | 4)
        || channels.len() != usize::from(components) * 3
        || size.contains(&0)
    {
        return Err(invalid("JPEGの画像情報が破損しています"));
    }
    let mut block = [8, 8];
    for channel in channels.chunks_exact(3) {
        let factors = [channel[1] >> 4, channel[1] & 15];
        if factors.iter().any(|step| !(1..=4).contains(step)) {
            return Err(invalid("JPEGのブロック寸法に対応していません"));
        }
        if components != 1 {
            block[0] = block[0].max(u32::from(factors[0]) * 8);
            block[1] = block[1].max(u32::from(factors[1]) * 8);
        }
    }
    Ok(Header { size, block })
}

fn run_jpegtran(program: &Path, input: &File, output: &File, plan: Plan) -> io::Result<()> {
    let mut log = tempfile::tempfile()?;
    let mut command = Command::new(program);
    command.args([
        "-strict",
        "-copy",
        "all",
        if plan.trim { "-trim" } else { "-perfect" },
    ]);
    command.args(plan.transform.switches());
    if let Some(region) = plan.crop {
        command.arg("-crop").arg(format!(
            "{}x{}+{}+{}",
            region.width, region.height, region.x, region.y
        ));
    }
    let mut child = command
        .stdin(Stdio::from(input.try_clone()?))
        .stdout(Stdio::from(output.try_clone()?))
        .stderr(Stdio::from(log.try_clone()?))
        .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            log.rewind()?;
            let mut message = String::new();
            log.take(4096).read_to_string(&mut message)?;
            return Err(io::Error::other(format!(
                "JPEGのロスレス編集に失敗しました ({status})\n{}",
                message.trim()
            )));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "JPEGのロスレス編集が時間内に完了しませんでした",
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, ImageEncoder, Luma, codecs::jpeg::JpegEncoder};

    fn sample(path: &Path, size: [u32; 2], orientation: u8) {
        let pixels = GrayImage::from_fn(size[0], size[1], |x, y| {
            Luma([((x / 8 * 17 + y / 8 * 31) % 224 + 16) as u8])
        });
        let mut encoder = JpegEncoder::new_with_quality(File::create(path).unwrap(), 91);
        encoder
            .set_exif_metadata(vec![
                b'I',
                b'I',
                42,
                0,
                8,
                0,
                0,
                0,
                1,
                0,
                0x12,
                0x01,
                3,
                0,
                1,
                0,
                0,
                0,
                orientation,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
            ])
            .unwrap();
        encoder.encode_image(&pixels).unwrap();
    }

    fn test_programs() -> Option<(PathBuf, PathBuf)> {
        Some((
            std::env::var_os("XYVIEW_TEST_JPEGTRAN")?.into(),
            std::env::var_os("XYVIEW_TEST_EXIFTOOL")?.into(),
        ))
    }

    fn assert_image(actual: DynamicImage, expected: DynamicImage) {
        let actual = actual.into_luma8();
        let expected = expected.into_luma8();
        assert_eq!(actual.dimensions(), expected.dimensions());
        assert!(
            actual
                .as_raw()
                .iter()
                .zip(expected.as_raw())
                .all(|(actual, expected)| actual.abs_diff(*expected) <= 1)
        );
    }

    #[test]
    fn lossless_copies_apply_all_exif_orientations_and_an_exact_block_aligned_crop() {
        let Some((jpegtran, exiftool)) = test_programs() else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        for exif in 1..=8 {
            let path = temp.path().join(format!("撮影 %d-{exif}.jpg"));
            sample(&path, [80, 64], exif);
            let output = temp.path().join(format!("出力 {exif}.jpg"));
            let bytes = fs::read(&path).unwrap();
            let source = Source::open(&path).unwrap();
            assert_eq!(source.exif_orientation(), exif);
            let mut expected = image::open(&path).unwrap();
            expected.apply_orientation(Orientation::from_exif(exif).unwrap());
            let turn = if exif == 1 {
                Turn::OPTIONS[1].0
            } else {
                Turn::CAMERA
            };
            expected.apply_orientation(turn.orientation());
            let (turn, crop) = if exif == 6 {
                let crop = Region {
                    x: 16,
                    y: 8,
                    width: 27,
                    height: 30,
                };
                let shifted = Region { x: 17, ..crop };
                assert!(source.plan(turn, Some(shifted), false).is_err());
                let mut aligned = shifted;
                aligned.align_origin(source.geometry(turn).block);
                assert_eq!(aligned.x, crop.x);
                assert_eq!(aligned.width, crop.width + 1);
                expected = expected.crop_imm(crop.x, crop.y, crop.width, crop.height);
                (turn, Some(crop))
            } else {
                (turn, None)
            };
            let plan = source.plan(turn, crop, false).unwrap();
            source
                .save_with(&jpegtran, &exiftool, plan, &output)
                .unwrap();
            assert_image(image::open(&output).unwrap(), expected);
            assert_eq!(Source::open(&output).unwrap().exif_orientation(), 1);
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(
                source
                    .save_with(&jpegtran, &exiftool, plan, &path)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AlreadyExists
            );
        }
    }

    #[test]
    fn lossless_edit_requires_explicit_trimming_and_refuses_a_changed_source() {
        let Some((jpegtran, exiftool)) = test_programs() else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("端のある写真.jpg");
        let output = temp.path().join("端を取り除いた写真.jpg");
        sample(&path, [65, 49], 6);
        let source = Source::open(&path).unwrap();
        let geometry = source.geometry(Turn::CAMERA);
        assert_eq!(geometry.full, [49, 65]);
        assert_eq!(geometry.trimmed, [48, 65]);
        assert!(source.plan(Turn::CAMERA, None, false).is_err());
        let crop = Region {
            x: 16,
            y: 8,
            width: 32,
            height: 57,
        };
        let plan = source.plan(Turn::CAMERA, Some(crop), true).unwrap();
        source
            .save_with(&jpegtran, &exiftool, plan, &output)
            .unwrap();
        assert_eq!(image::image_dimensions(&output).unwrap(), (32, 57));
        let cancelled_turn = Source::open(&path)
            .unwrap()
            .plan(Turn::OPTIONS[2].0, None, false)
            .unwrap();
        assert_eq!(cancelled_turn.transform, Turn::CAMERA);
        let replacement = temp.path().join("変更後.jpg");
        sample(&path, [81, 65], 1);
        assert!(
            source
                .save_with(&jpegtran, &exiftool, plan, &replacement)
                .is_err()
        );
        assert!(!replacement.exists());
    }
}
