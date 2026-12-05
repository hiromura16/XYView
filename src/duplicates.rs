use std::collections::BTreeMap;
use std::fs::File;
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::Context;

pub(crate) mod details;

const BLOCK: usize = 64 * 1024;

pub struct Report {
    pub groups: Vec<Vec<usize>>,
    pub skipped: usize,
}

pub struct Search {
    results: Receiver<Report>,
    cancelled: Arc<AtomicBool>,
}

impl Search {
    pub fn start(photos: Vec<(usize, PathBuf)>, repaint: Context) -> Self {
        let (publish, results) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let token = Arc::clone(&cancelled);
        std::thread::spawn(move || {
            let report = search(&photos, &token);
            if publish.send(report).is_ok() {
                repaint.request_repaint();
            }
        });
        Self { results, cancelled }
    }

    pub fn result(&self) -> Result<Report, TryRecvError> {
        self.results.try_recv()
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn search(photos: &[(usize, PathBuf)], cancelled: &AtomicBool) -> Report {
    let mut sizes = BTreeMap::<u64, Vec<usize>>::new();
    let mut report = Report {
        groups: Vec::new(),
        skipped: 0,
    };
    for (index, (_, path)) in photos.iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) {
            return report;
        }
        match path.metadata() {
            Ok(meta) if meta.is_file() => sizes.entry(meta.len()).or_default().push(index),
            _ => report.skipped += 1,
        }
    }
    let mut left = vec![0; BLOCK];
    let mut right = vec![0; BLOCK];
    for (size, candidates) in sizes.into_iter().filter(|(_, group)| group.len() > 1) {
        let mut fingerprints = BTreeMap::<u64, Vec<usize>>::new();
        for candidate in candidates {
            if cancelled.load(Ordering::Relaxed) {
                return report;
            }
            match fingerprint(&photos[candidate].1, size, &mut left) {
                Ok(key) => fingerprints.entry(key).or_default().push(candidate),
                Err(_) => report.skipped += 1,
            }
        }
        for candidates in fingerprints.into_values().filter(|group| group.len() > 1) {
            let mut matches: Vec<Vec<usize>> = Vec::new();
            for candidate in candidates {
                if cancelled.load(Ordering::Relaxed) {
                    return report;
                }
                let mut accepted = false;
                for exact in &mut matches {
                    match equal(
                        &photos[exact[0]].1,
                        &photos[candidate].1,
                        size,
                        &mut left,
                        &mut right,
                        cancelled,
                    ) {
                        Ok(true) => {
                            exact.push(candidate);
                            accepted = true;
                            break;
                        }
                        Ok(false) => {}
                        Err(_) => {
                            report.skipped += 1;
                            break;
                        }
                    }
                }
                if !accepted {
                    matches.push(vec![candidate]);
                }
            }
            report.groups.extend(
                matches
                    .into_iter()
                    .filter(|group| group.len() > 1)
                    .map(|group| group.into_iter().map(|index| photos[index].0).collect()),
            );
        }
    }
    report.groups.sort_unstable_by_key(|group| group[0]);
    report
}

fn fingerprint(path: &Path, size: u64, buffer: &mut [u8]) -> io::Result<u64> {
    let mut file = File::open(path)?;
    let mut hash = DefaultHasher::new();
    let length = (buffer.len() as u64).min(size) as usize;
    file.read_exact(&mut buffer[..length])?;
    hash.write(&buffer[..length]);
    if size > length as u64 {
        file.seek(SeekFrom::End(-(length as i64)))?;
        file.read_exact(&mut buffer[..length])?;
        hash.write(&buffer[..length]);
    }
    Ok(hash.finish())
}

fn equal(
    a: &Path,
    b: &Path,
    size: u64,
    left: &mut [u8],
    right: &mut [u8],
    cancelled: &AtomicBool,
) -> io::Result<bool> {
    let mut a = File::open(a)?;
    let mut b = File::open(b)?;
    if a.metadata()?.len() != size || b.metadata()?.len() != size {
        return Ok(false);
    }
    let mut remaining = size;
    while remaining > 0 {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let length = (left.len() as u64).min(remaining) as usize;
        a.read_exact(&mut left[..length])?;
        b.read_exact(&mut right[..length])?;
        if left[..length] != right[..length] {
            return Ok(false);
        }
        remaining -= length as u64;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn checks_middle_bytes_even_when_first_and_last_blocks_match() {
        let folder = tempfile::tempdir().unwrap();
        let paths = ["a.jpg", "b.jpg", "c.jpg"].map(|name| folder.path().join(name));
        let mut bytes = vec![1; BLOCK * 3];
        fs::write(&paths[0], &bytes).unwrap();
        fs::write(&paths[1], &bytes).unwrap();
        bytes[BLOCK + 10] = 2;
        fs::write(&paths[2], &bytes).unwrap();
        let photos = paths.into_iter().enumerate().collect::<Vec<_>>();
        let result = search(&photos, &AtomicBool::new(false));
        assert_eq!(result.groups, vec![vec![0, 1]]);
        assert_eq!(result.skipped, 0);
    }
}
