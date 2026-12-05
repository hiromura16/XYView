use super::*;
use std::collections::BTreeMap;
use std::ops::Range;

pub(super) const GRID_HEADING_HEIGHT: f32 = 35.0;

#[derive(Clone)]
pub(super) struct Section {
    title: String,
    files: Range<usize>,
}

#[derive(Default)]
pub(super) struct Groups {
    sections: Vec<Section>,
    layout: Option<Arc<Rows>>,
}

impl Groups {
    pub(super) fn clear(&mut self) {
        self.sections.clear();
        self.layout = None;
    }

    pub(super) fn active(&self) -> bool {
        !self.sections.is_empty()
    }

    #[cfg(feature = "qa")]
    pub(super) fn len(&self) -> usize {
        self.sections.len()
    }

    pub(super) fn rows(&mut self, folders: usize, files: usize, columns: usize) -> Arc<Rows> {
        if let Some(layout) = &self.layout
            && layout.folders == folders
            && layout.files == files
            && layout.columns == columns
        {
            return Arc::clone(layout);
        }
        let layout = Arc::new(Rows::new(folders, files, columns, &self.sections));
        self.layout = Some(Arc::clone(&layout));
        layout
    }
}

pub(super) enum Row<'a> {
    Heading(&'a Section),
    Items(Range<usize>),
}

pub(super) struct Rows {
    folders: usize,
    files: usize,
    columns: usize,
    total: usize,
    headings: Vec<(usize, Section)>,
}

impl Rows {
    fn new(folders: usize, files: usize, columns: usize, sections: &[Section]) -> Self {
        let mut total = folders.div_ceil(columns);
        let headings = sections
            .iter()
            .map(|section| {
                let heading = total;
                total += 1 + section.files.len().div_ceil(columns);
                (heading, section.clone())
            })
            .collect();
        if sections.is_empty() {
            total = (folders + files).div_ceil(columns);
        }
        Self {
            folders,
            files,
            columns,
            total,
            headings,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.total
    }

    pub(super) fn headings_before(&self, row: usize) -> usize {
        self.headings.partition_point(|(heading, _)| *heading < row)
    }

    pub(super) fn row_for_file(&self, position: usize) -> usize {
        let section = self
            .headings
            .partition_point(|(_, section)| section.files.end <= position);
        if let Some((heading, section)) = self.headings.get(section) {
            heading + 1 + (position - section.files.start) / self.columns
        } else {
            (self.folders + position) / self.columns
        }
    }

    pub(super) fn row(&self, index: usize) -> Row<'_> {
        let before = self.headings_before(index);
        if let Some((heading, section)) = self.headings.get(before)
            && *heading == index
        {
            return Row::Heading(section);
        }
        if before == 0 {
            let end = if self.headings.is_empty() {
                self.folders + self.files
            } else {
                self.folders
            };
            return Row::Items(index * self.columns..((index + 1) * self.columns).min(end));
        }
        let (heading, section) = &self.headings[before - 1];
        let start = section.files.start + (index - heading - 1) * self.columns;
        Row::Items(
            self.folders + start..self.folders + (start + self.columns).min(section.files.end),
        )
    }
}

pub(super) fn include_files(visible: &mut Range<usize>, items: &Range<usize>, folders: usize) {
    let start = items.start.saturating_sub(folders);
    let end = items.end.saturating_sub(folders);
    if start < end {
        if visible.start == visible.end {
            visible.start = start;
        }
        visible.end = end;
    }
}

pub(super) fn heading(ui: &mut Ui, section: &Section, width: f32, height: f32) {
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area.shrink2(vec2(8.0, 1.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let row_width = row.available_width();
    let title_width = (row_width - 65.0).max(8.0);
    row.add_sized(
        [title_width, 22.0],
        egui::Label::new(RichText::new(&section.title).color(text_ink()).strong())
            .halign(Align::Min)
            .wrap_mode(egui::TextWrapMode::Truncate),
    )
    .on_hover_text(&section.title);
    row.label(
        RichText::new(format!("{} 件", section.files.len()))
            .color(muted_text())
            .small(),
    );
    ui.painter().hline(
        area.x_range(),
        area.bottom() - 2.0,
        Stroke::new(1.0, divider_color()),
    );
}

pub(super) fn filmstrip_heading(ui: &mut Ui, section: &Section, size: Vec2) {
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(area, 7.0, chrome_fill());
    let labels = Rect::from_center_size(area.center(), vec2((area.width() - 12.0).max(1.0), 48.0));
    let mut column = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(labels)
            .layout(Layout::top_down(Align::Center)),
    );
    column
        .add(
            egui::Label::new(RichText::new(&section.title).color(text_ink()).strong())
                .wrap_mode(egui::TextWrapMode::Truncate),
        )
        .on_hover_text(&section.title);
    column.label(
        RichText::new(format!("{} 件", section.files.len()))
            .color(muted_text())
            .small(),
    );
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_group_surface(&mut self, ctx: &Context, ready: bool) {
        if crate::qa::grouping()
            && ready
            && self.grouping.len() >= 2
            && let Some(probe) = &mut self.probe
        {
            probe.grouping_ready(ctx, self.grouping.len());
        }
    }

    pub(super) fn group_choice(&self) -> GroupBy {
        if self.enabled(Feature::GroupFiles) {
            self.settings.group_by
        } else {
            GroupBy::None
        }
    }

    pub(super) fn apply_group_order(&mut self) {
        let group = self.group_choice();
        let descending = self.sort_choice().1;
        let Some(keys) = self.group_keys() else {
            self.grouping.clear();
            return;
        };
        let (order, sections) = group_order(&self.order, keys, group.unknown(), descending);
        self.order = order;
        self.grouping.sections = sections;
        self.grouping.layout = None;
    }

    pub(super) fn group_picker(&mut self, ui: &mut Ui) -> bool {
        if !self.enabled(Feature::GroupFiles) {
            return false;
        }
        let previous = self.settings.group_by;
        egui::ComboBox::from_id_salt("file-grouping")
            .selected_text(self.group_choice().label())
            .show_ui(ui, |ui| {
                ui.label("グループ表示");
                for group in GroupBy::ALL {
                    ui.selectable_value(&mut self.settings.group_by, group, group.label());
                }
            });
        if self.group_choice() != GroupBy::None
            && self.group_keys().is_none()
            && !self.photos.is_empty()
        {
            ui.spinner().on_hover_text("グループ表示の情報を取得中");
        }
        if previous == self.settings.group_by {
            return false;
        }
        self.persist();
        true
    }
}

fn group_order(
    order: &[usize],
    keys: &[Option<String>],
    unknown: &str,
    descending: bool,
) -> (Vec<usize>, Vec<Section>) {
    let mut known = BTreeMap::<&str, Vec<usize>>::new();
    let mut missing = Vec::new();
    for &index in order {
        if let Some(title) = keys.get(index).and_then(Option::as_deref) {
            known.entry(title).or_default().push(index);
        } else {
            missing.push(index);
        }
    }
    let mut ordered = Vec::with_capacity(order.len());
    let mut sections = Vec::with_capacity(known.len() + usize::from(!missing.is_empty()));
    let mut append = |title: &str, files: Vec<usize>| {
        if files.is_empty() {
            return;
        }
        let start = ordered.len();
        ordered.extend(files);
        sections.push(Section {
            title: title.to_owned(),
            files: start..ordered.len(),
        });
    };
    if descending {
        for (title, files) in known.into_iter().rev() {
            append(title, files);
        }
    } else {
        for (title, files) in known {
            append(title, files);
        }
    }
    append(unknown, missing);
    (ordered, sections)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_preserve_the_sort_within_each_date_and_put_missing_dates_last() {
        let keys = [
            Some("2025-02-03".to_owned()),
            None,
            Some("2025-01-01".to_owned()),
            Some("2025-02-03".to_owned()),
        ];
        let (order, sections) = group_order(&[3, 0, 1, 2], &keys, "撮影日なし", false);
        assert_eq!(order, [2, 3, 0, 1]);
        assert_eq!(
            sections
                .iter()
                .map(|section| section.title.as_str())
                .collect::<Vec<_>>(),
            ["2025-01-01", "2025-02-03", "撮影日なし"]
        );
        assert_eq!(
            group_order(&[3, 0, 1, 2], &keys, "撮影日なし", true).0,
            [3, 0, 2, 1]
        );

        let rows = Rows::new(1, order.len(), 2, &sections);
        assert_eq!(rows.len(), 7);
        assert!(matches!(rows.row(0), Row::Items(items) if items == (0..1)));
        assert!(matches!(rows.row(1), Row::Heading(section) if section.title == "2025-01-01"));
        assert!(matches!(rows.row(4), Row::Items(items) if items == (2..4)));
        assert!(matches!(rows.row(6), Row::Items(items) if items == (4..5)));
        assert_eq!(rows.headings_before(6), 3);
        let mut visible = 0..0;
        include_files(&mut visible, &(2..4), 1);
        include_files(&mut visible, &(4..5), 1);
        assert_eq!(visible, 1..4);
    }

    #[test]
    fn grouping_by_format_keeps_browser_selection_and_opening_order() {
        let ctx = Context::default();
        let tmp = tempfile::tempdir().unwrap();
        for file in ["a.jpg", "b.png", "c.jpg", "d.png"] {
            std::fs::write(tmp.path().join(file), b"test file").unwrap();
        }
        let mut app = Browser::with_state(&ctx, Some(tmp.path().to_path_buf()), None);
        let until = Instant::now() + Duration::from_secs(5);
        while app.changes.is_some() && Instant::now() < until {
            app.scan_updates(&ctx);
            std::thread::yield_now();
        }
        let ids = app.order.clone();
        assert_eq!(ids.len(), 4);
        app.selected.insert(ids[1]);
        app.settings.group_by = GroupBy::Format;
        while !app.grouping.active() && Instant::now() < until {
            app.update_sort(&ctx);
            std::thread::yield_now();
        }
        assert_eq!(app.order, [ids[0], ids[2], ids[1], ids[3]]);
        assert_eq!(app.selected, [ids[1]].into());
        app.settings.slideshow_scope = SlideshowScope::All;
        app.settings.slideshow_order = SlideshowOrder::Listed;
        app.start_slideshow(&ctx);
        assert_eq!(app.viewer.as_ref().unwrap().sequence, app.order);
        app.close_viewer(&ctx);
        app.update_features(&ctx, &[(Feature::GroupFiles, false)]);
        assert!(!app.grouping.active());
        assert_eq!(app.order, ids);
    }
}
