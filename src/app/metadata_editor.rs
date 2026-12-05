use super::*;
use crate::metadata_write::{self, Field, KeywordMode, MetadataGroups, Recipe, Storage, Target};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct Panel {
    pub(super) open: bool,
    recipe: Recipe,
    title: String,
    preparing: Option<Receiver<Preview>>,
    preview: Option<Preview>,
    task: Option<(Receiver<Outcome>, Arc<AtomicBool>)>,
    outcome: Option<Outcome>,
}

struct Preview {
    recipe: Recipe,
    removals: bool,
    targets: Vec<Target>,
    problems: Vec<(PathBuf, String)>,
}

#[derive(Default)]
struct Outcome {
    done: usize,
    stopped: bool,
    problems: Vec<(PathBuf, String)>,
    error: Option<String>,
    visual_changes: HashSet<Arc<Path>>,
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_metadata_editor(&mut self, ctx: &Context) {
        if !crate::qa::metadata_editor()
            || self.probe.is_none()
            || self.changes.is_some()
            || self.order.is_empty()
            || self.tag_editor.open
        {
            return;
        }
        self.pick(0, egui::Modifiers::NONE);
        self.tag_editor.open = true;
        if let Some(mode) = crate::qa::metadata_editor_mode() {
            match mode.as_str() {
                "folder" => self.tag_editor.recipe.storage = Storage::FolderDescription,
                "jpeg" => self.tag_editor.recipe.storage = Storage::JpegComment,
                "groups" | "groups-confirm" => {
                    self.tag_editor.recipe.storage = Storage::RemoveGroups;
                    self.tag_editor.recipe.groups.exif = true;
                    self.tag_editor.recipe.groups.xmp = true;
                    if mode == "groups-confirm" {
                        self.prepare_metadata_write(self.tag_editor.recipe.clone(), false, ctx);
                    }
                }
                "merge" => {
                    self.tag_editor.recipe.set_keyword_mode(KeywordMode::Merge);
                    self.tag_editor
                        .recipe
                        .values
                        .entry(Field::Keywords)
                        .or_default()
                        .text = "東京、夜景\n散歩".to_owned();
                }
                _ => {}
            }
        }
        self.tag_editor
            .recipe
            .values
            .entry(Field::Description)
            .or_default()
            .text = "秋の撮影記録".into();
    }

    pub(super) fn metadata_editor_updates(&mut self, ctx: &Context) {
        if let Some(preparing) = &self.tag_editor.preparing {
            match preparing.try_recv() {
                Ok(preview) => {
                    self.tag_editor.preview = Some(preview);
                    self.tag_editor.preparing = None;
                    self.tag_editor.outcome = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.tag_editor.preparing = None,
            }
        }
        if let Some((task, _)) = &self.tag_editor.task {
            let outcome = match task.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Outcome {
                    error: Some("メタデータ編集が中断されました".into()),
                    ..Outcome::default()
                }),
            };
            if let Some(mut outcome) = outcome {
                if outcome.done != 0 {
                    self.metadata_panel.invalidate();
                    self.detail_info.clear();
                    if !outcome.visual_changes.is_empty() {
                        self.folder_covers.clear();
                        self.rebuild_thumbnail_paths(
                            std::mem::take(&mut outcome.visual_changes),
                            ctx,
                        );
                    }
                    if matches!(self.group_choice(), GroupBy::Captured | GroupBy::Modified)
                        || matches!(
                            self.sort_choice().0.feature(),
                            Some(Feature::SortCapture | Feature::SortProperties)
                        )
                    {
                        self.sorting.clear();
                    }
                }
                self.tag_editor.outcome = Some(outcome);
                self.tag_editor.task = None;
                ctx.request_repaint();
            }
        }
    }

    fn allowed_storage(&self, storage: Storage) -> bool {
        self.enabled(match storage {
            Storage::Sidecar => Feature::XmpSidecarWrite,
            Storage::Xmp => Feature::XmpEmbed,
            Storage::Iptc => Feature::IptcEdit,
            Storage::Exif => Feature::ExifEdit,
            Storage::FolderDescription => Feature::FolderDescriptions,
            Storage::JpegComment => Feature::JpegComments,
            Storage::RemoveGroups => Feature::MetadataGroupRemoval,
        })
    }

    pub(super) fn metadata_editor_ui(&mut self, ctx: &Context) {
        if !self.enabled(Feature::MetadataWrite) {
            return;
        }
        if self.tag_editor.open {
            let mut open = true;
            let mut prepare = false;
            let removals = self.enabled(Feature::MetadataRemoval);
            let append = self.enabled(Feature::MetadataKeywordAppend);
            let merge = self.enabled(Feature::MetadataKeywordMerge);
            let gps = self.enabled(Feature::GpsEdit);
            let modes: Vec<_> = Storage::ALL
                .into_iter()
                .filter(|&storage| self.allowed_storage(storage))
                .collect();
            egui::Window::new("メタデータを編集")
                .open(&mut open)
                .default_width(580.0)
                .show(ctx, |ui| {
                    if self.enabled(Feature::MetadataPresets) {
                        self.metadata_presets(ui);
                    }
                    let recipe = &mut self.tag_editor.recipe;
                    egui::ComboBox::from_label("編集方法")
                        .selected_text(recipe.storage.label())
                        .show_ui(ui, |ui| {
                            for storage in &modes {
                                ui.selectable_value(&mut recipe.storage, *storage, storage.label());
                            }
                        });
                    if recipe.storage == Storage::RemoveGroups {
                        ui.label("画像から削除する情報を選択");
                        group_options(ui, &mut recipe.groups);
                        if recipe.groups.exif || recipe.groups.profile {
                            ui.label("EXIFには画像の向き、ICCプロファイルには色の表示に必要な情報が含まれます。");
                        }
                    }
                    if !gps {
                        recipe.values.retain(|field, _| !field.coordinates());
                    }
                    for field in Field::ALL.into_iter().filter(|field| {
                        field.supports(recipe.storage) && (gps || !field.coordinates())
                    }) {
                        let change = recipe.values.entry(field).or_default();
                        if !removals {
                            change.remove = false;
                        }
                        ui.horizontal_wrapped(|ui| {
                            let comment = field == Field::Description
                                && matches!(
                                    recipe.storage,
                                    Storage::FolderDescription | Storage::JpegComment
                                );
                            ui.label(if comment {
                                "コメント"
                            } else {
                                field.label()
                            });
                            let hint = match field {
                                Field::Taken => "2026:12:05 14:30:00",
                                Field::Latitude => "例 35.6895",
                                Field::Longitude => "例 139.6917",
                                Field::Keywords => "コンマ、読点、改行などで区切る",
                                _ => "空欄は変更しない",
                            };
                            let input = if comment || field == Field::Keywords {
                                egui::TextEdit::multiline(&mut change.text)
                                    .desired_rows(if comment { 4 } else { 2 })
                            } else {
                                egui::TextEdit::singleline(&mut change.text)
                            };
                            let input = ui.add_enabled(
                                !change.remove,
                                input.desired_width(305.0).hint_text(hint),
                            );
                            self.keyboard_editing |= input.has_focus();
                            if removals {
                                ui.checkbox(&mut change.remove, "値を削除");
                            }
                        });
                    }
                    if (append || merge) && Field::Keywords.supports(recipe.storage) {
                        let mut mode = effective_keyword_mode(recipe, append, merge);
                        let initial = mode;
                        egui::ComboBox::from_label("キーワードの扱い")
                            .selected_text(mode.label())
                            .show_ui(ui, |ui| {
                                for item in KeywordMode::ALL
                                    .into_iter()
                                    .filter(|item| keyword_available(*item, append, merge))
                                {
                                    ui.selectable_value(&mut mode, item, item.label());
                                }
                            });
                        if mode != initial {
                            recipe.set_keyword_mode(mode);
                        }
                    }
                    let valid = modes.contains(&recipe.storage)
                        && recipe.has_changes(removals)
                        && !self.selected.is_empty()
                        && self.tag_editor.task.is_none()
                        && self.tag_editor.preparing.is_none()
                        && self.tag_editor.preview.is_none();
                    prepare = ui
                        .add_enabled(valid, egui::Button::new(if recipe.storage == Storage::RemoveGroups {
                            "削除する画像を確認"
                        } else {
                            "書き込みを確認"
                        }))
                        .clicked();
                });
            self.tag_editor.open = open;
            if prepare {
                let mut recipe = self.tag_editor.recipe.clone();
                recipe.set_keyword_mode(effective_keyword_mode(&recipe, append, merge));
                let removals = removals && recipe.storage != Storage::RemoveGroups;
                self.prepare_metadata_write(recipe, removals, ctx);
            }
        }
        self.metadata_preview(ctx);
        self.metadata_outcome(ctx);
        #[cfg(feature = "qa")]
        if self.tag_editor.open
            && crate::qa::metadata_editor()
            && (crate::qa::metadata_editor_mode().as_deref() != Some("groups-confirm")
                || self
                    .tag_editor
                    .preview
                    .as_ref()
                    .is_some_and(|preview| !preview.targets.is_empty()))
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "metadata-editor.png");
        }
    }

    fn prepare_metadata_write(&mut self, recipe: Recipe, removals: bool, ctx: &Context) {
        let paths = self.selected_paths();
        let (sender, receiver) = mpsc::sync_channel(1);
        self.tag_editor.preparing = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let (targets, problems) = recipe.prepare(paths);
            let _ = sender.send(Preview {
                recipe,
                removals,
                targets,
                problems,
            });
            ctx.request_repaint();
        });
    }

    fn metadata_presets(&mut self, ui: &mut Ui) {
        ui.collapsing("テンプレート", |ui| {
            ui.menu_button("保存済みテンプレートを開く", |ui| {
                for (title, recipe) in &self.settings.metadata_presets {
                    if ui.button(title).clicked() {
                        self.tag_editor.recipe = recipe.clone();
                        self.tag_editor.title.clone_from(title);
                        ui.close();
                    }
                }
            });
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.tag_editor.title)
                    .hint_text("テンプレート名")
                    .char_limit(100),
            );
            self.keyboard_editing |= input.has_focus();
            let title = self.tag_editor.title.trim().to_owned();
            if ui
                .add_enabled(!title.is_empty(), egui::Button::new("テンプレートを保存"))
                .clicked()
            {
                self.settings
                    .metadata_presets
                    .insert(title.clone(), self.tag_editor.recipe.clone());
                self.persist();
            }
            if ui
                .add_enabled(
                    self.settings.metadata_presets.contains_key(&title),
                    egui::Button::new("テンプレートを削除"),
                )
                .clicked()
            {
                self.settings.metadata_presets.remove(&title);
                self.persist();
            }
        });
    }

    fn metadata_preview(&mut self, ctx: &Context) {
        let Some(preview) = &self.tag_editor.preview else {
            return;
        };
        let mut open = true;
        let mut write = false;
        let group_removal = preview.recipe.storage == Storage::RemoveGroups;
        let title = if group_removal {
            "削除する画像と情報を確認"
        } else {
            "メタデータの書き込み先を確認"
        };
        egui::Window::new(title)
            .open(&mut open)
            .default_width(615.0)
            .show(ctx, |ui| {
                let copies = preview
                    .targets
                    .iter()
                    .filter(|target| target.creates_sidecar())
                    .count();
                if group_removal {
                    ui.label(format!("{} 件の画像から削除", preview.targets.len()));
                    ui.label(
                        preview
                            .recipe
                            .groups
                            .labels()
                            .collect::<Vec<_>>()
                            .join("、"),
                    );
                    if !preview.targets.is_empty() {
                        ui.label("初回編集前のファイルは末尾に _original を付けて保存します。");
                    }
                } else if preview.recipe.storage == Storage::FolderDescription {
                    let count: usize = preview.targets.iter().map(Target::comment_count).sum();
                    ui.label(format!(
                        "{count} ファイルのコメント · {} フォルダ",
                        preview.targets.len()
                    ));
                } else {
                    ui.label(format!(
                        "{} 件を更新 · 新規XMP {} 件",
                        preview.targets.len() - copies,
                        copies
                    ));
                    if preview.targets.len() > copies {
                        ui.label(
                            "更新するファイルの元データは末尾に _original を付けて保存します。",
                        );
                    }
                }
                egui::ScrollArea::vertical().max_height(190.0).show_rows(
                    ui,
                    26.0,
                    preview.targets.len(),
                    |ui, rows| {
                        for target in &preview.targets[rows] {
                            let label = if group_removal {
                                format!(
                                    "{} · {}",
                                    target
                                        .path
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy(),
                                    target.path.parent().unwrap_or(Path::new("")).display(),
                                )
                            } else if preview.recipe.storage == Storage::FolderDescription {
                                format!("{} · {} 件", target.path.display(), target.comment_count())
                            } else {
                                target.path.display().to_string()
                            };
                            ui.add(egui::Label::new(&label).truncate()).on_hover_text(
                                if group_removal {
                                    target.path.display().to_string()
                                } else {
                                    label
                                },
                            );
                        }
                    },
                );
                if group_removal && !preview.problems.is_empty() {
                    ui.collapsing(format!("対象外 {} 件", preview.problems.len()), |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("skipped-metadata-removals")
                            .max_height(120.0)
                            .show_rows(ui, 26.0, preview.problems.len(), |ui, rows| {
                                for (path, reason) in &preview.problems[rows] {
                                    let message = format!(
                                        "{} · {reason}",
                                        path.file_name().unwrap_or_default().to_string_lossy()
                                    );
                                    ui.add(egui::Label::new(&message).truncate())
                                        .on_hover_text(format!("{}\n{reason}", path.display()));
                                }
                            });
                    });
                } else if !preview.problems.is_empty() {
                    ui.label(
                        RichText::new(format!("対象外 {} 件", preview.problems.len()))
                            .color(accent_color()),
                    );
                    if let Some((path, reason)) = preview.problems.first() {
                        ui.label(format!("{} · {reason}", path.display()));
                    }
                }
                write = ui
                    .add_enabled(
                        !preview.targets.is_empty()
                            && self.allowed_storage(preview.recipe.storage)
                            && (!preview.removals || self.enabled(Feature::MetadataRemoval))
                            && (group_removal
                                || keyword_available(
                                    preview.recipe.keyword_mode(),
                                    self.enabled(Feature::MetadataKeywordAppend),
                                    self.enabled(Feature::MetadataKeywordMerge),
                                )),
                        egui::Button::new(if group_removal {
                            "選んだ情報を削除"
                        } else if matches!(
                            preview.recipe.storage,
                            Storage::FolderDescription | Storage::JpegComment
                        ) {
                            "コメントを書き込む"
                        } else {
                            "タグを書き込む"
                        }),
                    )
                    .clicked();
            });
        if write {
            if let Some(preview) = self.tag_editor.preview.take() {
                self.write_metadata(preview, ctx);
            }
        } else if !open {
            self.tag_editor.preview = None;
        }
    }

    fn write_metadata(&mut self, preview: Preview, ctx: &Context) {
        let (sender, receiver) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let running = Arc::clone(&cancel);
        self.tag_editor.task = Some((receiver, cancel));
        self.tag_editor.outcome = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let refresh_images = preview.recipe.storage == Storage::RemoveGroups
                && (preview.recipe.groups.exif || preview.recipe.groups.profile);
            let mut outcome = Outcome {
                problems: preview.problems,
                ..Outcome::default()
            };
            let program = (preview.recipe.storage != Storage::FolderDescription)
                .then(metadata_write::program)
                .transpose();
            match program {
                Ok(program) => {
                    for target in preview.targets {
                        if running.load(Ordering::Relaxed) {
                            outcome.stopped = true;
                            break;
                        }
                        let result = if let Some(program) = &program {
                            metadata_write::apply(
                                program,
                                &target,
                                &preview.recipe,
                                preview.removals,
                            )
                        } else {
                            metadata_write::apply_folder_description(
                                &target,
                                &preview.recipe,
                                preview.removals,
                            )
                        };
                        match result {
                            Ok(()) => {
                                outcome.done += target.comment_count().max(1);
                                if refresh_images {
                                    outcome.visual_changes.insert(Arc::from(target.path));
                                }
                            }
                            Err(error) => outcome.problems.push((target.path, error.to_string())),
                        }
                    }
                }
                Err(error) => outcome.error = Some(error.to_string()),
            }
            let _ = sender.send(outcome);
            ctx.request_repaint();
        });
    }

    fn metadata_outcome(&mut self, ctx: &Context) {
        if self.tag_editor.preparing.is_none()
            && self.tag_editor.task.is_none()
            && self.tag_editor.outcome.is_none()
        {
            return;
        }
        let mut open = true;
        egui::Window::new("メタデータ書き込みの結果")
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                if let Some(outcome) = &self.tag_editor.outcome {
                    ui.label(format!(
                        "書き込み {} 件 · 対象外または失敗 {} 件",
                        outcome.done,
                        outcome.problems.len()
                    ));
                    if outcome.stopped {
                        ui.label("残りの書き込みを中止しました");
                    }
                    if let Some(error) = &outcome.error {
                        ui.label(RichText::new(error).color(accent_color()));
                    }
                    egui::ScrollArea::vertical().max_height(190.0).show_rows(
                        ui,
                        32.0,
                        outcome.problems.len(),
                        |ui, rows| {
                            for (path, error) in &outcome.problems[rows] {
                                let message = format!("{} · {error}", path.display());
                                ui.add(egui::Label::new(&message).truncate())
                                    .on_hover_text(message);
                            }
                        },
                    );
                } else if let Some((_, cancel)) = &self.tag_editor.task {
                    ui.spinner();
                    if ui.button("残りを中止").clicked() {
                        cancel.store(true, Ordering::Relaxed);
                    }
                } else {
                    ui.spinner();
                    ui.label("書き込み先を確認中…");
                }
            });
        if !open {
            self.tag_editor.outcome = None;
            self.tag_editor.preparing = None;
        }
    }
}

pub(super) fn group_options(ui: &mut Ui, groups: &mut MetadataGroups) {
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut groups.exif, "EXIF");
        ui.checkbox(&mut groups.iptc, "IPTC");
        ui.checkbox(&mut groups.xmp, "XMP");
        ui.checkbox(&mut groups.profile, "ICCプロファイル");
    });
}

fn keyword_available(mode: KeywordMode, append: bool, merge: bool) -> bool {
    match mode {
        KeywordMode::Replace => true,
        KeywordMode::Append => append,
        KeywordMode::Merge => merge,
    }
}

fn effective_keyword_mode(recipe: &Recipe, append: bool, merge: bool) -> KeywordMode {
    let mode = recipe.keyword_mode();
    if keyword_available(mode, append, merge) {
        mode
    } else {
        KeywordMode::Replace
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        if let Some((_, cancel)) = &self.task {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}
