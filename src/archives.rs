use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read};
use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use windows::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, MoveFileW};
use windows::core::PCWSTR;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub size: u64,
    index: usize,
}

pub struct Listing {
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    pub skipped: usize,
    media: (bool, bool, bool),
    stamp: (u64, SystemTime),
}

pub struct Gallery {
    pub source: PathBuf,
    pub playlist: PathBuf,
    pub(crate) selected_member: Option<PathBuf>,
    _temporary: tempfile::TempDir,
}

impl Gallery {
    pub(crate) fn media_directory(&self) -> PathBuf {
        self._temporary.path().join("media")
    }
}

impl PartialEq for Gallery {
    fn eq(&self, other: &Self) -> bool {
        self.playlist == other.playlist
    }
}

impl Eq for Gallery {}

pub fn recognized(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

impl Listing {
    pub fn read(path: PathBuf) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let file = File::open(&path)?;
        let stamp = stamp(&file)?;
        let mut archive = ZipArchive::new(BufReader::new(file)).map_err(io::Error::other)?;
        let mut entries = Vec::with_capacity(archive.len());
        let mut skipped = 0;
        let mut media = (false, false, false);
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index).map_err(io::Error::other)?;
            if entry.is_dir() {
                continue;
            }
            match entry
                .enclosed_name()
                .filter(|name| !entry.is_symlink() && usable(name))
            {
                Some(path) => {
                    if crate::catalog::supported(&path) {
                        if crate::catalog::is_raw(&path) {
                            media.1 = true;
                        } else if crate::catalog::is_video(&path) {
                            media.2 = true;
                        } else {
                            media.0 = true;
                        }
                    }
                    entries.push(Entry {
                        path,
                        size: entry.size(),
                        index,
                    });
                }
                None => skipped += 1,
            }
        }
        Ok(Self {
            path,
            entries,
            skipped,
            media,
            stamp,
        })
    }

    pub fn has_media(&self, raw: bool, videos: bool) -> bool {
        self.media.0 || self.media.1 && raw || self.media.2 && videos
    }

    pub fn gallery(&self, selected: Option<usize>, raw: bool, videos: bool) -> io::Result<Gallery> {
        let temporary = tempfile::Builder::new().prefix("xyview-zip-").tempdir()?;
        let media = temporary.path().join("media");
        fs::create_dir(&media)?;
        let items = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                (selected.is_none_or(|selected| selected == index)
                    && crate::catalog::supported(&entry.path)
                    && (raw || !crate::catalog::is_raw(&entry.path))
                    && (videos || !crate::catalog::is_video(&entry.path)))
                .then_some(entry)
            });
        let extracted = self.unpack(items, &media)?;
        if extracted.is_empty() {
            return Err(io::Error::other("表示できる写真や動画がありません"));
        }
        let playlist = temporary.path().join("archive.m3u8");
        crate::file_list::write(&playlist, &extracted)?;
        Ok(Gallery {
            source: self.path.clone(),
            playlist,
            selected_member: selected.map(|index| self.entries[index].path.clone()),
            _temporary: temporary,
        })
    }

    pub fn extract(&self, destination: &Path) -> io::Result<usize> {
        let destination = std::path::absolute(destination)?;
        let name = self
            .path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("ZIP");
        let basename = format!("{name} (展開)");
        if !crate::file_ops::valid_filename(&basename) {
            return Err(io::Error::other(
                "展開先に使える名前のZIPファイルを選択してください",
            ));
        }
        let final_path = destination.join(basename);
        let temporary = tempfile::tempdir_in(&destination)?;
        let stage = temporary.path().join("files");
        fs::create_dir(&stage)?;
        let count = self.unpack(self.entries.iter(), &stage)?.len();
        let from: Vec<u16> = stage.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = final_path
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        unsafe { MoveFileW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr())) }?;
        Ok(count)
    }

    fn unpack<'a>(
        &self,
        entries: impl IntoIterator<Item = &'a Entry>,
        destination: &Path,
    ) -> io::Result<Vec<Arc<Path>>> {
        let file = File::open(&self.path)?;
        if stamp(&file)? != self.stamp {
            return Err(io::Error::other(
                "ZIPが更新されました。読み込み直してください",
            ));
        }
        let mut archive = ZipArchive::new(BufReader::new(file)).map_err(io::Error::other)?;
        let mut output = Vec::new();
        for entry in entries {
            let mut source = archive.by_index(entry.index).map_err(io::Error::other)?;
            if source.enclosed_name().as_ref() != Some(&entry.path)
                || source.size() != entry.size
                || source.is_symlink()
            {
                return Err(io::Error::other(
                    "ZIPの内容が一覧を開いたときから変わっています",
                ));
            }
            let path = destination.join(&entry.path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut target = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            let count = io::copy(
                &mut source.by_ref().take(entry.size.saturating_add(1)),
                &mut target,
            )?;
            if count != entry.size {
                return Err(io::Error::other("ZIP内のファイルサイズが一致しません"));
            }
            output.push(path.into());
        }
        Ok(output)
    }
}

pub fn compress(selected: &[PathBuf], destination: &Path) -> io::Result<usize> {
    if selected.is_empty() || !recognized(destination) {
        return Err(io::Error::other(
            "対象ファイルと保存先のZIP名を指定してください",
        ));
    }
    let destination = std::path::absolute(destination)?;
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("保存先を選んでください"))?;
    let mut stage = tempfile::NamedTempFile::new_in(parent)?;
    let mut seen = BTreeSet::new();
    let mut archive = ZipWriter::new(stage.as_file_mut());
    for path in selected {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| crate::file_ops::valid_filename(name))
            .ok_or_else(|| io::Error::other("ZIPに保存できない名前があります"))?;
        if !seen.insert(name.to_lowercase()) {
            return Err(io::Error::other(format!(
                "ZIP内でファイル名が重なります。{name}"
            )));
        }
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::other("通常のファイルを選んでください"));
        }
        let options = SimpleFileOptions::default()
            .large_file(metadata.len() >= u32::MAX as u64)
            .compression_method(CompressionMethod::Deflated);
        archive
            .start_file(name, options)
            .map_err(io::Error::other)?;
        io::copy(&mut file, &mut archive)?;
    }
    archive.finish().map_err(io::Error::other)?.sync_all()?;
    stage
        .persist_noclobber(destination)
        .map_err(|error| error.error)?;
    Ok(selected.len())
}

fn usable(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|part| {
        matches!(part, Component::Normal(name) if name.to_str().is_some_and(crate::file_ops::valid_filename))
    })
}

fn stamp(file: &File) -> io::Result<(u64, SystemTime)> {
    let info = file.metadata()?;
    Ok((info.len(), info.modified()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn expands_deflated_unicode_entries_preserving_the_hierarchy() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let input = root.join("旅行.zip");
        let mut writer = ZipWriter::new(File::create(&input).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer.start_file("日光/朝.jpg", options).unwrap();
        writer.write_all(b"sample photo").unwrap();
        writer.start_file("日光/撮影メモ.txt", options).unwrap();
        writer.write_all("雪の朝".as_bytes()).unwrap();
        writer.finish().unwrap();
        let checked = listing_and_open(&input);
        let picture = checked.entries[0].path.clone();
        assert_eq!(picture, Path::new("日光").join("朝.jpg"));
        let gallery = checked.gallery(None, true, true).unwrap();
        let files: Vec<_> = crate::file_list::Playlist::open(&gallery.playlist)
            .unwrap()
            .collect::<io::Result<_>>()
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(fs::read(&files[0]).unwrap(), b"sample photo");
        assert_eq!(checked.extract(root).unwrap(), 2);
        assert_eq!(
            fs::read_to_string(root.join("旅行 (展開)").join("日光").join("撮影メモ.txt")).unwrap(),
            "雪の朝"
        );
        assert!(checked.extract(root).is_err());
        drop(gallery);
        assert!(!files[0].exists());
    }

    #[test]
    fn compression_creates_a_separate_zip_and_preserves_an_existing_destination() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let photo = root.join("桜.jpg");
        fs::write(&photo, b"photo").unwrap();
        let path = root.join("圧縮.zip");
        assert_eq!(compress(std::slice::from_ref(&photo), &path).unwrap(), 1);
        let before = fs::read(&path).unwrap();
        assert!(compress(&[photo], &path).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(listing_and_open(&path).entries[0].path, Path::new("桜.jpg"));
    }

    fn listing_and_open(file: &Path) -> Listing {
        let checked = Listing::read(file.to_owned()).unwrap();
        assert!(checked.has_media(false, false));
        checked
    }
}
