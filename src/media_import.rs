use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::file_ops::{self, Plan};
use crate::metadata_write::{self, Storage};
use crate::{batch_convert, batch_rename};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Folders {
    #[default]
    Flat,
    Original,
    Date,
}

#[derive(Clone)]
pub(crate) struct Output {
    pub root: PathBuf,
    pub metadata: Option<(String, PathBuf, metadata_write::Recipe)>,
}

pub struct Import {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub recursive: bool,
    pub raw: bool,
    pub hidden: bool,
    pub related: Option<String>,
    pub folders: Folders,
    pub names: Option<batch_rename::Recipe>,
    pub metadata: Option<(String, metadata_write::Recipe)>,
}

impl Import {
    pub fn prepare(self) -> io::Result<Plan> {
        let program = if self.metadata.is_some() || self.folders == Folders::Date {
            crate::metadata::runtime().ok()
        } else {
            None
        };
        self.prepare_with(program.as_deref())
    }

    fn prepare_with(self, program: Option<&Path>) -> io::Result<Plan> {
        let source = fs::canonicalize(&self.source)?;
        let destination = fs::canonicalize(&self.destination)?;
        if source == destination || destination.starts_with(&source) {
            return Err(io::Error::other(
                "取り込み先には、取り込み元の外にあるフォルダを選んでください",
            ));
        }
        if !destination.is_dir() {
            return Err(io::Error::other("取り込み先のフォルダが見つかりません"));
        }
        let root = std::path::absolute(&self.destination)?;
        let inputs = batch_convert::folder_inputs(
            &std::path::absolute(&self.source)?,
            self.recursive,
            self.raw,
            self.hidden,
        )?;
        if inputs.is_empty() {
            return Err(io::Error::other("取り込める画像が見つかりません"));
        }
        let (paths, groups) = group_inputs(&inputs, self.related.is_some());
        let mut numbers = BTreeMap::new();
        if let Some(recipe) = &self.names {
            numbers.extend(batch_rename::names(
                recipe,
                paths.clone(),
                self.related.is_some(),
            )?);
        }
        let dates = if self.folders == Folders::Date {
            paths
                .iter()
                .map(|path| date_folder(path, program, self.related.is_some()))
                .collect::<io::Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        let mut pairs = Vec::with_capacity(inputs.len());
        for (input, group) in inputs.into_iter().zip(groups) {
            let parent = match self.folders {
                Folders::Flat => root.clone(),
                Folders::Original => root.join(input.relative.unwrap_or_default()),
                Folders::Date => root.join(&dates[group]),
            };
            let name = if let Some(renamed) = numbers.get(&paths[group]) {
                let renamed = Path::new(renamed);
                let mut name = renamed.file_stem().unwrap_or_default().to_owned();
                if let Some(extension) = input.path.extension() {
                    name.push(".");
                    name.push(extension);
                }
                name
            } else {
                input.path.file_name().unwrap_or_default().to_owned()
            };
            if !name.to_str().is_some_and(file_ops::valid_filename) {
                return Err(io::Error::other(format!(
                    "画像の保存名が使えません。{}",
                    input.path.display()
                )));
            }
            pairs.push((input.path, parent.join(name)));
        }
        let metadata = self
            .metadata
            .map(|(label, mut recipe)| {
                let program = program.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "XMP保存用のExifToolが見つかりません",
                    )
                })?;
                recipe.storage = Storage::Sidecar;
                Ok::<_, io::Error>((label, program.to_owned(), recipe))
            })
            .transpose()?;
        file_ops::plan_import(pairs, self.related.as_deref(), Output { root, metadata })
    }
}

fn group_inputs(inputs: &[batch_convert::Input], related: bool) -> (Vec<PathBuf>, Vec<usize>) {
    if !related {
        let paths = inputs.iter().map(|input| input.path.clone()).collect();
        return (paths, (0..inputs.len()).collect());
    }
    let mut representatives = Vec::new();
    let mut by_stem = BTreeMap::new();
    let groups = inputs
        .iter()
        .map(|input| {
            let key = input
                .path
                .with_extension("")
                .to_string_lossy()
                .to_lowercase();
            *by_stem.entry(key).or_insert_with(|| {
                representatives.push(input.path.clone());
                representatives.len() - 1
            })
        })
        .collect();
    (representatives, groups)
}

fn date_folder(path: &Path, program: Option<&Path>, sidecars: bool) -> io::Result<PathBuf> {
    let shot = program
        .and_then(|program| crate::metadata::read_with(program, path, sidecars).ok())
        .and_then(|metadata| {
            metadata
                .tags
                .iter()
                .filter(|tag| tag.name.eq_ignore_ascii_case("DateTimeOriginal"))
                .find_map(|tag| {
                    let value = tag.value.get(..10)?.replace(':', "-");
                    let (year, rest) = value.split_once('-')?;
                    let (month, day) = rest.split_once('-')?;
                    let year = year.parse::<u16>().ok()?;
                    let month = month.parse::<u8>().ok()?;
                    let day = day.parse::<u8>().ok()?;
                    (year > 0 && (1..=12).contains(&month) && (1..=31).contains(&day))
                        .then(|| format!("{year:04}-{month:02}-{day:02}"))
                })
        });
    let date = match shot {
        Some(date) => date,
        None => crate::photos::modified_label(&fs::metadata(path)?)
            .and_then(|value| value.get(..10).map(str::to_owned))
            .ok_or_else(|| io::Error::other(format!("日付を取得できません。{}", path.display())))?,
    };
    Ok(Path::new(&date[..4]).join(&date))
}

impl Output {
    pub(crate) fn create_parent(&self, destination: &Path) -> io::Result<()> {
        let parent = destination
            .parent()
            .and_then(|parent| parent.strip_prefix(&self.root).ok())
            .ok_or_else(|| io::Error::other("取り込み先のフォルダが無効です"))?;
        let mut current = self.root.clone();
        for component in parent.components() {
            let Component::Normal(name) = component else {
                return Err(io::Error::other("取り込み先のフォルダが無効です"));
            };
            current.push(name);
            match fs::create_dir(&current) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let info = fs::symlink_metadata(&current)?;
                    if !info.is_dir()
                        || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                    {
                        return Err(io::Error::other(format!(
                            "通常のフォルダを指定してください。{}",
                            current.display()
                        )));
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(crate) fn apply_metadata(
        &self,
        imported: Vec<PathBuf>,
        copies: &[(PathBuf, PathBuf)],
    ) -> io::Result<()> {
        let Some((_, program, recipe)) = &self.metadata else {
            return Ok(());
        };
        let copied: BTreeSet<_> = copies
            .iter()
            .map(|(_, target)| target.to_string_lossy().to_lowercase())
            .collect();
        let (targets, mut errors) = metadata_write::prepare(imported, Storage::Sidecar);
        for target in targets {
            let applied = if target.creates_sidecar()
                || copied.contains(&target.path.to_string_lossy().to_lowercase())
            {
                metadata_write::apply(program, &target, recipe, false)
            } else {
                Err(io::Error::other("既存のXMPがあるため保存できません"))
            };
            if let Err(error) = applied {
                errors.push((target.path, error.to_string()));
            }
        }
        if let Some((path, error)) = errors.first() {
            return Err(io::Error::other(format!(
                "画像をコピーしました。XMPテンプレートの適用に失敗したファイルが {} 件あります。{}: {error}",
                errors.len(),
                path.display()
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_ops::{Options, Request};
    use crate::metadata_write::{Field, Value};

    fn import(root: &Path) -> Import {
        let source = root.join("カード").join("DCIM");
        let destination = root.join("保管");
        fs::create_dir_all(source.join("100IMAGE")).unwrap();
        fs::create_dir(&destination).unwrap();
        Import {
            source,
            destination,
            recursive: true,
            related: Some("xmp".into()),
            folders: Folders::Original,
            raw: true,
            hidden: false,
            names: Some(batch_rename::Recipe {
                template: "旅_{n}".into(),
                first: 7,
                width: 2,
                ..Default::default()
            }),
            metadata: None,
        }
    }

    #[test]
    fn copies_card_hierarchy_and_related_files_with_one_number_per_photo() {
        let temp = tempfile::tempdir().unwrap();
        let import = import(temp.path());
        let source = import.source.join("100IMAGE");
        let output = import.destination.join("100IMAGE");
        for name in ["夜景.ARW", "夜景.JPG", "夜景.JPG.xmp", "夜景.xmp", "他.txt"] {
            fs::write(source.join(name), name).unwrap();
        }
        let plan = import.prepare().unwrap();
        assert_eq!(plan.items.len(), 4);
        assert!(!output.exists());
        let result = file_ops::execute(
            temp.path(),
            Request::Apply(plan.clone()),
            Options::default(),
        );
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(result.copies.len(), 4);
        for (name, original) in [
            ("旅_07.ARW", "夜景.ARW"),
            ("旅_07.JPG", "夜景.JPG"),
            ("旅_07.JPG.xmp", "夜景.JPG.xmp"),
            ("旅_07.xmp", "夜景.xmp"),
        ] {
            assert_eq!(fs::read(output.join(name)).unwrap(), original.as_bytes());
            assert_eq!(
                fs::read(source.join(original)).unwrap(),
                original.as_bytes()
            );
        }
        let result = file_ops::execute(temp.path(), Request::Apply(plan), Options::default());
        assert!(result.error.is_some());
        assert!(result.copies.is_empty());
    }

    #[test]
    fn uses_capture_day_and_applies_a_preset_only_to_imported_photos() {
        let Some(program) = std::env::var_os("XYVIEW_TEST_EXIFTOOL") else {
            return;
        };
        let program = Path::new(&program);
        let temp = tempfile::tempdir().unwrap();
        let mut import = import(temp.path());
        let source = import.source.join("100IMAGE").join("桜 %d.jpg");
        image::RgbImage::new(32, 24).save(&source).unwrap();
        let mut shooting = metadata_write::Recipe {
            storage: Storage::Exif,
            ..Default::default()
        };
        shooting.values.insert(
            Field::Taken,
            Value {
                text: "2023:04:02 01:02:03".into(),
                remove: false,
            },
        );
        let (targets, errors) = metadata_write::prepare(vec![source.clone()], Storage::Exif);
        assert!(errors.is_empty());
        metadata_write::apply(program, &targets[0], &shooting, false).unwrap();
        let original = fs::read(&source).unwrap();
        let mut preset = metadata_write::Recipe::default();
        preset.values.insert(
            Field::Title,
            Value {
                text: "春の旅行".into(),
                remove: false,
            },
        );
        import.folders = Folders::Date;
        import.metadata = Some(("旅行".into(), preset));
        let output = import
            .destination
            .join("2023")
            .join("2023-04-02")
            .join("旅_07.jpg");
        let plan = import.prepare_with(Some(program)).unwrap();
        assert_eq!(plan.items[0].destination, output);
        let result = file_ops::execute(temp.path(), Request::Apply(plan), Options::default());
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(fs::read(&output).unwrap(), original);
        assert_eq!(fs::read(&source).unwrap(), original);
        assert!(!source.with_extension("jpg.xmp").exists());
        let tags = crate::metadata::read_with(program, &output, true)
            .unwrap()
            .tags;
        assert!(
            tags.iter()
                .any(|tag| tag.name == "Title" && tag.value == "春の旅行" && tag.source.is_some())
        );
    }
}
