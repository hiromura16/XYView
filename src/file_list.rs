use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn recognized(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["m3u8", "m3u", "txt"]
                .iter()
                .any(|kind| extension.eq_ignore_ascii_case(kind))
        })
}

pub struct Playlist {
    source: PathBuf,
    base: PathBuf,
    lines: io::Lines<BufReader<File>>,
}

impl Playlist {
    pub fn open(path: &Path) -> io::Result<Self> {
        let source = std::path::absolute(path)?;
        let base = source
            .parent()
            .ok_or_else(|| io::Error::other("一覧の保存フォルダがありません"))?
            .to_owned();
        let lines = BufReader::new(File::open(&source)?).lines();
        Ok(Self {
            source,
            base,
            lines,
        })
    }
}

impl Iterator for Playlist {
    type Item = io::Result<PathBuf>;

    fn next(&mut self) -> Option<Self::Item> {
        for line in self.lines.by_ref() {
            let line = match line {
                Ok(line) => line,
                Err(error) => return Some(Err(error)),
            };
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() || line.starts_with('#') || line.contains("://") {
                continue;
            }
            let path = std::path::absolute(self.base.join(line));
            if path.as_ref().ok() == Some(&self.source) {
                continue;
            }
            return Some(path);
        }
        None
    }
}

pub fn write(path: &Path, items: &[Arc<Path>]) -> io::Result<usize> {
    if !recognized(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "一覧の拡張子にはM3U8またはTXTを指定してください",
        ));
    }
    let destination = std::path::absolute(path)?;
    let folder = destination
        .parent()
        .ok_or_else(|| io::Error::other("一覧の保存フォルダがありません"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    let is_m3u = destination
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("m3u8") || value.eq_ignore_ascii_case("m3u")
        });
    {
        let mut output = BufWriter::new(temporary.as_file_mut());
        if is_m3u {
            writeln!(output, "#EXTM3U")?;
        }
        for item in items {
            let absolute = std::path::absolute(item)?;
            let name = absolute
                .to_str()
                .filter(|path| !path.contains(['\r', '\n']))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "テキスト一覧に保存できないファイル名があります",
                    )
                })?;
            writeln!(output, "{name}")?;
        }
        output.flush()?;
    }
    temporary.as_file().sync_all()?;
    temporary
        .persist(destination)
        .map_err(|error| error.error)?;
    Ok(items.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn round_trips_file_order_and_unicode_and_reads_relative_paths() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("一覧.m3u8");
        let items: Vec<Arc<Path>> = ["冬 写真.jpg", "猫の動画.mp4"]
            .into_iter()
            .map(|name| Arc::from(directory.path().join(name)))
            .collect();
        assert_eq!(write(&path, &items).unwrap(), items.len());
        let imported = Playlist::open(&path)
            .unwrap()
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        assert!(
            imported
                .iter()
                .zip(&items)
                .all(|(read, original)| read == original.as_ref())
        );
        fs::write(&path, "\u{feff}#EXTM3U\r\n#EXTINF:1,clip\r\n猫の動画.mp4\r\nhttps://example.com/image.jpg\r\n冬 写真.jpg\r\n").unwrap();
        let imported = Playlist::open(&path)
            .unwrap()
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(imported, [items[1].to_path_buf(), items[0].to_path_buf()]);
    }
}
