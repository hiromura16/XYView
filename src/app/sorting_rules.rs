use super::*;
use crate::sorting_rules::{Job, Kind, Outcome, Report, Rule, Sample};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Selected,
    Visible,
}

struct Edit {
    original: Option<String>,
    name: String,
    rule: Rule,
}

enum Save {
    Rule(Edit),
    Remove(String),
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    scope: Scope,
    include_related: bool,
    selected_rule: Option<String>,
    edit: Option<Edit>,
    report: Option<Report>,
    job: Option<Job>,
    ticket: Option<u64>,
    tested_extensions: Option<String>,
    outcome: Outcome,
    explanation: Option<usize>,
    status: Option<String>,
}

impl Panel {
    fn clear_report(&mut self) {
        self.report = None;
        self.explanation = None;
        self.status = None;
    }
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_sorting_rules(&mut self, ctx: &Context) {
        if !crate::qa::sorting_rules()
            || self.probe.is_none()
            || self.changes.is_some()
            || self.order.is_empty()
        {
            return;
        }
        if !self.sorting_rules.open {
            self.open_sorting_rules();
            self.start_sorting_rules(ctx);
        }
        if let Some(report) = &self.sorting_rules.report
            && let Some(probe) = &mut self.probe
        {
            let conflicts = &report.groups[Outcome::Conflict as usize];
            if !conflicts.is_empty() {
                self.sorting_rules.outcome = Outcome::Conflict;
                self.sorting_rules.explanation = conflicts.first().copied();
            }
            probe.capture_sorting_rules(ctx, report.groups.each_ref().map(Vec::len));
        }
    }

    pub(super) fn open_sorting_rules(&mut self) {
        if !self.sorting_rules.open
            && self.sorting_rules.report.is_none()
            && self.sorting_rules.job.is_none()
        {
            self.sorting_rules.scope = if self.selected.is_empty() {
                Scope::Visible
            } else {
                Scope::Selected
            };
        }
        self.sorting_rules.open = true;
    }

    fn sorting_rule_extensions(&self) -> Option<&str> {
        (self.sorting_rules.include_related && self.enabled(Feature::RelatedFiles))
            .then_some(self.settings.related_extensions.as_str())
    }

    fn start_sorting_rules(&mut self, ctx: &Context) {
        let panel = &self.sorting_rules;
        let rules = &self.settings.sorting_rules;
        let categories = rules
            .values()
            .any(|rule| rule.enabled && !rule.category.is_empty());
        let samples: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|index| panel.scope == Scope::Visible || self.selected.contains(index))
            .filter_map(|index| {
                let photo = &self.photos[index];
                photo
                    .is_visual()
                    .then(|| Sample::new(photo, self.library.marks(&photo.path), categories))
            })
            .collect();
        let extensions = self.sorting_rule_extensions().map(str::to_owned);
        let panel = &mut self.sorting_rules;
        panel.clear_report();
        if samples.is_empty() {
            panel.status = Some("見本にできる画像や動画がありません".to_owned());
            return;
        }
        panel.ticket = Some(self.folder_ticket);
        panel.tested_extensions = extensions.clone();
        match Job::start(samples, rules.clone(), extensions, ctx) {
            Ok(job) => panel.job = Some(job),
            Err(error) => panel.status = Some(format!("試行を開始できません ({error})")),
        }
    }

    pub(super) fn sorting_rules_updates(&mut self, ctx: &Context) {
        let Some(job) = self.sorting_rules.job.as_ref() else {
            return;
        };
        if !self.enabled(Feature::SortingRules) {
            job.cancel();
        }
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(std::io::Error::other("仕分けルールを試せませんでした"))
            }
        };
        let cancelled = job.cancelled();
        let panel = &mut self.sorting_rules;
        panel.job = None;
        if cancelled {
            panel.status = Some("試行を中止しました".to_owned());
        } else {
            match result {
                Ok(report) => {
                    panel.outcome = Outcome::ALL
                        .into_iter()
                        .find(|outcome| !report.groups[*outcome as usize].is_empty())
                        .unwrap_or_default();
                    panel.report = Some(report);
                }
                Err(error) => panel.status = Some(format!("試行を完了できません ({error})")),
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn sorting_rules_ui(&mut self, ctx: &Context) {
        if !self.sorting_rules.open || !self.enabled(Feature::SortingRules) {
            return;
        }
        let can_move = self.enabled(Feature::FileMove)
            && self.file_action_ready()
            && self.archive_view.is_none();
        let can_include = self.enabled(Feature::RelatedFiles);
        let latest = self.sorting_rules.ticket == Some(self.folder_ticket)
            && self.sorting_rule_extensions() == self.sorting_rules.tested_extensions.as_deref();
        let active_rules = self
            .settings
            .sorting_rules
            .values()
            .any(|rule| rule.enabled);
        let mut open = true;
        let mut save = None;
        let mut start = false;
        let mut prepare = false;
        let mut help = false;
        let width = (ctx.content_rect().width() - 34.0).clamp(250.0, 850.0);
        let position = ctx.content_rect().center() - vec2(width * 0.5, 238.0);
        let panel = &mut self.sorting_rules;
        egui::Window::new("仕分けルール")
            .open(&mut open)
            .default_width(width)
            .default_pos(position)
            .max_width(width)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.add_enabled_ui(panel.job.is_none(), |ui| {
                    rule_picker(ui, panel, &self.settings);
                    if let Some(edit) = &mut panel.edit {
                        let decision = edit_rule(
                            ui,
                            edit,
                            &self.settings,
                            &self.library,
                            &mut self.keyboard_editing,
                        );
                        match decision {
                            EditDecision::Save => save = panel.edit.take().map(Save::Rule),
                            EditDecision::Remove => {
                                save = panel
                                    .edit
                                    .take()
                                    .and_then(|edit| edit.original)
                                    .map(Save::Remove)
                            }
                            EditDecision::Cancel => panel.edit = None,
                            EditDecision::Continue => {}
                        }
                    }
                });
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if let Some(job) = &panel.job {
                        ui.spinner();
                        if job.cancelled() {
                            ui.label("中止しています…");
                        } else {
                            ui.label("ルールと移動先を確認中…");
                            if ui.button("中止").clicked() {
                                job.cancel();
                            }
                        }
                    } else {
                        ui.label("見本");
                        let scope = panel.scope;
                        ui.selectable_value(&mut panel.scope, Scope::Selected, "選んだファイル");
                        ui.selectable_value(&mut panel.scope, Scope::Visible, "開いている一覧");
                        if scope != panel.scope {
                            panel.clear_report();
                        }
                        if can_include
                            && ui
                                .checkbox(&mut panel.include_related, "関連ファイルも移動")
                                .changed()
                        {
                            panel.clear_report();
                        }
                        let available = !self.order.is_empty()
                            && match panel.scope {
                                Scope::Visible => self.changes.is_none(),
                                Scope::Selected => !self.selected.is_empty(),
                            };
                        if panel.scope == Scope::Visible && self.changes.is_some() {
                            ui.weak("一覧を読み込み中…");
                        }
                        start = ui
                            .add_enabled(
                                available && active_rules && panel.edit.is_none() && save.is_none(),
                                egui::Button::new("試す"),
                            )
                            .clicked();
                    }
                    help = ui.button("ヘルプ").clicked();
                });
                if let Some(status) = &panel.status {
                    ui.label(RichText::new(status).color(accent_color()));
                }
                if let Some(report) = &panel.report {
                    ui.separator();
                    report_ui(ui, report, &mut panel.outcome, &mut panel.explanation);
                    if !latest {
                        ui.weak(
                            "一覧または関連ファイルの設定が変わりました。もう一度試してください。",
                        );
                    }
                    let count = report.groups[Outcome::Ready as usize].len();
                    prepare = ui
                        .add_enabled(
                            can_move
                                && latest
                                && count > 0
                                && panel.edit.is_none()
                                && save.is_none(),
                            egui::Button::new(format!("移動できる {count} 件を確認…")),
                        )
                        .clicked();
                }
            });
        panel.open = open;
        if !open && let Some(job) = &panel.job {
            job.cancel();
        }
        if let Some(save) = save {
            self.save_sorting_rule(save);
        }
        if start {
            self.start_sorting_rules(ctx);
        }
        if prepare && let Some(report) = self.sorting_rules.report.take() {
            self.sorting_rules.open = false;
            self.prepare_review(ctx, move || report.plan.plan());
        }
        if help {
            self.open_help_topic(Feature::SortingRules.label());
        }
    }

    fn save_sorting_rule(&mut self, save: Save) {
        match save {
            Save::Rule(Edit {
                original,
                name,
                mut rule,
            }) => {
                if let Some(original) = original {
                    self.settings.sorting_rules.remove(&original);
                }
                let name = name.trim().to_owned();
                rule.filename = rule.filename.trim().to_owned();
                rule.category = crate::settings::normalize_category(&rule.category);
                self.settings.sorting_rules.insert(name.clone(), rule);
                self.sorting_rules.selected_rule = Some(name);
            }
            Save::Remove(name) => {
                self.settings.sorting_rules.remove(&name);
                self.sorting_rules.selected_rule = None;
            }
        }
        self.sorting_rules.clear_report();
        self.persist();
    }
}

fn rule_picker(ui: &mut Ui, panel: &mut Panel, settings: &Settings) {
    ui.horizontal_wrapped(|ui| {
        ui.label("保存したルール");
        let rules = &settings.sorting_rules;
        if panel
            .selected_rule
            .as_ref()
            .is_none_or(|name| !rules.contains_key(name))
        {
            panel.selected_rule = rules.keys().next().cloned();
        }
        if let Some(name) = &panel.selected_rule {
            let mut chosen = None;
            egui::ComboBox::from_id_salt("sorting-rule-picker")
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for (candidate, rule) in rules {
                        let text = if rule.enabled {
                            candidate.clone()
                        } else {
                            format!("{candidate}（無効）")
                        };
                        if ui.selectable_label(name == candidate, text).clicked() {
                            chosen = Some(candidate.clone());
                        }
                    }
                });
            if ui.button("編集").clicked()
                && let Some(rule) = rules.get(name)
            {
                panel.edit = Some(Edit {
                    original: Some(name.clone()),
                    name: name.clone(),
                    rule: rule.clone(),
                });
            }
            if let Some(chosen) = chosen {
                panel.selected_rule = Some(chosen);
            }
        }
        if ui.button("ルールを追加…").clicked() {
            panel.edit = Some(Edit {
                original: None,
                name: String::new(),
                rule: Rule::default(),
            });
        }
    });
}

enum EditDecision {
    Continue,
    Save,
    Remove,
    Cancel,
}

fn edit_rule(
    ui: &mut Ui,
    edit: &mut Edit,
    settings: &Settings,
    library: &Library,
    keyboard: &mut bool,
) -> EditDecision {
    let rule = &mut edit.rule;
    ui.weak("指定した条件をすべて満たすファイルが対象です。");
    ui.horizontal_wrapped(|ui| {
        *keyboard |= ui
            .add(egui::TextEdit::singleline(&mut edit.name).hint_text("ルール名"))
            .has_focus();
        ui.checkbox(&mut rule.enabled, "有効");
    });
    ui.horizontal(|ui| {
        if ui.button("移動先を選ぶ…").clicked() {
            let mut dialog = rfd::FileDialog::new().set_title("仕分けルールの移動先");
            if let Some(folder) = &rule.folder {
                dialog = dialog.set_directory(folder);
            }
            if let Some(folder) = dialog.pick_folder() {
                rule.folder = Some(folder);
            }
        }
        let folder = rule.folder.as_deref().map_or_else(
            || "未選択".to_owned(),
            |folder| folder.display().to_string(),
        );
        ui.add(egui::Label::new(&folder).truncate())
            .on_hover_text(&folder);
    });
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("sorting-kind")
            .selected_text(rule.kind.label())
            .show_ui(ui, |ui| {
                for kind in Kind::ALL {
                    ui.selectable_value(&mut rule.kind, kind, kind.label());
                }
            });
        egui::ComboBox::from_id_salt("sorting-stars")
            .selected_text(if rule.stars == 0 {
                "星の指定なし".to_owned()
            } else {
                format!("星 {} 以上", rule.stars)
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut rule.stars, 0, "星の指定なし");
                for stars in 1..=5 {
                    ui.selectable_value(&mut rule.stars, stars, format!("星 {stars} 以上"));
                }
            });
        egui::ComboBox::from_id_salt("sorting-color")
            .selected_text(
                rule.color
                    .map_or("色の指定なし", |color| settings.color_name(color)),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut rule.color, None, "色の指定なし");
                for color in 0..6 {
                    ui.selectable_value(&mut rule.color, Some(color), settings.color_name(color));
                }
            });
        ui.checkbox(&mut rule.checked, "チェック付き");
    });
    ui.horizontal_wrapped(|ui| {
        *keyboard |= ui
            .add(egui::TextEdit::singleline(&mut rule.filename).hint_text("ファイル名に含む文字"))
            .has_focus();
        egui::ComboBox::from_id_salt("sorting-category")
            .selected_text(if rule.category.is_empty() {
                "カテゴリの指定なし"
            } else {
                &rule.category
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut rule.category, String::new(), "カテゴリの指定なし");
                for name in library.category_paths() {
                    ui.selectable_value(&mut rule.category, name.to_owned(), name);
                }
            });
    });
    let title = edit.name.trim();
    let duplicate = settings.sorting_rules.keys().any(|name| {
        Some(name) != edit.original.as_ref() && name.to_lowercase() == title.to_lowercase()
    });
    if duplicate {
        ui.label(RichText::new("同じ名前のルールがあります").color(accent_color()));
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                !title.is_empty()
                    && !duplicate
                    && rule
                        .folder
                        .as_ref()
                        .is_some_and(|folder| folder.is_absolute()),
                egui::Button::new("ルールを保存"),
            )
            .clicked()
        {
            EditDecision::Save
        } else if ui.button("編集を取り消す").clicked() {
            EditDecision::Cancel
        } else if edit.original.is_some()
            && ui
                .button("削除")
                .on_hover_text("保存したルールを削除します")
                .clicked()
        {
            EditDecision::Remove
        } else {
            EditDecision::Continue
        }
    })
    .inner
}

fn report_ui(ui: &mut Ui, report: &Report, outcome: &mut Outcome, explanation: &mut Option<usize>) {
    ui.horizontal_wrapped(|ui| {
        for kind in Outcome::ALL {
            let count = report.groups[kind as usize].len();
            if ui
                .selectable_value(outcome, kind, format!("{} {count}", kind.label()))
                .changed()
            {
                *explanation = None;
            }
        }
    });
    let group = &report.groups[*outcome as usize];
    if group.is_empty() {
        ui.weak("この分類に該当する見本はありません。");
    }
    let height = (ui.ctx().content_rect().height() * 0.25).clamp(95.0, 240.0);
    egui::ScrollArea::vertical()
        .id_salt(("sorting-rules-results", *outcome as usize))
        .max_height(height)
        .min_scrolled_height(height.min(group.len() as f32 * 48.0))
        .auto_shrink([false, true])
        .show_rows(ui, 44.0, group.len(), |ui, rows| {
            for &index in &group[rows] {
                let row = &report.rows[index];
                let path = &row.sample.path;
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let caption = match &row.destination {
                    Some(folder) => format!("{} · {}", folder.display(), row.detail),
                    _ => row.detail.clone(),
                };
                ui.push_id(index, |ui| {
                    ui.set_min_height(44.0);
                    if ui
                        .selectable_label(*explanation == Some(index), RichText::new(name).strong())
                        .on_hover_text(path.display().to_string())
                        .clicked()
                    {
                        *explanation = (*explanation != Some(index)).then_some(index);
                    }
                    ui.add(
                        egui::Label::new(RichText::new(&caption).color(muted_text())).truncate(),
                    )
                    .on_hover_text(&caption);
                });
            }
        });
    if let Some(index) = *explanation {
        ui.separator();
        ui.strong("ルールごとの判定");
        egui::ScrollArea::vertical()
            .id_salt(("sorting-explanation", index))
            .max_height(135.0)
            .show(ui, |ui| {
                for (name, folder, reason) in report.explain(index) {
                    ui.label(RichText::new(name).strong());
                    let route = folder.map_or_else(
                        || reason.clone(),
                        |folder| format!("{reason} · {}", folder.display()),
                    );
                    ui.add(egui::Label::new(&route).truncate())
                        .on_hover_text(&route);
                }
            });
    }
}
