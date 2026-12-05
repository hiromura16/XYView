use super::*;
use crate::controls::{ExternalCommand, ToolbarItem};
use crate::settings::CONTROL_SETTINGS;
use crate::shortcuts::Action;
use icons::Icon;

const BUTTON: Vec2 = vec2(31.0, 28.0);
const COMMANDS: &[(Action, Icon, Option<Feature>)] = &[
    (Action::OpenFolder, Icon::Folder, None),
    (Action::Refresh, Icon::Refresh, Some(Feature::Refresh)),
    (Action::Favorite, Icon::Favorite, Some(Feature::Favorites)),
    (
        Action::Advanced,
        Icon::Search,
        Some(Feature::AdvancedSearch),
    ),
    (Action::Play, Icon::Play, Some(Feature::Slideshow)),
    (Action::Grid, Icon::Grid, Some(Feature::Thumbnails)),
    (Action::Details, Icon::Details, Some(Feature::Details)),
    (
        Action::ThumbnailDetails,
        Icon::ThumbnailDetails,
        Some(Feature::ThumbnailDetails),
    ),
    (Action::PreviewPane, Icon::Photo, None),
    (Action::InfoPane, Icon::Catalog, None),
    (Action::FolderTree, Icon::Columns, None),
    (Action::Compare, Icon::Album, Some(Feature::Compare)),
];

#[derive(Default)]
pub(super) struct Editor {
    external: Option<(Option<usize>, ExternalCommand)>,
    preset: Option<(Option<String>, String, String)>,
    launch: Option<std::sync::mpsc::Receiver<std::io::Result<()>>>,
    pub(super) format_suspended: bool,
}

pub(super) fn active_extensions(settings: &Settings) -> Vec<String> {
    if settings.enabled(Feature::FormatPresets)
        && let Some((_, extensions)) = settings.controls.format()
    {
        return extensions.iter().cloned().collect();
    }
    Vec::new()
}

impl Browser {
    pub(super) fn open_control_preferences(&mut self) {
        self.settings_category = CONTROL_SETTINGS;
        self.settings_query.clear();
        self.settings_open = true;
    }

    pub(super) fn apply_format_preset(&mut self) {
        if self.custom_controls.format_suspended {
            return;
        }
        let extensions = active_extensions(&self.settings);
        if extensions == self.format_extensions {
            return;
        }
        self.format_extensions = extensions;
        self.sort_and_filter();
        if !self.selected.is_empty() {
            let mut selection = std::mem::take(&mut self.selected);
            selection.retain(|&index| self.matches(index));
            self.selected = selection;
        }
        self.prioritize_view();
    }

    pub(super) fn format_filter_menu(&mut self, ui: &mut Ui) {
        if !self.enabled(Feature::FormatPresets) {
            return;
        }
        let current = self.settings.controls.format().map(|(name, _)| name);
        let caption = current.map_or_else(
            || "ファイル形式".to_owned(),
            |name| format!("ファイル形式  ·  {name}"),
        );
        let mut chosen = None;
        let mut manage = false;
        ui.menu_button(caption, |ui| {
            if ui
                .selectable_label(current.is_none(), "すべての形式")
                .clicked()
            {
                chosen = Some(None);
                ui.close();
            }
            for name in self.settings.controls.format_presets.keys() {
                if ui
                    .selectable_label(current == Some(name.as_str()), name)
                    .clicked()
                {
                    chosen = Some(Some(name.clone()));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("プリセットを編集…").clicked() {
                manage = true;
                ui.close();
            }
        });
        if manage {
            self.open_control_preferences();
        }
        if let Some(chosen) = chosen {
            self.settings.controls.active_format = chosen;
            self.apply_format_preset();
            self.persist();
            ui.ctx().request_repaint();
        }
    }

    fn toolbar_entry<'a>(&self, item: &'a ToolbarItem) -> Option<(Icon, &'a str, bool)> {
        match item {
            ToolbarItem::Builtin(action) => {
                let &(_, icon, feature) = COMMANDS
                    .iter()
                    .find(|(candidate, _, _)| candidate == action)?;
                let active = feature.is_none_or(|feature| self.enabled(feature));
                let available = match action {
                    Action::Favorite => self.folder.is_some(),
                    Action::Compare => self.selected.len() >= 2,
                    _ => true,
                };
                Some((icon, action.label(), active && available))
            }
            ToolbarItem::External(command) if self.enabled(Feature::ExternalCommands) => Some((
                Icon::External,
                command.name.as_str(),
                self.custom_controls.launch.is_none(),
            )),
            ToolbarItem::External(_) => None,
        }
    }

    pub(super) fn custom_toolbar(&mut self, ui: &mut Ui) {
        if let Some(result) = self
            .custom_controls
            .launch
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            self.custom_controls.launch = None;
            if let Err(error) = result {
                self.problem = Some(format!("外部コマンドを起動できませんでした ({error})"));
            }
        }
        let toolbar = &self.settings.controls.toolbar;
        if toolbar.is_empty() || !self.enabled(Feature::CustomToolbar) {
            return;
        }
        let mut entries = toolbar
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                self.toolbar_entry(item)
                    .map(|(icon, label, active)| (index, icon, label, active))
            })
            .peekable();
        if entries.peek().is_none() {
            return;
        }
        let mut invoke = None;
        egui::Frame::new()
            .fill(chrome_fill())
            .inner_margin(egui::Margin::symmetric(12, 2))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let capacity =
                        ((ui.available_width() + 3.0) / (BUTTON.x + 3.0)).floor() as usize;
                    for (index, icon, label, active) in
                        entries.by_ref().take(capacity.saturating_sub(1))
                    {
                        if ui
                            .push_id(index, |ui| {
                                icon.button(ui, label, BUTTON, active, false).clicked()
                            })
                            .inner
                        {
                            invoke = Some(index);
                        }
                    }
                    if let Some((index, icon, label, active)) = entries.next() {
                        if entries.peek().is_some() {
                            let more =
                                Icon::More.button(ui, "その他のコマンド", BUTTON, true, false);
                            egui::Popup::menu(&more).show(|ui| {
                                for (index, _, label, active) in
                                    std::iter::once((index, icon, label, active)).chain(entries)
                                {
                                    if ui.add_enabled(active, egui::Button::new(label)).clicked() {
                                        invoke = Some(index);
                                        ui.close();
                                    }
                                }
                            });
                        } else if icon.button(ui, label, BUTTON, active, false).clicked() {
                            invoke = Some(index);
                        }
                    }
                });
            });
        if let Some(index) = invoke {
            match toolbar[index].clone() {
                ToolbarItem::Builtin(action) => self.run_shortcut(action, ui.ctx()),
                ToolbarItem::External(command) => self.launch_toolbar_command(command, ui.ctx()),
            }
        }
    }

    fn launch_toolbar_command(&mut self, command: ExternalCommand, ctx: &Context) {
        let file = self
            .preview
            .filter(|index| self.selected.contains(index))
            .or_else(|| self.selected.first().copied())
            .filter(|index| self.order.contains(index))
            .and_then(|index| self.photos.get(index));
        let mut command = match command.command(
            file.map(|photo| photo.path.as_ref()),
            self.folder.as_deref(),
        ) {
            Ok(command) => command,
            Err(message) => {
                self.problem = Some(message.to_owned());
                return;
            }
        };
        let (send, receive) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        match std::thread::Builder::new()
            .name("xyview-external".into())
            .spawn(move || {
                let child = command.spawn();
                let result = child
                    .as_ref()
                    .map(|_| ())
                    .map_err(|error| std::io::Error::new(error.kind(), error.to_string()));
                let _ = send.send(result);
                ctx.request_repaint();
                #[cfg(not(windows))]
                if let Ok(mut child) = child {
                    let _ = child.wait();
                }
            }) {
            Ok(_) => self.custom_controls.launch = Some(receive),
            Err(error) => {
                self.problem = Some(format!("外部コマンドを起動できませんでした ({error})"))
            }
        }
    }

    pub(super) fn control_preferences(&mut self, ui: &mut Ui) {
        if self.enabled(Feature::CustomToolbar) {
            egui::CollapsingHeader::new("ツールバーに並べるコマンド")
                .default_open(true)
                .show(ui, |ui| self.toolbar_preferences(ui));
        }
        if self.enabled(Feature::CustomContextMenu) {
            egui::CollapsingHeader::new("右クリック項目の表示と順番")
                .show(ui, |ui| self.context_preferences(ui));
        }
        if self.enabled(Feature::FormatPresets) {
            egui::CollapsingHeader::new("ファイル形式のプリセット")
                .show(ui, |ui| self.format_preferences(ui));
        }
    }

    fn toolbar_preferences(&mut self, ui: &mut Ui) {
        let external_enabled = self.settings.enabled(Feature::ExternalCommands);
        let toolbar = &mut self.settings.controls.toolbar;
        let mut reorder = None;
        let mut remove = None;
        let mut changed = false;
        for (index, item) in toolbar.iter().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal(|ui| {
                    reorder = move_buttons(ui, index, toolbar.len()).or(reorder);
                    if ui
                        .small_button("×")
                        .on_hover_text("ツールバーから外す")
                        .clicked()
                    {
                        remove = Some(index);
                    }
                    match item {
                        ToolbarItem::Builtin(action) => {
                            ui.label(action.label());
                        }
                        ToolbarItem::External(command) => {
                            if ui
                                .add_enabled(external_enabled, egui::Button::new("編集"))
                                .clicked()
                            {
                                self.custom_controls.external =
                                    Some((Some(index), command.clone()));
                            }
                            ui.label(&command.name)
                                .on_hover_text(command.executable.display().to_string());
                        }
                    }
                });
            });
        }
        if let Some((from, to)) = reorder {
            toolbar.swap(from, to);
            self.custom_controls.external = None;
            changed = true;
        }
        if let Some(index) = remove {
            toolbar.remove(index);
            self.custom_controls.external = None;
            changed = true;
        }
        ui.horizontal_wrapped(|ui| {
            ui.menu_button("コマンドを追加", |ui| {
                for &(action, _, _) in COMMANDS {
                    let item = ToolbarItem::Builtin(action);
                    if ui
                        .add_enabled(!toolbar.contains(&item), egui::Button::new(action.label()))
                        .clicked()
                    {
                        toolbar.push(item);
                        changed = true;
                        ui.close();
                    }
                }
            });
            if external_enabled && ui.button("外部コマンドを登録…").clicked() {
                self.custom_controls.external = Some((None, ExternalCommand::default()));
            }
        });
        if external_enabled && let Some((index, draft)) = &mut self.custom_controls.external {
            ui.separator();
            ui.label("外部コマンドの表示名");
            self.keyboard_editing |= ui.text_edit_singleline(&mut draft.name).has_focus();
            if ui.button("実行ファイルを選ぶ…").clicked() {
                let mut picker =
                    rfd::FileDialog::new().set_title("ツールバーから起動するプログラム");
                if cfg!(windows) {
                    picker = picker.add_filter("Windows 実行ファイル", &["exe"]);
                }
                if let Some(path) = picker.pick_file() {
                    draft.executable = path;
                }
            }
            let executable = draft.executable.display().to_string();
            ui.label(executable);
            ui.label("引数は1行に1個。{file} は選択ファイル、{folder} は現在のフォルダです。");
            self.keyboard_editing |= ui
                .add(egui::TextEdit::multiline(&mut draft.arguments).desired_rows(3))
                .has_focus();
            let valid = !draft.name.trim().is_empty()
                && draft.executable.is_absolute()
                && (!cfg!(windows)
                    || draft
                        .executable
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")));
            let (save, close) = editor_buttons(ui, valid);
            if save {
                draft.name = draft.name.trim().to_owned();
                let item = ToolbarItem::External(draft.clone());
                if let Some(index) = *index {
                    toolbar[index] = item;
                } else {
                    toolbar.push(item);
                }
                changed = true;
            }
            if save || close {
                self.custom_controls.external = None;
            }
        }
        if changed {
            self.persist();
        }
    }

    fn context_preferences(&mut self, ui: &mut Ui) {
        let controls = &mut self.settings.controls;
        let mut order = controls.context_order();
        let mut reorder = None;
        let mut changed = false;
        for (index, &item) in order.iter().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal(|ui| {
                    reorder = move_buttons(ui, index, order.len()).or(reorder);
                    let mut visible = !controls.context_hidden.contains(&item);
                    if ui.checkbox(&mut visible, item.label()).changed() {
                        if visible {
                            controls.context_hidden.retain(|hidden| *hidden != item);
                        } else {
                            controls.context_hidden.push(item);
                        }
                        changed = true;
                    }
                });
            });
        }
        if let Some((from, to)) = reorder {
            order.swap(from, to);
            controls.context_order = order.into();
            changed = true;
        }
        if ui.button("右クリックメニューを標準に戻す").clicked() {
            controls.context_order.clear();
            controls.context_hidden.clear();
            changed = true;
        }
        if changed {
            self.persist();
        }
    }

    fn format_preferences(&mut self, ui: &mut Ui) {
        let controls = &mut self.settings.controls;
        let mut changed = false;
        let mut remove = None;
        for (name, extensions) in &controls.format_presets {
            ui.push_id(name, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("編集").clicked() {
                        self.custom_controls.preset = Some((
                            Some(name.clone()),
                            name.clone(),
                            extensions
                                .iter()
                                .map(String::as_str)
                                .collect::<Vec<_>>()
                                .join(", "),
                        ));
                    }
                    if ui
                        .small_button("×")
                        .on_hover_text("このプリセットを削除")
                        .clicked()
                    {
                        remove = Some(name.clone());
                    }
                    ui.label(name);
                });
            });
        }
        if let Some(name) = remove {
            controls.format_presets.remove(&name);
            if controls.active_format.as_ref() == Some(&name) {
                controls.active_format = None;
            }
            self.custom_controls.preset = None;
            changed = true;
        }
        if ui.button("形式の組み合わせを追加…").clicked() {
            self.custom_controls.preset = Some((None, String::new(), String::new()));
        }
        if let Some((original, name, extensions)) = &mut self.custom_controls.preset {
            self.keyboard_editing |= ui
                .add(egui::TextEdit::singleline(name).hint_text("名前の例  RAWとJPEG"))
                .has_focus();
            self.keyboard_editing |= ui
                .add(
                    egui::TextEdit::singleline(extensions)
                        .hint_text("拡張子の例  arw, cr3, jpg, jpeg"),
                )
                .has_focus();
            let title = name.trim();
            let duplicate =
                original.as_deref() != Some(title) && controls.format_presets.contains_key(title);
            let formats = crate::catalog::related_extensions(extensions);
            if duplicate {
                ui.label("同じ名前のプリセットがあります。");
            }
            let (save, close) =
                editor_buttons(ui, !title.is_empty() && !formats.is_empty() && !duplicate);
            if save {
                if let Some(original) = original {
                    controls.format_presets.remove(original);
                    if controls.active_format.as_ref() == Some(original) {
                        controls.active_format = Some(title.to_owned());
                    }
                }
                controls.format_presets.insert(title.to_owned(), formats);
                changed = true;
            }
            if save || close {
                self.custom_controls.preset = None;
            }
        }
        if changed {
            self.apply_format_preset();
            self.persist();
        }
    }
}

fn move_buttons(ui: &mut Ui, index: usize, len: usize) -> Option<(usize, usize)> {
    if ui
        .add_enabled(index > 0, egui::Button::new("↑").small())
        .on_hover_text("上へ移動")
        .clicked()
    {
        return Some((index, index - 1));
    }
    if ui
        .add_enabled(index + 1 < len, egui::Button::new("↓").small())
        .on_hover_text("下へ移動")
        .clicked()
    {
        return Some((index, index + 1));
    }
    None
}

fn editor_buttons(ui: &mut Ui, valid: bool) -> (bool, bool) {
    ui.horizontal(|ui| {
        let save = ui.add_enabled(valid, egui::Button::new("保存")).clicked();
        let close = ui.button("キャンセル").clicked();
        (save, close)
    })
    .inner
}
