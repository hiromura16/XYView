use super::*;
use crate::batch_rename::{self, LetterCase, Recipe};

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    paths: Vec<PathBuf>,
    recipe: Recipe,
    include_related: bool,
    preset_name: String,
}

impl Browser {
    pub(super) fn open_batch_rename(&mut self, paths: Vec<PathBuf>) {
        self.batch_rename.paths = paths;
        self.batch_rename.include_related = self.enabled(Feature::RelatedFiles);
        self.batch_rename.open = true;
    }

    pub(super) fn batch_rename_ui(&mut self, ctx: &Context) {
        if !self.enabled(Feature::BatchRename) || !self.batch_rename.open {
            return;
        }
        let replace = self.enabled(Feature::BatchRenameReplace);
        let accents = self.enabled(Feature::BatchRenameAccents);
        let presets = self.enabled(Feature::BatchRenamePresets);
        let related = self.enabled(Feature::RelatedFiles);
        let ready = self.file_action_ready();
        let mut open = true;
        let mut preview = false;
        let mut save_preferences = false;
        let mut help = false;
        let panel = &mut self.batch_rename;
        egui::Window::new("一括改名")
            .default_width(465.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "一覧の順に {} 件の名前を変更します",
                    panel.paths.len()
                ));
                ui.horizontal(|ui| {
                    ui.label("名前の書式");
                    self.keyboard_editing |= ui
                        .add(
                            egui::TextEdit::singleline(&mut panel.recipe.template)
                                .desired_width(300.0)
                                .char_limit(255),
                        )
                        .has_focus();
                });
                ui.horizontal_wrapped(|ui| {
                    for (caption, token) in [
                        ("元の名前", "{name}"),
                        ("連番", "{n}"),
                        ("更新日時（UTC）", "{date}"),
                        ("撮影日時", "{shot}"),
                        ("カメラ機種", "{tag:Model}"),
                    ] {
                        if ui.small_button(caption).on_hover_text(token).clicked() {
                            panel.recipe.template.push_str(token);
                        }
                    }
                });
                if panel.recipe.template.contains("{n}") {
                    ui.horizontal(|ui| {
                        ui.label("連番の最初の値");
                        ui.add(
                            egui::DragValue::new(&mut panel.recipe.first).range(0..=1_000_000_000),
                        );
                        ui.label("最小桁数");
                        ui.add(egui::DragValue::new(&mut panel.recipe.width).range(1..=12));
                    });
                }
                if replace {
                    ui.horizontal(|ui| {
                        for (text, hint) in [
                            (&mut panel.recipe.find, "検索する文字"),
                            (&mut panel.recipe.replace, "置き換える文字"),
                        ] {
                            self.keyboard_editing |= ui
                                .add(
                                    egui::TextEdit::singleline(text)
                                        .desired_width(140.0)
                                        .hint_text(hint)
                                        .char_limit(255),
                                )
                                .has_focus();
                        }
                    });
                    ui.horizontal(|ui| {
                        for (value, label) in [
                            (LetterCase::Keep, "大文字・小文字を保つ"),
                            (LetterCase::Lower, "小文字"),
                            (LetterCase::Upper, "大文字"),
                        ] {
                            ui.selectable_value(&mut panel.recipe.letter_case, value, label);
                        }
                    });
                }
                if accents {
                    ui.checkbox(
                        &mut panel.recipe.strip_accents,
                        "ラテン文字のアクセント記号を取り除く",
                    );
                }
                if related {
                    ui.checkbox(&mut panel.include_related, "関連ファイルも対象にする");
                }
                if presets {
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.menu_button("プリセット", |ui| {
                            if self.settings.rename_presets.is_empty() {
                                ui.label("保存したプリセットはありません");
                            }
                            for (name, recipe) in &self.settings.rename_presets {
                                if ui.button(name).clicked() {
                                    panel.recipe = recipe.clone();
                                    panel.preset_name.clone_from(name);
                                    ui.close();
                                }
                            }
                        });
                        self.keyboard_editing |= ui
                            .add(
                                egui::TextEdit::singleline(&mut panel.preset_name)
                                    .hint_text("プリセット名")
                                    .desired_width(135.0)
                                    .char_limit(64),
                            )
                            .has_focus();
                        let name = panel.preset_name.trim();
                        if ui
                            .add_enabled(!name.is_empty(), egui::Button::new("保存"))
                            .clicked()
                        {
                            self.settings
                                .rename_presets
                                .insert(name.to_owned(), panel.recipe.clone());
                            save_preferences = true;
                        }
                        if ui
                            .add_enabled(
                                self.settings.rename_presets.contains_key(name),
                                egui::Button::new("削除"),
                            )
                            .clicked()
                        {
                            self.settings.rename_presets.remove(name);
                            save_preferences = true;
                        }
                    });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    preview = ui
                        .add_enabled(
                            ready && !panel.recipe.template.trim().is_empty(),
                            egui::Button::new("変更前後を確認"),
                        )
                        .clicked();
                    help = ui.small_button("ヘルプ").clicked();
                });
            });
        panel.open = open && !preview;
        if preview {
            let mut recipe = panel.recipe.clone();
            if !replace {
                recipe.find.clear();
                recipe.letter_case = LetterCase::Keep;
            }
            if !accents {
                recipe.strip_accents = false;
            }
            let paths = std::mem::take(&mut panel.paths);
            let extensions = (related && panel.include_related)
                .then(|| self.settings.related_extensions.clone());
            let sidecars = self.enabled(Feature::SidecarInfo);
            self.prepare_review(ctx, move || {
                batch_rename::prepare(&recipe, paths, extensions.as_deref(), sidecars)
            });
        }
        if save_preferences {
            self.persist();
        }
        if help {
            self.open_help_topic(Feature::BatchRename.label());
        }
    }
}
