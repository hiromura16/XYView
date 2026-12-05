use super::*;
use crate::settings::{category_suffix, normalize_category};
use std::io;

#[derive(Default)]
pub(super) struct Manager {
    open: bool,
    selected: Option<String>,
    input: String,
    confirm_remove: bool,
    outcome: Option<io::Result<String>>,
    set_name: String,
    set_items: BTreeSet<String>,
}

enum Action {
    New(String),
    Rename(String, String),
    Remove(String),
    Import,
    Export,
    SaveSet(String, BTreeSet<String>),
    RemoveSet(String),
}

impl Browser {
    pub(super) fn category_management_button(&mut self, ui: &mut Ui) {
        if (self.enabled(Feature::CategoryManagement)
            || self.enabled(Feature::CategoryExchange)
            || self.enabled(Feature::CategorySets))
            && ui.small_button("カテゴリを管理").clicked()
        {
            let selected = match &self.category_filter {
                Some(CategoryChoice::Named(name)) => Some(name.clone()),
                _ => None,
            };
            self.category_manager.input = selected.clone().unwrap_or_default();
            self.category_manager.selected = selected;
            self.category_manager.confirm_remove = false;
            self.category_manager.open = true;
        }
    }

    pub(super) fn category_manager_ui(&mut self, ctx: &Context) {
        let management = self.enabled(Feature::CategoryManagement);
        let exchange = self.enabled(Feature::CategoryExchange);
        let sets = self.enabled(Feature::CategorySets);
        if !self.category_manager.open
            || !self.category_panel_enabled()
            || !(management || exchange || sets)
        {
            return;
        }
        let mut open = true;
        let mut action = None;
        let manager = &mut self.category_manager;
        egui::Window::new("カテゴリを管理").open(&mut open).default_width(440.0).show(ctx, |ui| {
            if management {
                let before = manager.selected.clone();
                egui::ComboBox::from_label("変更するカテゴリ")
                    .selected_text(manager.selected.as_deref().unwrap_or("新しいカテゴリ"))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut manager.selected, None, "新しいカテゴリ");
                        for path in self.library.category_paths() {
                            ui.selectable_value(&mut manager.selected, Some(path.to_owned()), path);
                        }
                    });
                if manager.selected != before {
                    manager.input = manager.selected.clone().unwrap_or_default();
                    manager.confirm_remove = false;
                }
                let response = ui.add(egui::TextEdit::singleline(&mut manager.input).hint_text("カテゴリ / 子カテゴリ").desired_width(f32::INFINITY));
                self.keyboard_editing |= response.has_focus();
                let target = normalize_category(&manager.input);
                if let Some(current) = &manager.selected {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(!target.is_empty() && current != &target, egui::Button::new("名前・場所を変更")).clicked() {
                            action = Some(Action::Rename(current.clone(), target));
                        }
                        if ui.small_button("カテゴリの削除…").clicked() {
                            manager.confirm_remove = true;
                        }
                    });
                    if manager.confirm_remove {
                        ui.label(format!("「{current}」と配下の分類を、登録されている {} 件のファイルから外します。", self.library.category_count(current)));
                        if ui.button("カテゴリを削除").clicked() {
                            action = Some(Action::Remove(current.clone()));
                            manager.confirm_remove = false;
                        }
                    }
                } else if ui.add_enabled(!target.is_empty(), egui::Button::new("カテゴリを作成")).clicked() {
                    action = Some(Action::New(target));
                }
            }
            if exchange {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("カテゴリ一覧を読み込む…").clicked() {
                        action = Some(Action::Import);
                    }
                    if ui.button("カテゴリ一覧を書き出す…").clicked() {
                        action = Some(Action::Export);
                    }
                });
            }
            if sets {
                ui.collapsing("カテゴリセット", |ui| {
                    if let Some(set_action) = edit_sets(ui, &self.library, manager, &mut self.keyboard_editing) {
                        action = Some(set_action);
                    }
                });
            }
            if let Some(result) = &manager.outcome {
                match result {
                    Ok(message) => { ui.label(message); }
                    Err(error) => { ui.label(RichText::new(error.to_string()).color(accent_color())); }
                }
            }
        });
        self.category_manager.open = open;
        if let Some(action) = action {
            self.apply_category_action(action);
        }
        #[cfg(feature = "qa")]
        if self.category_manager.open
            && crate::qa::category_management()
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "categories.png");
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_category_management(&mut self) {
        if !crate::qa::category_management()
            || self.probe.is_none()
            || self.category_manager.open
            || self.order.is_empty()
        {
            return;
        }
        self.navigation_page = NavigationPage::Categories;
        self.apply_category_action(Action::New("旅行/山".into()));
        self.apply_category_action(Action::Rename("旅行/山".into(), "予定/春の旅行".into()));
        self.category_manager.open = true;
    }

    fn apply_category_action(&mut self, action: Action) {
        let result = match action {
            Action::New(target) => {
                if self.library.define_category(&target) {
                    self.category_manager.selected = Some(target.clone());
                    self.marks_changed();
                    Ok(format!("「{target}」を作成しました"))
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "同じカテゴリが既に登録されています",
                    ))
                }
            }
            Action::Rename(current, target) => self
                .library
                .edit_category(&current, Some(&target))
                .map(|_| {
                    self.update_category_filter(&current, Some(&target));
                    self.category_manager.selected = Some(target.clone());
                    self.category_manager.input.clone_from(&target);
                    self.marks_changed();
                    format!("「{target}」に変更しました")
                }),
            Action::Remove(current) => self.library.edit_category(&current, None).map(|_| {
                self.update_category_filter(&current, None);
                self.category_manager.selected = None;
                self.category_manager.input.clear();
                self.marks_changed();
                format!("「{current}」を削除しました")
            }),
            Action::Import => {
                let picker = rfd::FileDialog::new()
                    .set_title("読み込むカテゴリ一覧を選ぶ")
                    .add_filter("カテゴリ一覧", &["json"]);
                let Some(path) = picker.pick_file() else {
                    return;
                };
                self.library.import_categories(&path).map(|count| {
                    if count > 0 {
                        self.marks_changed();
                    }
                    format!("{count} 件のカテゴリを登録しました")
                })
            }
            Action::Export => {
                let picker = rfd::FileDialog::new()
                    .set_title("カテゴリ一覧を書き出す")
                    .add_filter("カテゴリ一覧", &["json"])
                    .set_file_name("カテゴリ一覧.json");
                let Some(path) = picker.save_file() else {
                    return;
                };
                self.library
                    .export_categories(&path)
                    .map(|_| "カテゴリ一覧を保存しました".to_owned())
            }
            Action::SaveSet(name, items) => {
                self.library.save_category_set(name.clone(), items);
                self.marks_changed();
                Ok(format!("セット「{name}」を保存しました"))
            }
            Action::RemoveSet(name) => {
                self.library.remove_category_set(&name);
                self.category_manager.set_name.clear();
                self.category_manager.set_items.clear();
                self.marks_changed();
                Ok(format!("セット「{name}」を削除しました"))
            }
        };
        self.category_manager.outcome = Some(result);
    }

    fn update_category_filter(&mut self, current: &str, target: Option<&str>) {
        self.category_manager.set_items = std::mem::take(&mut self.category_manager.set_items)
            .into_iter()
            .filter_map(|path| {
                if let Some(suffix) = category_suffix(&path, current) {
                    target.map(|target| format!("{target}{suffix}"))
                } else {
                    Some(path)
                }
            })
            .collect();
        if let Some(CategoryChoice::Named(name)) = &self.category_filter
            && let Some(suffix) = category_suffix(name, current)
        {
            self.category_filter =
                target.map(|target| CategoryChoice::Named(format!("{target}{suffix}")));
            self.sort_and_filter();
        }
    }
}

fn edit_sets(
    ui: &mut Ui,
    library: &Library,
    manager: &mut Manager,
    keyboard_editing: &mut bool,
) -> Option<Action> {
    ui.menu_button("保存済みセットを開く", |ui| {
        if ui.button("新しいセット").clicked() {
            manager.set_name.clear();
            manager.set_items.clear();
            ui.close();
        }
        for (name, categories) in library.category_sets() {
            if ui.button(name).clicked() {
                manager.set_name.clone_from(name);
                manager.set_items.clone_from(categories);
                ui.close();
            }
        }
    });
    let response = ui.add(
        egui::TextEdit::singleline(&mut manager.set_name)
            .hint_text("セット名")
            .char_limit(64),
    );
    *keyboard_editing |= response.has_focus();
    let name = manager.set_name.trim();
    egui::ScrollArea::vertical()
        .id_salt("set-categories")
        .max_height(160.0)
        .show(ui, |ui| {
            for category in library.category_paths() {
                let mut included = manager.set_items.contains(category);
                if ui.checkbox(&mut included, category).changed() {
                    if included {
                        manager.set_items.insert(category.to_owned());
                    } else {
                        manager.set_items.remove(category);
                    }
                }
            }
        });
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                !name.is_empty() && !manager.set_items.is_empty(),
                egui::Button::new("セットを保存"),
            )
            .clicked()
        {
            Some(Action::SaveSet(name.to_owned(), manager.set_items.clone()))
        } else if ui
            .add_enabled(
                library.category_sets().contains_key(name),
                egui::Button::new("このセットを削除"),
            )
            .clicked()
        {
            Some(Action::RemoveSet(name.to_owned()))
        } else {
            None
        }
    })
    .inner
}
