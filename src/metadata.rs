use serde_json::{Map, Value};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const OUTPUT_LIMIT: u64 = 2 * 1024 * 1024;

pub struct Tag {
    pub key: String,
    pub name: String,
    pub family: String,
    pub value: String,
    pub source: Option<String>,
}

impl Tag {
    pub fn label(&self) -> &str {
        match self.name.as_str() {
            "Make" => "メーカー",
            "Model" => "機種",
            "LensModel" | "LensID" => "レンズ",
            "DateTimeOriginal" => "撮影日時",
            "ExposureTime" => "露出時間",
            "FNumber" | "Aperture" => "絞り",
            "ISO" => "ISO感度",
            "FocalLength" => "焦点距離",
            "Orientation" => "画像の向き",
            "ImageWidth" => "画像の幅",
            "ImageHeight" => "画像の高さ",
            "BitsPerSample" | "BitDepth" => "ビット深度",
            "Duration" => "再生時間",
            "VideoCodec" | "CompressorID" => "映像コーデック",
            "AudioFormat" | "AudioEncoding" | "AudioCodec" | "Encoding" => "音声コーデック",
            "AudioSampleRate" | "SampleRate" => "音声サンプリング周波数",
            "AudioChannels" | "NumChannels" | "Channels" => "音声チャンネル数",
            "AudioBitrate" => "音声ビットレート",
            "Title" | "Headline" => "タイトル",
            "Keywords" | "Subject" => "キーワード",
            "Copyright" | "CopyrightNotice" | "Rights" => "著作権",
            _ => self.name.as_str(),
        }
    }

    fn order(&self) -> usize {
        const COMMON: &[&str] = &[
            "DateTimeOriginal",
            "Model",
            "Make",
            "LensModel",
            "ISO",
            "ExposureTime",
            "FNumber",
            "FocalLength",
            "Orientation",
            "ImageWidth",
            "ImageHeight",
            "Duration",
            "VideoCodec",
            "CompressorID",
            "AudioEncoding",
            "AudioCodec",
            "AudioFormat",
            "Encoding",
            "AudioChannels",
            "NumChannels",
            "SampleRate",
            "AudioSampleRate",
            "Title",
            "Keywords",
            "Subject",
        ];
        COMMON
            .iter()
            .position(|name| *name == self.name)
            .unwrap_or(COMMON.len())
    }
}

pub struct Metadata {
    pub tags: Vec<Tag>,
    pub messages: Vec<String>,
}

impl Metadata {
    pub fn location(&self) -> Option<(f64, f64)> {
        self.tags
            .iter()
            .filter(|tag| tag.name == "GPSLatitude")
            .find_map(|latitude| {
                let related = |name| {
                    self.tags.iter().find(|tag| {
                        tag.name == name
                            && tag.source == latitude.source
                            && tag.family == latitude.family
                    })
                };
                let longitude = related("GPSLongitude")?;
                let lat = coordinate(
                    &latitude.value,
                    related("GPSLatitudeRef").map(|tag| tag.value.as_str()),
                    90.0,
                )?;
                let lon = coordinate(
                    &longitude.value,
                    related("GPSLongitudeRef").map(|tag| tag.value.as_str()),
                    180.0,
                )?;
                Some((lat, lon))
            })
    }
}

fn coordinate(value: &str, reference: Option<&str>, limit: f64) -> Option<f64> {
    let value = value.trim();
    let mut components = value
        .split(|character: char| {
            !character.is_ascii_digit() && !matches!(character, '.' | '-' | '+')
        })
        .filter(|piece| !piece.is_empty());
    let degrees = components.next()?.parse::<f64>().ok()?;
    let minutes = components
        .next()
        .map(str::parse::<f64>)
        .transpose()
        .ok()?
        .unwrap_or(0.0);
    let seconds = components
        .next()
        .map(str::parse::<f64>)
        .transpose()
        .ok()?
        .unwrap_or(0.0);
    if components.next().is_some()
        || !(0.0..60.0).contains(&minutes)
        || !(0.0..60.0).contains(&seconds)
    {
        return None;
    }
    let absolute = degrees.abs() + minutes / 60.0 + seconds / 3600.0;
    let negative = degrees.is_sign_negative()
        || value.ends_with(['S', 'W', 's', 'w'])
        || reference.is_some_and(|reference| reference.trim().starts_with(['S', 'W', 's', 'w']));
    (absolute <= limit).then_some(if negative { -absolute } else { absolute })
}

pub fn read(path: &Path, sidecars: bool) -> io::Result<Metadata> {
    read_with(&runtime()?, path, sidecars)
}

pub(crate) fn runtime() -> io::Result<PathBuf> {
    let dir = std::env::current_exe()?;
    let program = dir.with_file_name("exiftool").join(if cfg!(windows) {
        "exiftool.exe"
    } else {
        "exiftool"
    });
    if !program.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "メタデータ読み込み用のExifToolが見つかりません",
        ));
    }
    Ok(program)
}

pub(crate) fn read_with(program: &Path, path: &Path, sidecars: bool) -> io::Result<Metadata> {
    let path = std::path::absolute(path)?;
    let mut files = vec![path.clone()];
    if sidecars {
        let mut suffixed = path.as_os_str().to_owned();
        suffixed.push(".xmp");
        for sidecar in [path.with_extension("xmp"), PathBuf::from(suffixed)] {
            if !files.contains(&sidecar) && sidecar.is_file() {
                files.push(sidecar);
            }
        }
    }
    let bytes = run_tool(program, &files, &[])?;
    parse(&bytes, &files)
}

pub(crate) fn read_selected_tags(
    path: &Path,
    tags: &[&str],
    wanted: &dyn Fn() -> bool,
) -> io::Result<Metadata> {
    let paths = [std::path::absolute(path)?];
    parse(
        &run_tool_inner(&runtime()?, &paths, tags, Some(wanted))?,
        &paths,
    )
}

pub(crate) fn run_tool(program: &Path, files: &[PathBuf], tags: &[&str]) -> io::Result<Vec<u8>> {
    run_tool_inner(program, files, tags, None)
}

pub(crate) fn run_tool_inner(
    program: &Path,
    files: &[PathBuf],
    tags: &[&str],
    wanted: Option<&dyn Fn() -> bool>,
) -> io::Result<Vec<u8>> {
    let mut arguments = String::from("--\n");
    for file in files {
        let name = file
            .to_str()
            .ok_or_else(|| io::Error::other("パスをExifToolへ渡せません"))?;
        if name.contains(['\r', '\n']) {
            return Err(io::Error::other("パスに改行が含まれています"));
        }
        arguments.push_str(name);
        arguments.push('\n');
    }

    let mut command = Command::new(program);
    command
        .args([
            "-config",
            "",
            "-charset",
            "filename=UTF8",
            "-j",
            "-G0:1",
            "-a",
            "-s",
        ])
        .args(tags)
        .args(["-@", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW.0);
    }
    if wanted.is_some_and(|wanted| !wanted()) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().expect("piped stdout");
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take(OUTPUT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = send.send(result);
    });
    let mut stdin = child.stdin.take().expect("piped stdin");
    if let Err(error) = stdin.write_all(arguments.as_bytes()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(12);
    let timeout = || {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "メタデータの読み込みが時間内に完了しませんでした",
        )
    };
    let check = || {
        if wanted.is_some_and(|wanted| !wanted()) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(timeout)
    };
    let result = (|| {
        let bytes = loop {
            let remaining = check()?;
            let wait = if wanted.is_some() {
                remaining.min(Duration::from_millis(30))
            } else {
                remaining
            };
            match receive.recv_timeout(wait) {
                Ok(Ok(bytes)) if bytes.len() as u64 <= OUTPUT_LIMIT => break bytes,
                Ok(Ok(_)) => return Err(io::Error::other("メタデータの出力が大きすぎます")),
                Ok(Err(error)) => return Err(error),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(timeout()),
            }
        };
        while child.try_wait()?.is_none() {
            check()?;
            std::thread::sleep(Duration::from_millis(12));
        }
        Ok(bytes)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

pub(crate) fn source_path(path: &str) -> String {
    if cfg!(windows) {
        path.replace('\\', "/").to_lowercase()
    } else {
        path.to_owned()
    }
}

pub(crate) fn value_text(value: &Value) -> Option<String> {
    Some(match value {
        Value::Null => return None,
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| item.to_string())
            })
            .collect::<Vec<_>>()
            .join("、"),
        other => other.to_string(),
    })
}

fn parse(bytes: &[u8], files: &[PathBuf]) -> io::Result<Metadata> {
    let output: Vec<Map<String, Value>> = serde_json::from_slice(bytes)
        .map_err(|_| io::Error::other("メタデータを読み取れませんでした"))?;
    let mut metadata = Metadata {
        tags: Vec::new(),
        messages: Vec::new(),
    };
    for (index, record) in output.into_iter().enumerate() {
        let source = files
            .get(index)
            .and_then(|item| item.file_name())
            .filter(|_| index > 0)
            .map(|name| name.to_string_lossy().into_owned());
        for (key, value) in record {
            let Some((family, name)) = key.split_once(':') else {
                continue;
            };
            let name = name.rsplit(':').next().unwrap_or(name);
            let Some(text) = value_text(&value) else {
                continue;
            };
            if family == "ExifTool" {
                if matches!(name, "Warning" | "Error") {
                    metadata.messages.push(text);
                }
                continue;
            }
            metadata.tags.push(Tag {
                name: name.to_owned(),
                family: family.to_owned(),
                key,
                value: text,
                source: source.clone(),
            });
        }
    }
    metadata.tags.sort_by_key(Tag::order);
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tag_groups_and_identifies_sidecar_values() {
        let paths = [PathBuf::from("写真.jpg"), PathBuf::from("写真.xmp")];
        let json = r#"[{"SourceFile":"photo.jpg","EXIF:ExifIFD:ISO":200,"IPTC:Keywords":["テスト","旅行"]},{"SourceFile":"photo.xmp","XMP:XMP-xmp:Rating":5}]"#;
        let values = parse(json.as_bytes(), &paths).unwrap();
        assert!(
            values
                .tags
                .iter()
                .any(|tag| tag.family == "EXIF" && tag.name == "ISO" && tag.value == "200")
        );
        assert!(
            values
                .tags
                .iter()
                .any(|tag| tag.family == "IPTC" && tag.value.contains("旅行"))
        );
        assert!(
            values
                .tags
                .iter()
                .any(|tag| tag.family == "XMP" && tag.source.as_deref() == Some("写真.xmp"))
        );
    }

    #[test]
    fn reads_a_real_camera_file_through_the_portable_runtime() {
        let (Some(program), Some(photo)) = (
            std::env::var_os("XYVIEW_TEST_EXIFTOOL"),
            std::env::var_os("XYVIEW_TEST_EXIF_IMAGE"),
        ) else {
            return;
        };
        let result = read_with(Path::new(&program), Path::new(&photo), true).unwrap();
        assert!(
            result
                .tags
                .iter()
                .any(|tag| tag.family == "EXIF" && tag.name == "Model")
        );
        assert!(result.tags.iter().any(|tag| tag.name == "ImageWidth"));
        if Path::new(&photo).with_extension("xmp").is_file() {
            assert!(result.tags.iter().any(|tag| tag.family == "XMP"
                && tag.name == "Rating"
                && tag.value == "4"
                && tag.source.is_some()));
        }
        if let Some(jpeg) = std::env::var_os("XYVIEW_TEST_IPTC_IMAGE") {
            let tags = read_with(Path::new(&program), Path::new(&jpeg), false)
                .unwrap()
                .tags;
            assert!(tags.iter().any(|tag| tag.family == "IPTC"
                && tag.name == "Keywords"
                && tag.value.contains("mountains")));
            assert!(
                tags.iter().any(|tag| tag.family == "XMP"
                    && tag.name == "Title"
                    && tag.value == "fixture")
            );
        }
    }
}
