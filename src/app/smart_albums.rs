use super::*;

#[derive(Default)]
pub(super) struct Editor {
    draft: Option<Draft>,
    remove: Option<String>,
}

struct Draft {
    existing: Option<String>,
    name: String,
    rule: SmartRule,
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_smart_album(&mut self, ctx: &Context) {
        if !crate::qa::smart_album()
            || self.probe.is_none()
            || self.smart_album.is_some()
            || self.changes.is_some()
            || self.order.len() < 9
        {
            return;
        }
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let name = "撮影写真の条件".to_owned();
        self.library.save_smart_album(
            None,
            name.clone(),
            SmartRule {
                folder,
                filename: "scene-".into(),
                ..SmartRule::default()
            },
        );
        self.navigation_page = NavigationPage::Albums;
        self.open_smart_album(name, ctx);
    }

    pub(super) fn load_smart_album(&mut self, name: &str, ctx: &Context) {
        let Some(mut rule) = self.library.smart_albums().get(name).cloned() else {
            return;
        };
        rule.filename = rule.filename.trim().to_lowercase();
        self.load_folder_with_rule(
            rule.folder.clone(),
            None,
            Some((name.to_owned(), rule)),
            true,
            ctx,
        );
    }

    fn open_smart_album(&mut self, name: String, ctx: &Context) {
        self.filter.clear();
        self.filter_key.clear();
        self.media_filter = MediaFilter::All;
        self.minimum_stars = 0;
        self.checked_only = false;
        self.color_filter = None;
        self.category_filter = None;
        self.remember_target(BrowseTarget::SmartAlbum(name.clone()));
        self.load_smart_album(&name, ctx);
    }

    pub(super) fn smart_album_panel(&mut self, ui: &mut Ui) {
        ui.strong("スマートアルバム");
        let may_edit = self.enabled(Feature::SmartAlbumEdit);
        let capture =
            self.folder.is_some() && !self.collection_open() && self.smart_album.is_none();
        if ui
            .add_enabled(capture, egui::Button::new("現在の条件を保存…"))
            .clicked()
            && let Some(folder) = self.folder.clone()
        {
            self.smart_editor.draft = Some(Draft {
                existing: None,
                name: String::new(),
                rule: SmartRule {
                    folder,
                    recursive: self.enabled(Feature::Recursive) && self.settings.recursive,
                    filename: self.filter.clone(),
                    search_labels: self.enabled(Feature::LabelQuickSearch),
                    media: self.media_filter,
                    stars: self.minimum_stars,
                    checked: self.checked_only,
                    color: self.color_filter,
                    category: self.category_filter.clone(),
                },
            });
        }
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("smart-albums")
            .max_height(145.0)
            .show(ui, |ui| {
                for (name, rule) in self.library.smart_albums() {
                    let active = self
                        .smart_album
                        .as_ref()
                        .is_some_and(|(current, _)| current == name);
                    let response = ui
                        .add(egui::Button::new(name).truncate().selected(active))
                        .on_hover_text(rule.folder.display().to_string());
                    if response.clicked() && !active {
                        open = Some(name.clone());
                    }
                    if may_edit {
                        response.context_menu(|ui| {
                            if ui.button("条件を編集…").clicked() {
                                self.smart_editor.draft = Some(Draft {
                                    existing: Some(name.clone()),
                                    name: name.clone(),
                                    rule: rule.clone(),
                                });
                                ui.close();
                            }
                            if ui.button("スマートアルバムを削除…").clicked() {
                                self.smart_editor.remove = Some(name.clone());
                                ui.close();
                            }
                        });
                    }
                }
            });
        if let Some(name) = open {
            self.open_smart_album(name, ui.ctx());
        }
        if self.enabled(Feature::Albums) {
            ui.separator();
        }
    }

    pub(super) fn smart_album_editor_ui(&mut self, ctx: &Context) {
        if !self.enabled(Feature::SmartAlbums) {
            return;
        }
        if let Some(mut draft) = self
            .smart_editor
            .draft
            .take()
            .filter(|draft| draft.existing.is_none() || self.enabled(Feature::SmartAlbumEdit))
        {
            let mut open = true;
            let mut save = false;
            let name = if draft.existing.is_some() {
                "スマートアルバムを編集"
            } else {
                "スマートアルバムを保存"
            };
            egui::Window::new(name)
                .open(&mut open)
                .default_width(435.0)
                .show(ctx, |ui| {
                    let title = ui.add(
                        egui::TextEdit::singleline(&mut draft.name)
                            .hint_text("アルバム名")
                            .char_limit(100),
                    );
                    self.keyboard_editing |= title.has_focus();
                    self.smart_rule_controls(ui, &mut draft.rule);
                    let name = draft.name.trim();
                    let conflict = draft.existing.as_deref() != Some(name)
                        && self.library.smart_albums().contains_key(name);
                    if conflict {
                        ui.label(
                            RichText::new("同じ名前のスマートアルバムがあります")
                                .color(accent_color()),
                        );
                    }
                    save = ui
                        .add_enabled(!name.is_empty() && !conflict, egui::Button::new("保存する"))
                        .clicked();
                });
            if save {
                let name = draft.name.trim().to_owned();
                if let Some(previous) = draft.existing.as_deref() {
                    for entry in &mut self.history {
                        if let BrowseTarget::SmartAlbum(current) = entry
                            && current == previous
                        {
                            current.clone_from(&name);
                        }
                    }
                }
                let active = self
                    .smart_album
                    .as_ref()
                    .is_some_and(|(current, _)| draft.existing.as_ref() == Some(current));
                self.library
                    .save_smart_album(draft.existing.as_deref(), name.clone(), draft.rule);
                self.marks_changed();
                if active {
                    self.load_smart_album(&name, ctx);
                }
            } else if open {
                self.smart_editor.draft = Some(draft);
            }
        }
        if self.enabled(Feature::SmartAlbumEdit)
            && let Some(name) = self.smart_editor.remove.clone()
        {
            let mut open = true;
            let mut remove = false;
            egui::Window::new("スマートアルバムを削除")
                .open(&mut open)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(format!("「{name}」の検索条件を削除します。"));
                    remove = ui.button("検索条件を削除").clicked();
                });
            if remove {
                self.library.remove_smart_album(&name);
                self.marks_changed();
                if self
                    .smart_album
                    .as_ref()
                    .is_some_and(|(current, _)| current == &name)
                {
                    self.refresh(ctx);
                }
            }
            if !open || remove {
                self.smart_editor.remove = None;
            }
        }
    }

    fn smart_rule_controls(&mut self, ui: &mut Ui, rule: &mut SmartRule) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("対象フォルダ…").clicked()
                && let Some(folder) = rfd::FileDialog::new()
                    .set_directory(&rule.folder)
                    .pick_folder()
            {
                rule.folder = folder;
            }
            let folder = rule.folder.display().to_string();
            ui.add(egui::Label::new(&folder).truncate())
                .on_hover_text(folder);
        });
        ui.checkbox(&mut rule.recursive, "配下の写真・動画も対象");
        let filename = ui.add(
            egui::TextEdit::singleline(&mut rule.filename).hint_text("ファイル名に含まれる文字"),
        );
        self.keyboard_editing |= filename.has_focus();
        ui.checkbox(&mut rule.search_labels, "色ラベル名・星の表示名も対象");
        egui::ComboBox::from_label("種類")
            .selected_text(rule.media.label())
            .show_ui(ui, |ui| {
                for kind in [MediaFilter::All, MediaFilter::Photos, MediaFilter::Videos] {
                    ui.selectable_value(&mut rule.media, kind, kind.label());
                }
            });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Slider::new(&mut rule.stars, 0..=5).text("星の下限"));
            ui.checkbox(&mut rule.checked, "チェック済み");
        });
        egui::ComboBox::from_label("色ラベル")
            .selected_text(
                rule.color
                    .map_or("すべての色", |color| self.settings.color_name(color)),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut rule.color, None, "すべての色");
                for color in 0..=5 {
                    ui.selectable_value(
                        &mut rule.color,
                        Some(color),
                        self.settings.color_name(color),
                    );
                }
            });
        egui::ComboBox::from_label("カテゴリ")
            .selected_text(
                rule.category
                    .as_ref()
                    .map_or("すべてのカテゴリ", CategoryChoice::label),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut rule.category, None, "すべてのカテゴリ");
                ui.selectable_value(
                    &mut rule.category,
                    Some(CategoryChoice::Uncategorized),
                    "未分類",
                );
                for path in self.library.category_paths() {
                    ui.selectable_value(
                        &mut rule.category,
                        Some(CategoryChoice::Named(path.to_owned())),
                        path,
                    );
                }
            });
    }
}
