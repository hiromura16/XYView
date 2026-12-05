use super::*;
use crate::settings::{category_branches, normalize_category};

#[derive(Default)]
pub(super) struct Editor {
    new_open: bool,
    name: String,
    remove: Option<String>,
    notice: Option<String>,
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_album(&mut self, ctx: &Context) {
        if !crate::qa::album()
            || self.probe.is_none()
            || self.active_album.is_some()
            || self.changes.is_some()
            || self.order.len() < 9
        {
            return;
        }
        self.navigation_page = NavigationPage::Albums;
        let name = "旅行/候補".to_owned();
        let paths = self
            .order
            .iter()
            .rev()
            .take(9)
            .map(|&index| self.photos[index].path.to_path_buf())
            .collect();
        self.library.create_album(name.clone());
        self.library.add_to_album(&name, paths);
        self.open_album(name, ctx);
    }

    pub(super) fn open_album(&mut self, name: String, ctx: &Context) {
        if self.enabled(Feature::Albums) && self.library.albums().contains_key(&name) {
            self.remember_target(BrowseTarget::Album(name.clone()));
            self.load_album(name, ctx);
        }
    }

    pub(super) fn album_panel(&mut self, ui: &mut Ui) {
        let mut add = None;
        let mut remove_files = false;
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("新しいアルバム…").clicked() {
                self.album_editor.name.clear();
                self.album_editor.new_open = true;
            }
            ui.add_enabled_ui(
                !self.selected.is_empty() && !self.library.albums().is_empty(),
                |ui| {
                    ui.menu_button("選択を登録", |ui| {
                        for name in self.library.albums().keys() {
                            if ui.button(name).clicked() {
                                add = Some(name.clone());
                                ui.close();
                            }
                        }
                    });
                },
            );
            if self.active_album.is_some()
                && ui
                    .add_enabled(
                        !self.selected.is_empty(),
                        egui::Button::new("アルバムから外す"),
                    )
                    .clicked()
            {
                remove_files = true;
            }
        });
        if let Some(name) = add {
            let paths = self.selected_paths();
            let count = self.library.add_to_album(&name, paths);
            self.album_editor.notice = Some(format!("「{name}」へ {count} 件登録しました"));
            if count > 0 {
                self.marks_changed();
            }
        }
        if remove_files && let Some(name) = self.active_album.clone() {
            let paths = self.selected_paths();
            let count = self.library.remove_from_album(&name, &paths);
            self.album_editor.notice = Some(format!("「{name}」の登録から {count} 件外しました"));
            self.marks_changed();
            self.refresh(ui.ctx());
        }
        if let Some(notice) = &self.album_editor.notice {
            ui.label(RichText::new(notice).color(muted_text()));
        }
        let albums = self.library.albums();
        let hierarchy = self.enabled(Feature::AlbumHierarchy);
        let entries: BTreeSet<_> = if hierarchy {
            albums
                .keys()
                .flat_map(|name| category_branches(name))
                .collect()
        } else {
            albums.keys().map(String::as_str).collect()
        };
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("normal-albums")
            .show(ui, |ui| {
                for path in entries {
                    let label = if hierarchy {
                        path.rsplit('/').next().unwrap_or(path)
                    } else {
                        path
                    };
                    ui.horizontal(|ui| {
                        if hierarchy {
                            let depth = path.bytes().filter(|&byte| byte == b'/').count().min(10);
                            ui.add_space(depth as f32 * 9.0);
                        }
                        if let Some(paths) = albums.get(path) {
                            let active = self.active_album.as_deref() == Some(path);
                            let response = ui.add(
                                egui::Button::new(format!("{label} ({})", paths.len()))
                                    .truncate()
                                    .selected(active),
                            );
                            if response.clicked() && !active {
                                open = Some(path.to_owned());
                            }
                            response.on_hover_text(path).context_menu(|ui| {
                                if ui.button("アルバムを削除…").clicked() {
                                    self.album_editor.remove = Some(path.to_owned());
                                    ui.close();
                                }
                            });
                        } else {
                            ui.label(RichText::new(label).strong());
                        }
                    });
                }
            });
        if let Some(name) = open {
            self.open_album(name, ui.ctx());
        }
    }

    pub(super) fn album_editor_ui(&mut self, ctx: &Context) {
        if !self.enabled(Feature::Albums) {
            return;
        }
        if self.album_editor.new_open {
            let mut open = true;
            let mut create = None;
            let hierarchy = self.enabled(Feature::AlbumHierarchy);
            egui::Window::new("新しいアルバム")
                .open(&mut open)
                .collapsible(false)
                .show(ctx, |ui| {
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.album_editor.name)
                            .hint_text(if hierarchy {
                                "アルバム名、または案件 / アルバム名"
                            } else {
                                "アルバム名"
                            })
                            .char_limit(160),
                    );
                    self.keyboard_editing |= response.has_focus();
                    let name = normalize_category(&self.album_editor.name);
                    let available = !name.is_empty()
                        && (hierarchy || !name.contains('/'))
                        && !self.library.albums().contains_key(&name);
                    if ui
                        .add_enabled(available, egui::Button::new("アルバムを作成"))
                        .clicked()
                    {
                        create = Some(name);
                    }
                });
            self.album_editor.new_open = open && create.is_none();
            if let Some(name) = create {
                self.library.create_album(name.clone());
                self.marks_changed();
                self.album_editor.notice = Some(format!("「{name}」を作成しました"));
            }
        }
        if let Some(name) = self.album_editor.remove.clone() {
            let mut open = true;
            let mut remove = false;
            egui::Window::new("アルバムを削除")
                .open(&mut open)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(format!("「{name}」のアルバム登録を削除します。"));
                    remove = ui.button("アルバムの登録を削除").clicked();
                });
            if remove {
                self.library.remove_album(&name);
                self.marks_changed();
                if self.active_album.as_deref() == Some(name.as_str()) {
                    self.refresh(ctx);
                }
            }
            if !open || remove {
                self.album_editor.remove = None;
            }
        }
    }
}
