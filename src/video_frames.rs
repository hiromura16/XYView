use crate::{sheet, video};
use image::{ImageEncoder, codecs::png::PngEncoder};
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_FRAMES: usize = 240;

#[derive(Clone, Copy)]
pub struct Range {
    pub start: f64,
    pub end: f64,
    pub interval: f64,
    pub batch: bool,
}

impl Default for Range {
    fn default() -> Self {
        Self {
            start: 0.0,
            end: 10.0,
            interval: 2.0,
            batch: false,
        }
    }
}

impl Range {
    pub fn times(self) -> Result<Vec<u64>, &'static str> {
        fn millis(value: f64) -> u64 {
            (value * 1000.0).round() as u64
        }
        if !self.start.is_finite() || self.start < 0.0 || self.start > 86_400.0 {
            return Err("時刻が範囲外です");
        }
        let start = millis(self.start);
        if !self.batch {
            return Ok(vec![start]);
        }
        if !self.end.is_finite()
            || self.end < self.start
            || self.end > 86_400.0
            || !self.interval.is_finite()
            || self.interval < 0.05
            || self.interval > 86_400.0
        {
            return Err("終了時刻と間隔を確認してください。間隔は0.05秒以上です");
        }
        let interval = millis(self.interval);
        let count = (millis(self.end) - start) / interval + 1;
        if count > MAX_FRAMES as u64 {
            return Err("一度に取り出すフレームは240枚までです");
        }
        Ok((0..count).map(|n| start + n * interval).collect())
    }
}

pub fn save(
    source: &Path,
    times: &[u64],
    edge: u32,
    target: &Path,
    contact: bool,
    columns: u32,
    mut proceed: impl FnMut(usize) -> bool,
) -> Result<usize, String> {
    let recipe = sheet::Recipe {
        columns,
        width: edge,
        height: edge * 3 / 4,
        ..Default::default()
    };
    let parent = if contact {
        recipe.geometry(times.len())?;
        target.parent().ok_or("保存先フォルダを確認してください")?
    } else {
        target
    };
    let names = names(source, times, contact);
    let targets: Vec<_> = names.iter().map(|name| parent.join(name)).collect();
    if let Some(path) = targets.iter().find(|path| !contact && path.exists()) {
        return Err(format!("同名ファイルがあります ({})", path.display()));
    }
    if contact && target.exists() {
        return Err(format!("同名ファイルがあります ({})", target.display()));
    }
    let temp = tempfile::tempdir_in(parent).map_err(|error| error.to_string())?;
    let frames: Vec<_> = names.iter().map(|name| temp.path().join(name)).collect();
    let mut pending = Vec::with_capacity(times.len());
    let seconds: Vec<_> = times.iter().map(|&time| time as f64 / 1000.0).collect();
    video::extract_frames(source, &seconds, edge, |index, frame| {
        if !proceed(index) {
            return Err("取り出しを中止しました".into());
        }
        if contact {
            let file = std::fs::File::create(&frames[index]).map_err(|error| error.to_string())?;
            encode(&frame, file)?;
        } else {
            let mut file =
                tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
            encode(&frame, file.as_file_mut())?;
            pending.push(file.into_temp_path());
        }
        Ok(())
    })?;
    if contact {
        sheet::save(recipe, &frames, target, |_| proceed(times.len()))?;
    } else {
        if !proceed(times.len()) {
            return Err("取り出しを中止しました".into());
        }
        for (index, (from, to)) in pending.into_iter().zip(targets).enumerate() {
            from.persist_noclobber(&to).map_err(|failure| {
                format!(
                    "{index}枚まで保存しました。{} ({})",
                    to.display(),
                    failure.error
                )
            })?;
        }
    }
    Ok(times.len())
}

fn encode(frame: &image::RgbaImage, target: impl Write) -> Result<(), String> {
    let mut file = std::io::BufWriter::new(target);
    PngEncoder::new(&mut file)
        .write_image(
            frame.as_raw(),
            frame.width(),
            frame.height(),
            image::ExtendedColorType::Rgba8,
        )
        .and_then(|()| file.flush().map_err(image::ImageError::IoError))
        .map_err(|error| error.to_string())
}

fn names(source: &Path, times: &[u64], contact: bool) -> Vec<PathBuf> {
    times
        .iter()
        .map(|&time| {
            let mut name = if contact {
                std::ffi::OsString::new()
            } else {
                source.file_stem().unwrap_or_default().to_owned()
            };
            if !contact {
                name.push("-");
            }
            let second = time / 1000;
            name.push(format!(
                "{:02}-{:02}-{:02}.{:03}.png",
                second / 3600,
                second / 60 % 60,
                second % 60,
                time % 1000
            ));
            PathBuf::from(name)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_range_uses_fixed_millisecond_intervals() {
        let range = Range {
            start: 0.1,
            end: 0.4,
            interval: 0.1,
            batch: true,
        };
        assert_eq!(range.times().unwrap(), [100, 200, 300, 400]);
        assert!(
            Range {
                interval: 0.0,
                ..range
            }
            .times()
            .is_err()
        );
    }

    #[test]
    fn captures_different_frames_at_two_video_positions() {
        let Ok(source) = std::env::var("XYVIEW_TEST_VIDEO_CAPTURE") else {
            return;
        };
        let source = Path::new(&source);
        let temp = tempfile::tempdir().unwrap();
        let times = [50, 2650];
        assert_eq!(
            save(source, &times, 240, temp.path(), false, 4, |_| true).unwrap(),
            2
        );
        let names = names(source, &times, false);
        let read = |index: usize| {
            image::open(temp.path().join(&names[index]))
                .unwrap()
                .into_rgba8()
        };
        let first = read(0);
        let second = read(1);
        assert_eq!(first.dimensions(), second.dimensions());
        let sample =
            |frame: &image::RgbaImage| frame.get_pixel(frame.width() / 2, frame.height() / 2).0;
        let before = sample(&first);
        let after = sample(&second);
        assert!(
            before[0] > 180 && before[2] < 70,
            "early frame should be red: {before:?}"
        );
        assert!(
            after[2] > 180 && after[0] < 70,
            "late frame should be blue: {after:?}"
        );
        let sheet = temp.path().join("映像一覧.png");
        save(source, &times, 240, &sheet, true, 4, |_| true).unwrap();
        assert!(image::open(sheet).is_ok());
    }
}
