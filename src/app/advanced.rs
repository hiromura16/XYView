use super::*;
use crate::advanced_search::{
    Condition, Field, Group, Logic, Operator, Options, Preset, Progress, Scope, Search, Source,
};

#[derive(Default)]
pub(super) struct Panel {
    pub(super) open: bool,
    pub(super) filter: Option<BTreeSet<PathBuf>>,
    preset: Preset,
    title: String,
    folder: Option<PathBuf>,
    task: Option<Search>,
    progress: Progress,
    hits: Vec<Arc<Path>>,
    ticket: Option<u64>,
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_advanced_search(&mut self, ctx: &Context) {
        if !crate::qa::advanced()
            || self.probe.is_none()
            || self.changes.is_some()
            || self.order.len() < 2
            || self.advanced.open
        {
            return;
        }
        self.advanced.open = true;
        self.advanced.preset.query.groups[0].conditions[0] = Condition {
            field: Field::Iptc,
            operator: Operator::Contains,
            tag: "Keywords".into(),
            value: "mountains".into(),
        };
        self.start_advanced(ctx);
    }

    pub(super) fn advanced_updates(&mut self, ctx: &Context) {
        if !self.enabled(Feature::AdvancedSearch) {
            self.advanced.task = None;
            if self.advanced.filter.take().is_some() {
                self.sort_and_filter();
            }
            return;
        }
        let Some(task) = &self.advanced.task else {
            return;
        };
        for _ in 0..4 {
            match task.events.try_recv() {
                Ok(mut event) => {
                    self.advanced.hits.append(&mut event.matched);
                    let finished = event.finished;
                    self.advanced.progress = event;
                    ctx.request_repaint();
                    if finished {
                        self.advanced.task = None;
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.advanced.task = None;
                    break;
                }
            }
        }
    }

    fn advanced_source(&self) -> Option<Source> {
        let scope = if self.enabled(Feature::SearchScopes) {
            self.advanced.preset.scope
        } else {
            Scope::Visible
        };
        match scope {
            Scope::Visible => Some(Source::Files(
                self.order
                    .iter()
                    .map(|&index| Arc::clone(&self.photos[index].path))
                    .collect(),
            )),
            Scope::Folder | Scope::Descendants => self
                .advanced
                .folder
                .clone()
                .or_else(|| self.folder.clone())
                .map(|folder| Source::Folder(folder, scope == Scope::Descendants)),
            Scope::Catalog
                if self.enabled(Feature::CatalogFolders) && self.library.catalog.has_sources() =>
            {
                let mut registry = self.library.catalog.clone();
                if !self.enabled(Feature::CatalogExclusions) {
                    registry.excluded.clear();
                }
                Some(Source::Catalog(registry))
            }
            Scope::Catalog => None,
        }
    }

    fn start_advanced(&mut self, ctx: &Context) {
        if self.advanced.filter.take().is_some() {
            self.sort_and_filter();
        }
        let Some(source) = self.advanced_source() else {
            return;
        };
        self.advanced.hits.clear();
        self.advanced.progress = Progress::default();
        let visible = matches!(&source, Source::Files(_));
        self.advanced.ticket = visible.then_some(self.folder_ticket);
        self.advanced.task = Some(Search::start(
            source,
            self.advanced.preset.query.clone(),
            Options {
                sidecars: self.enabled(Feature::SidecarInfo),
                hidden: self.enabled(Feature::HiddenEntries),
                raw: self.enabled(Feature::RawFiles),
                video: self.enabled(Feature::VideoFiles),
            },
            ctx.clone(),
        ));
    }

    pub(super) fn advanced_ui(&mut self, ctx: &Context) {
        if !self.enabled(Feature::AdvancedSearch) || !self.advanced.open {
            return;
        }
        let mut open = true;
        let mut start = false;
        let mut picked = None;
        let mut toggle = false;
        let metadata = self.enabled(Feature::SearchMetadata);
        let groups = self.enabled(Feature::SearchGroups);
        egui::Window::new("高度検索")
            .open(&mut open)
            .default_width(710.0)
            .show(ctx, |ui| {
                if self.enabled(Feature::SearchScopes) {
                    self.advanced_scope_options(ui);
                }
                if self.enabled(Feature::SearchPresets) {
                    self.advanced_presets(ui);
                }
                egui::ScrollArea::vertical()
                    .max_height(270.0)
                    .id_salt("advanced-query")
                    .show(ui, |ui| {
                        query_editor(
                            ui,
                            &mut self.advanced.preset.query,
                            metadata,
                            groups,
                            &mut self.keyboard_editing,
                        );
                    });
                let query = &self.advanced.preset.query;
                let incompatible = !metadata
                    && query
                        .groups
                        .iter()
                        .any(|group| group.conditions.iter().any(|item| item.field.tags()))
                    || !groups
                        && (query.groups.len() != 1
                            || query.groups[0].exclude
                            || query.groups[0].conditions.len() != 1);
                if incompatible {
                    ui.label(
                        RichText::new(
                            "この条件を使うには機能設定で対応する検索機能をオンにしてください",
                        )
                        .color(accent_color()),
                    );
                }
                let scope = if self.enabled(Feature::SearchScopes) {
                    self.advanced.preset.scope
                } else {
                    Scope::Visible
                };
                let scope_ready = match scope {
                    Scope::Visible => !self.order.is_empty() || self.advanced.filter.is_some(),
                    Scope::Folder | Scope::Descendants => {
                        self.advanced.folder.is_some() || self.folder.is_some()
                    }
                    Scope::Catalog => {
                        self.enabled(Feature::CatalogFolders) && self.library.catalog.has_sources()
                    }
                };
                ui.horizontal_wrapped(|ui| {
                    if self.advanced.task.is_some() {
                        if ui.button("中止").clicked() {
                            self.advanced.task = None;
                        }
                    } else {
                        start = ui
                            .add_enabled(
                                query.valid() && !incompatible && scope_ready,
                                egui::Button::new("検索する"),
                            )
                            .clicked();
                    }
                    let progress = &self.advanced.progress;
                    if progress.checked > 0 || progress.finished {
                        ui.label(format!(
                            "確認 {} 件 · 一致 {} 件",
                            progress.checked,
                            self.advanced.hits.len()
                        ));
                    }
                    if progress.unread > 0 {
                        ui.label(format!("読み取れない項目 {} 件", progress.unread));
                    }
                    if self.advanced.ticket == Some(self.folder_ticket) && progress.finished {
                        toggle = ui
                            .button(if self.advanced.filter.is_some() {
                                "一覧の絞り込みを解除"
                            } else {
                                "一覧を一致結果で絞る"
                            })
                            .clicked();
                    }
                });
                if let Some(error) = &self.advanced.progress.error {
                    ui.label(RichText::new(error).color(accent_color()));
                }
                egui::ScrollArea::vertical()
                    .max_height(250.0)
                    .id_salt("advanced-results")
                    .show_rows(ui, 26.0, self.advanced.hits.len(), |ui, rows| {
                        for path in &self.advanced.hits[rows] {
                            let label = path.display().to_string();
                            if ui
                                .add(egui::Button::new(&label).truncate())
                                .on_hover_text(label)
                                .clicked()
                            {
                                picked = Some(path.to_path_buf());
                            }
                        }
                    });
            });
        self.advanced.open = open;
        if toggle {
            if self.advanced.filter.take().is_none() {
                self.advanced.filter = Some(
                    self.advanced
                        .hits
                        .iter()
                        .map(|path| path.to_path_buf())
                        .collect(),
                );
            }
            self.sort_and_filter();
        }
        if start {
            self.start_advanced(ctx);
        }
        if let Some(path) = picked {
            if let Some(parent) = path.parent().map(Path::to_owned) {
                let file = self.enabled(Feature::Viewer).then_some(FileLaunch {
                    path,
                    minimal: true,
                });
                self.open_location(parent, file, ctx);
            }
        }
        #[cfg(feature = "qa")]
        if crate::qa::advanced()
            && self.advanced.progress.finished
            && self.advanced.progress.checked == 2
            && self.advanced.hits.len() == 1
            && self.advanced.hits[0].ends_with("iptc-test.jpg")
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "advanced.png");
        }
    }

    fn advanced_scope_options(&mut self, ui: &mut Ui) {
        egui::ComboBox::from_label("範囲")
            .selected_text(self.advanced.preset.scope.label())
            .show_ui(ui, |ui| {
                for scope in [
                    Scope::Visible,
                    Scope::Folder,
                    Scope::Descendants,
                    Scope::Catalog,
                ] {
                    ui.selectable_value(&mut self.advanced.preset.scope, scope, scope.label());
                }
            });
        if matches!(
            self.advanced.preset.scope,
            Scope::Folder | Scope::Descendants
        ) {
            ui.horizontal_wrapped(|ui| {
                let folder = self.advanced.folder.as_ref().or(self.folder.as_ref());
                if ui.button("検索するフォルダ…").clicked() {
                    let mut picker = rfd::FileDialog::new();
                    if let Some(folder) = folder {
                        picker = picker.set_directory(folder);
                    }
                    if let Some(folder) = picker.pick_folder() {
                        self.advanced.folder = Some(folder);
                    }
                }
                if let Some(folder) = self.advanced.folder.as_ref().or(self.folder.as_ref()) {
                    ui.add(egui::Label::new(folder.display().to_string()).truncate());
                }
            });
        }
    }

    fn advanced_presets(&mut self, ui: &mut Ui) {
        ui.collapsing("プリセット", |ui| {
            ui.menu_button("保存済みの条件を開く", |ui| {
                for (name, preset) in &self.settings.search_presets {
                    if ui.button(name).clicked() {
                        self.advanced.preset = preset.clone();
                        self.advanced.title.clone_from(name);
                        ui.close();
                    }
                }
            });
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.advanced.title)
                    .hint_text("プリセット名")
                    .char_limit(100),
            );
            self.keyboard_editing |= response.has_focus();
            let title = self.advanced.title.trim().to_owned();
            if ui
                .add_enabled(
                    !title.is_empty() && self.advanced.preset.query.valid(),
                    egui::Button::new("条件を保存"),
                )
                .clicked()
            {
                self.settings
                    .search_presets
                    .insert(title.clone(), self.advanced.preset.clone());
                self.persist();
            }
            if ui
                .add_enabled(
                    self.settings.search_presets.contains_key(&title),
                    egui::Button::new("このプリセットを削除"),
                )
                .clicked()
            {
                self.settings.search_presets.remove(&title);
                self.persist();
            }
        });
    }
}

fn query_editor(
    ui: &mut Ui,
    query: &mut crate::advanced_search::Query,
    metadata: bool,
    groups: bool,
    editing: &mut bool,
) {
    if groups && query.groups.len() > 1 {
        logic_control(ui, "グループ間", &mut query.logic);
    }
    let allow_remove_group = query.groups.len() > 1;
    let mut remove = None;
    for (index, group) in query.groups.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            if groups {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("条件グループ {}", index + 1));
                    if allow_remove_group && ui.small_button("グループを削除").clicked() {
                        remove = Some(index);
                    }
                });
                logic_control(ui, "グループ内", &mut group.logic);
                ui.checkbox(&mut group.exclude, "このグループに一致するものを除外");
            }
            let count = group.conditions.len();
            let mut remove_condition = None;
            let mut move_up = None;
            for (index, condition) in group.conditions.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        egui::ComboBox::from_id_salt("field")
                            .selected_text(condition.field.label())
                            .show_ui(ui, |ui| {
                                for field in Field::ALL
                                    .into_iter()
                                    .filter(|field| metadata || !field.tags())
                                {
                                    ui.selectable_value(&mut condition.field, field, field.label());
                                }
                            });
                        if condition.field.tags() {
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut condition.tag)
                                    .desired_width(115.0)
                                    .hint_text("例 ISO"),
                            );
                            *editing |= response.has_focus();
                        }
                        egui::ComboBox::from_id_salt("operator")
                            .selected_text(condition.operator.label())
                            .show_ui(ui, |ui| {
                                for operator in Operator::ALL {
                                    ui.selectable_value(
                                        &mut condition.operator,
                                        operator,
                                        operator.label(),
                                    );
                                }
                            });
                        if condition.operator.needs_value() {
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut condition.value)
                                    .desired_width(130.0)
                                    .hint_text("検索する値"),
                            );
                            *editing |= response.has_focus();
                        }
                        if groups
                            && index > 0
                            && ui
                                .small_button("↑")
                                .on_hover_text("条件を上に移動")
                                .clicked()
                        {
                            move_up = Some(index);
                        }
                        if groups
                            && count > 1
                            && ui
                                .small_button("×")
                                .on_hover_text("この条件を削除")
                                .clicked()
                        {
                            remove_condition = Some(index);
                        }
                    })
                });
            }
            if let Some(index) = move_up {
                group.conditions.swap(index, index - 1);
            }
            if let Some(index) = remove_condition {
                group.conditions.remove(index);
            }
            if groups && ui.small_button("条件を追加").clicked() {
                group.conditions.push(Condition::default());
            }
        });
        if groups {
            ui.separator();
        }
    }
    if let Some(index) = remove {
        query.groups.remove(index);
    }
    if groups && ui.small_button("グループを追加").clicked() {
        query.groups.push(Group::default());
    }
    if !groups && allow_remove_group && ui.small_button("条件を初期化").clicked() {
        *query = crate::advanced_search::Query::default();
    }
}

fn logic_control(ui: &mut Ui, label: &str, logic: &mut Logic) {
    egui::ComboBox::from_label(label)
        .selected_text(logic.label())
        .show_ui(ui, |ui| {
            for value in [Logic::All, Logic::Any] {
                ui.selectable_value(logic, value, value.label());
            }
        });
}
