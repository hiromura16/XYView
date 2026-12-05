use std::borrow::Cow;
use std::ops::Range;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::detail_columns::{self, COMMON_TAGS, Column, FILE_COLUMNS, MAX_COLUMNS, TagName};

use super::*;

const BATCH_SIZE: usize = 16;
type CellValues = Vec<Option<String>>;
type Batch = Result<Vec<(usize, CellValues)>, String>;

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    tag_input: String,
    heading_input: String,
    preset_name: String,
    revision: u64,
    tags: Vec<TagName>,
    values: HashMap<usize, CellValues>,
    pending: Option<(u64, Receiver<Batch>)>,
    problem: Option<String>,
}

impl Panel {
    pub(super) fn reset_values(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.values.clear();
        self.problem = None;
    }

    pub(super) fn require_tags(&mut self, columns: &[Column]) {
        let tags: Vec<_> = columns
            .iter()
            .filter_map(|column| match column {
                Column::Tag { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        if self.tags != tags {
            self.reset_values();
            self.tags = tags;
        }
    }

    pub(super) fn cell<'a>(&'a self, index: usize, tag: &TagName) -> Cow<'a, str> {
        let Some(values) = self.values.get(&index) else {
            return Cow::Borrowed(if self.problem.is_some() {
                "読込不可"
            } else {
                "…"
            });
        };
        let cell = self
            .tags
            .iter()
            .position(|item| item == tag)
            .and_then(|position| values.get(position))
            .and_then(Option::as_deref);
        Cow::Borrowed(cell.unwrap_or("—"))
    }

    pub(super) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    #[cfg(feature = "qa")]
    pub(super) fn has_value(&self, index: usize, expected: &str) -> bool {
        self.values
            .get(&index)
            .is_some_and(|values| values.iter().flatten().any(|value| value == expected))
    }

    pub(super) fn poll(&mut self) {
        let Some((revision, receiver)) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("撮影情報の読み込みが中断しました".to_owned()),
        };
        if *revision == self.revision {
            match result {
                Ok(values) => self.values.extend(values),
                Err(message) => self.problem = Some(message),
            }
        }
        self.pending = None;
    }

    fn request(&mut self, ctx: &Context, order: &[usize], photos: &[Photo], visible: Range<usize>) {
        if self.tags.is_empty()
            || visible.is_empty()
            || self.pending.is_some()
            || self.problem.is_some()
        {
            return;
        }
        let near_start = visible.start.saturating_sub(8);
        let near_end = (visible.end + 8).min(order.len());
        if self.values.len() > 384 {
            let retained: BTreeSet<_> = order[near_start..near_end].iter().copied().collect();
            self.values.retain(|index, _| retained.contains(index));
        }
        let batch: Vec<_> = visible
            .clone()
            .chain(visible.end..near_end)
            .chain(near_start..visible.start)
            .map(|position| order[position])
            .filter(|index| !self.values.contains_key(index))
            .take(BATCH_SIZE)
            .map(|index| (index, Arc::clone(&photos[index].path)))
            .collect();
        if batch.is_empty() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.pending = Some((self.revision, receiver));
        let tags = self.tags.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let paths: Vec<_> = batch.iter().map(|(_, path)| path.to_path_buf()).collect();
            let cells = crate::metadata::runtime()
                .and_then(|program| detail_columns::read_tags(&program, &paths, &tags))
                .map(|values| {
                    batch
                        .into_iter()
                        .map(|(index, _)| index)
                        .zip(values)
                        .collect()
                })
                .map_err(|error| error.to_string());
            let _ = sender.send(cells);
            ctx.request_repaint();
        });
    }
}

impl Browser {
    pub(super) fn active_detail_columns(&self) -> Vec<Column> {
        let defaults;
        let configured = if self.enabled(Feature::DetailColumns) {
            &self.settings.detail_columns
        } else {
            defaults = detail_columns::default_columns();
            &defaults
        };
        configured
            .iter()
            .filter(|column| match column {
                Column::Tag { .. } => self.enabled(Feature::DetailExifColumns),
                _ => column.feature().is_none_or(|feature| self.enabled(feature)),
            })
            .cloned()
            .collect()
    }

    pub(super) fn request_detail_tags(&mut self, ctx: &Context, visible: Range<usize>) {
        self.detail_columns
            .request(ctx, &self.order, &self.photos, visible);
    }

    pub(super) fn detail_column_editor(&mut self, ctx: &Context) {
        if !self.detail_columns.open || !self.enabled(Feature::DetailColumns) {
            return;
        }
        let mut open = true;
        let mut save = false;
        let width = (ctx.content_rect().width() - 40.0).clamp(240.0, 524.0);
        egui::Window::new("詳細リストの列")
            .open(&mut open)
            .default_width(width)
            .max_width(width)
            .collapsible(false)
            .show(ctx, |ui| {
                if self.enabled(Feature::DetailColumnPresets) {
                    save |= self.detail_column_presets(ui);
                    ui.separator();
                }
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("detail-add-column")
                        .selected_text("列を追加")
                        .show_ui(ui, |ui| {
                            for column in FILE_COLUMNS {
                                save |= self.add_detail_column_option(ui, column.clone());
                            }
                            if self.enabled(Feature::DetailExifColumns) {
                                ui.separator();
                                for &(name, heading) in COMMON_TAGS {
                                    let name = TagName::parse(name).expect("known tag");
                                    save |= self.add_detail_column_option(
                                        ui,
                                        Column::Tag {
                                            name,
                                            heading: heading.to_owned(),
                                        },
                                    );
                                }
                            }
                        });
                    if ui.button("初期の列に戻す").clicked() {
                        self.settings.detail_columns = detail_columns::default_columns();
                        save = true;
                    }
                });
                if self.enabled(Feature::DetailExifColumns) {
                    save |= self.custom_detail_column(ui);
                }
                ui.separator();
                ui.label("列の順番");
                ui.label("ファイル名")
                    .on_hover_text("ファイル名は先頭に表示します");
                let height = (ctx.content_rect().height() * 0.40).clamp(90.0, 330.0);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        save |= self.edit_detail_column_order(ui);
                    });
                if let Some(problem) = self.detail_columns.problem() {
                    ui.label(RichText::new(problem).color(accent_color()));
                    if ui.button("撮影情報を読み直す").clicked() {
                        self.detail_columns.reset_values();
                    }
                }
            });
        self.detail_columns.open = open;
        if save {
            self.persist();
            ctx.request_repaint();
        }
    }

    fn add_detail_column_option(&mut self, ui: &mut Ui, column: Column) -> bool {
        let enabled = self.can_add_detail_column(&column);
        if ui
            .add_enabled(enabled, egui::Button::new(column.label()))
            .clicked()
        {
            self.settings.detail_columns.push(column);
            ui.close();
            true
        } else {
            false
        }
    }

    fn can_add_detail_column(&self, column: &Column) -> bool {
        self.settings.detail_columns.len() < MAX_COLUMNS
            && column.feature().is_none_or(|feature| self.enabled(feature))
            && !self
                .settings
                .detail_columns
                .iter()
                .any(|item| item.same_field(column))
    }

    fn custom_detail_column(&mut self, ui: &mut Ui) -> bool {
        ui.horizontal_wrapped(|ui| {
            let tag = ui.add(
                egui::TextEdit::singleline(&mut self.detail_columns.tag_input)
                    .hint_text("例 XMP-dc:Title")
                    .desired_width(138.0)
                    .char_limit(129),
            );
            let heading = ui.add(
                egui::TextEdit::singleline(&mut self.detail_columns.heading_input)
                    .hint_text("見出し（任意）")
                    .desired_width(120.0)
                    .char_limit(48),
            );
            self.keyboard_editing |= tag.has_focus() || heading.has_focus();
            let input = self.detail_columns.tag_input.trim();
            let heading = self.detail_columns.heading_input.trim();
            let column = TagName::parse(input).map(|name| Column::Tag {
                name,
                heading: if heading.is_empty() {
                    input.rsplit(':').next().unwrap_or(input).to_owned()
                } else {
                    heading.to_owned()
                },
            });
            let available = column
                .as_ref()
                .is_some_and(|column| self.can_add_detail_column(column));
            let add = ui.add_enabled(available, egui::Button::new("タグを追加"));
            let add = if !input.is_empty() && column.is_none() {
                add.on_disabled_hover_text("タグ名、またはグループ名:タグ名を入力します。")
            } else {
                add
            };
            if add.clicked()
                && let Some(column) = column
            {
                self.settings.detail_columns.push(column);
                self.detail_columns.tag_input.clear();
                self.detail_columns.heading_input.clear();
                return true;
            }
            false
        })
        .inner
    }

    fn edit_detail_column_order(&mut self, ui: &mut Ui) -> bool {
        let mut swap = None;
        let mut remove = None;
        let columns = &self.settings.detail_columns;
        for (index, column) in columns.iter().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal(|ui| {
                    use icons::Icon;
                    if Icon::Up
                        .button(ui, "前に移動", vec2(25.0, 25.0), index > 0, false)
                        .clicked()
                    {
                        swap = Some((index, index - 1));
                    }
                    if Icon::Down
                        .button(
                            ui,
                            "後ろに移動",
                            vec2(25.0, 25.0),
                            index + 1 < columns.len(),
                            false,
                        )
                        .clicked()
                    {
                        swap = Some((index, index + 1));
                    }
                    if Icon::Clear
                        .button(ui, "列を外す", vec2(25.0, 25.0), true, false)
                        .clicked()
                    {
                        remove = Some(index);
                    }
                    let label = ui.add(egui::Label::new(column.label()).truncate());
                    if let Column::Tag { name, .. } = column {
                        label.on_hover_text(name.as_str());
                    }
                })
            });
        }
        if let Some((first, second)) = swap {
            self.settings.detail_columns.swap(first, second);
            return true;
        }
        if let Some(index) = remove {
            self.settings.detail_columns.remove(index);
            return true;
        }
        false
    }

    fn detail_column_presets(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("detail-column-presets")
                .selected_text("プリセットを呼び出す")
                .show_ui(ui, |ui| {
                    for (name, columns) in &self.settings.detail_column_presets {
                        if ui.selectable_label(false, name).clicked() {
                            self.detail_columns.preset_name.clone_from(name);
                            self.settings.detail_columns.clone_from(columns);
                            changed = true;
                            ui.close();
                        }
                    }
                });
            let name = ui.add(
                egui::TextEdit::singleline(&mut self.detail_columns.preset_name)
                    .hint_text("プリセット名")
                    .desired_width(124.0)
                    .char_limit(48),
            );
            self.keyboard_editing |= name.has_focus();
            let name = self.detail_columns.preset_name.trim();
            let exists = self.settings.detail_column_presets.contains_key(name);
            if ui
                .add_enabled(
                    !name.is_empty(),
                    egui::Button::new(if exists { "上書き保存" } else { "保存" }),
                )
                .clicked()
            {
                self.settings
                    .detail_column_presets
                    .insert(name.to_owned(), self.settings.detail_columns.clone());
                changed = true;
            }
            if ui
                .add_enabled(exists, egui::Button::new("プリセットを削除"))
                .clicked()
            {
                self.settings.detail_column_presets.remove(name);
                changed = true;
            }
        });
        changed
    }
}
