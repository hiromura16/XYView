use super::*;
use crate::batch_rename::Recipe;
use crate::media_import::{Folders, Import};

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    source: Option<PathBuf>,
    destination: Option<PathBuf>,
    recursive: bool,
    related: bool,
    folders: Folders,
    rename: bool,
    names: Recipe,
    preset: Option<String>,
}

impl Browser {
    pub(super) fn open_media_import(&mut self) {
        if self.media_import.source.is_none() {
            self.media_import.source = self.folder.clone();
            self.media_import.recursive = true;
            self.media_import.related = true;
        }
        self.media_import.open = true;
    }

    pub(super) fn media_import_ui(&mut self, ctx: &Context) {
        if !self.media_import.open || !self.enabled(Feature::MediaImport) {
            return;
        }
        let folders = self.enabled(Feature::ImportFolders);
        let names = self.enabled(Feature::ImportNames);
        let metadata = self.enabled(Feature::ImportMetadata);
        let related = self.enabled(Feature::RelatedFiles);
        let raw = self.enabled(Feature::RawFiles);
        let hidden = self.enabled(Feature::HiddenEntries);
        let ready = self.file_action_ready();
        let mut open = true;
        let mut review = false;
        let mut help = false;
        let presets = &self.settings.metadata_presets;
        let panel = &mut self.media_import;
        egui::Window::new("写真を取り込む")
            .open(&mut open)
            .default_width(500.0)
            .show(ctx, |ui| {
                folder_picker(ui, "取り込み元を選ぶ…", &mut panel.source);
                folder_picker(ui, "保存先を選ぶ…", &mut panel.destination);
                ui.checkbox(&mut panel.recursive, "サブフォルダも探す");
                if related {
                    ui.checkbox(&mut panel.related, "XMPなどの関連ファイルもコピーする");
                }
                if folders {
                    egui::ComboBox::from_label("フォルダ構成")
                        .selected_text(folder_label(panel.folders))
                        .show_ui(ui, |ui| {
                            for mode in [Folders::Flat, Folders::Original, Folders::Date] {
                                ui.selectable_value(&mut panel.folders, mode, folder_label(mode));
                            }
                        });
                }
                if names {
                    ui.checkbox(&mut panel.rename, "名前を付ける");
                    if panel.rename {
                        let input = ui.text_edit_singleline(&mut panel.names.template);
                        self.keyboard_editing |= input.has_focus();
                        ui.weak("{name} 元の名前　{n} 連番　{date} 更新日時　{shot} 撮影日時");
                        ui.horizontal(|ui| {
                            ui.label("開始番号");
                            ui.add(egui::DragValue::new(&mut panel.names.first));
                            ui.label("桁数");
                            ui.add(egui::DragValue::new(&mut panel.names.width).range(1..=12));
                        });
                    }
                }
                if metadata {
                    egui::ComboBox::from_label("XMPテンプレート")
                        .selected_text(panel.preset.as_deref().unwrap_or("適用しない"))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut panel.preset, None, "適用しない");
                            for (name, recipe) in presets {
                                if recipe.has_changes(false) {
                                    ui.selectable_value(
                                        &mut panel.preset,
                                        Some(name.clone()),
                                        name,
                                    );
                                }
                            }
                        });
                }
                ui.horizontal(|ui| {
                    review = ui
                        .add_enabled(
                            ready && panel.source.is_some() && panel.destination.is_some(),
                            egui::Button::new("コピー先を確認"),
                        )
                        .clicked();
                    help = ui.button("ヘルプ").clicked();
                });
            });
        panel.open = open && !review;
        if review && let (Some(source), Some(destination)) = (&panel.source, &panel.destination) {
            let metadata = panel.preset.as_ref().filter(|_| metadata).and_then(|name| {
                presets
                    .get(name)
                    .map(|preset| (name.clone(), preset.clone()))
            });
            let import = Import {
                source: source.clone(),
                destination: destination.clone(),
                recursive: panel.recursive,
                raw,
                hidden,
                related: (related && panel.related)
                    .then(|| self.settings.related_extensions.clone()),
                folders: if folders {
                    panel.folders
                } else {
                    Folders::Flat
                },
                names: (names && panel.rename).then(|| panel.names.clone()),
                metadata,
            };
            self.prepare_review(ctx, move || import.prepare());
        }
        if help {
            self.open_help_topic(Feature::MediaImport.label());
        }
    }
}

fn folder_label(folders: Folders) -> &'static str {
    match folders {
        Folders::Flat => "1つのフォルダに集める",
        Folders::Original => "元の階層を保つ",
        Folders::Date => "撮影日で振り分ける",
    }
}

fn folder_picker(ui: &mut Ui, title: &str, folder: &mut Option<PathBuf>) {
    ui.horizontal(|ui| {
        if ui.button(title).clicked() {
            let mut picker = rfd::FileDialog::new().set_title(title);
            if let Some(current) = folder.as_ref() {
                picker = picker.set_directory(current);
            }
            if let Some(chosen) = picker.pick_folder() {
                *folder = Some(chosen);
            }
        }
        if let Some(path) = folder {
            let label = path.display().to_string();
            ui.add(egui::Label::new(label.as_str()).truncate())
                .on_hover_text(label);
        }
    });
}
