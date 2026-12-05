use super::*;
use crate::similarity::{self, ReferenceHit, ReferenceScope, ReferenceSource, Search, Update};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ReferenceArea {
    #[default]
    List,
    Selection,
    Catalog,
}

impl ReferenceArea {
    fn label(self) -> &'static str {
        match self {
            Self::List => "現在の一覧",
            Self::Selection => "選択した画像",
            Self::Catalog => "登録カタログ",
        }
    }
}

pub(super) struct SimilarSearch {
    pub(super) open: bool,
    threshold: u32,
    selected_only: bool,
    search: Option<Search>,
    checked: usize,
    total: usize,
    unread: usize,
    groups: Option<Vec<Vec<usize>>>,
    hits: Option<Vec<ReferenceHit>>,
    reference_area: ReferenceArea,
    center_crops: bool,
    reference: Option<String>,
    problem: Option<String>,
}

impl Default for SimilarSearch {
    fn default() -> Self {
        Self {
            open: false,
            threshold: 8,
            selected_only: false,
            search: None,
            checked: 0,
            total: 0,
            unread: 0,
            groups: None,
            hits: None,
            reference_area: ReferenceArea::List,
            center_crops: false,
            reference: None,
            problem: None,
        }
    }
}

impl Browser {
    pub(super) fn similar_reset(&mut self) {
        self.similar.search = None;
        self.similar.groups = None;
        self.similar.hits = None;
        self.similar.reference = None;
        self.similar.problem = None;
        self.similar.checked = 0;
        self.similar.total = 0;
        self.similar.unread = 0;
    }

    pub(super) fn similar_updates(&mut self, ctx: &Context) {
        if !self.enabled(Feature::SimilarImages)
            || self.similar.reference.is_some() && !self.enabled(Feature::SimilarReference)
        {
            self.similar_reset();
            return;
        }
        let Some(search) = &self.similar.search else {
            return;
        };
        for _ in 0..4 {
            match search.events.try_recv() {
                Ok(Update::Progress { checked, total }) => {
                    self.similar.checked = checked;
                    self.similar.total = total;
                    ctx.request_repaint();
                }
                Ok(Update::Finished { groups, unread }) => {
                    self.similar.unread = unread;
                    self.similar.checked = self.similar.total;
                    self.similar.groups = Some(groups);
                    self.similar.search = None;
                    ctx.request_repaint();
                    break;
                }
                Ok(Update::ReferenceFinished {
                    hits,
                    checked,
                    unread,
                }) => {
                    self.similar.checked = checked;
                    self.similar.unread = unread;
                    self.similar.hits = Some(hits);
                    self.similar.search = None;
                    ctx.request_repaint();
                    break;
                }
                Ok(Update::Failed(problem)) => {
                    self.similar.problem = Some(problem);
                    self.similar.search = None;
                    ctx.request_repaint();
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.similar.search = None;
                    break;
                }
            }
        }
    }

    pub(super) fn similar_ui(&mut self, ctx: &Context) {
        if !self.similar.open || !self.enabled(Feature::SimilarImages) {
            return;
        }
        let mut open = true;
        let mut start = false;
        let mut stop = false;
        let mut pick = None;
        let mut explain = None;
        let mut reference_file = false;
        #[cfg(windows)]
        let mut paste_reference = false;
        let mut open_match = None;
        egui::Window::new("似ている画像を検索")
            .open(&mut open)
            .default_width(570.0)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::Slider::new(&mut self.similar.threshold, 0..=12).text("許容する差"),
                    )
                    .on_hover_text("0に近いほど厳密に判定し、値を大きくすると候補が増えます");
                    ui.checkbox(&mut self.similar.selected_only, "選択した画像だけ");
                    if self.similar.search.is_some() {
                        stop = ui.button("中止").clicked();
                    } else {
                        start = ui
                            .add_enabled(!self.order.is_empty(), egui::Button::new("検索"))
                            .clicked();
                    }
                });
                if self.enabled(Feature::SimilarReference) {
                    ui.separator();
                    ui.strong("基準画像から探す");
                    ui.horizontal_wrapped(|ui| {
                        egui::ComboBox::from_id_salt("reference-search-scope")
                            .selected_text(self.similar.reference_area.label())
                            .show_ui(ui, |ui| {
                                for scope in [
                                    ReferenceArea::List,
                                    ReferenceArea::Selection,
                                    ReferenceArea::Catalog,
                                ] {
                                    ui.selectable_value(
                                        &mut self.similar.reference_area,
                                        scope,
                                        scope.label(),
                                    );
                                }
                            });
                        ui.checkbox(&mut self.similar.center_crops, "中央の切り出しも照合");
                        let ready = self.similar.search.is_none() && self.reference_can_search();
                        reference_file = ui
                            .add_enabled(ready, egui::Button::new("画像ファイルを選ぶ…"))
                            .clicked();
                        #[cfg(windows)]
                        {
                            paste_reference = ui
                                .add_enabled(ready, egui::Button::new("画像を貼り付け"))
                                .on_hover_text(self.shortcut_hint(crate::shortcuts::Action::Paste))
                                .clicked();
                        }
                    });
                }
                if let Some(problem) = &self.similar.problem {
                    ui.colored_label(accent_color(), problem);
                }
                if let Some(reference) = &self.similar.reference {
                    ui.add(egui::Label::new(reference).truncate())
                        .on_hover_text(reference);
                }
                if self.similar.search.is_some() {
                    if self.similar.total == 0 {
                        ui.label(format!("{} 件を確認中", self.similar.checked));
                    } else {
                        ui.label(format!(
                            "{} / {} 件を確認",
                            self.similar.checked, self.similar.total
                        ));
                    }
                }
                if let Some(hits) = &self.similar.hits {
                    ui.label(format!(
                        "候補 {} 件 · 照合 {} 件 · 読み込めないファイル {} 件",
                        hits.len(),
                        self.similar.checked,
                        self.similar.unread,
                    ));
                    egui::ScrollArea::vertical()
                        .id_salt("reference-hits")
                        .max_height(360.0)
                        .show_rows(ui, 30.0, hits.len(), |ui, rows| {
                            for hit in &hits[rows] {
                                ui.horizontal(|ui| {
                                    if ui.small_button("開く").clicked() {
                                        open_match = Some(hit.path.to_path_buf());
                                    }
                                    ui.label(format!("形の差 {:02}/63", hit.distance))
                                        .on_hover_text("形の差が同じ場合は、基準画像と色が近い順に表示します。");
                                    let name = hit
                                        .path
                                        .file_name()
                                        .unwrap_or(hit.path.as_os_str())
                                        .to_string_lossy();
                                    ui.add(egui::Label::new(name).truncate())
                                        .on_hover_text(hit.path.display().to_string());
                                });
                            }
                        });
                }
                if let Some(groups) = &self.similar.groups {
                    ui.label(format!("一致候補 {} グループ", groups.len()));
                    if self.similar.unread > 0 {
                        ui.label(
                            RichText::new(format!("開けなかった画像 {} 件", self.similar.unread))
                                .color(muted_text()),
                        );
                    }
                    let compare = self.enabled(Feature::Compare);
                    egui::ScrollArea::vertical().max_height(360.0).show_rows(
                        ui,
                        36.0,
                        groups.len(),
                        |ui, range| {
                            for (offset, group) in groups[range.clone()].iter().enumerate() {
                                ui.horizontal(|ui| {
                                    if ui.button("選択").clicked() {
                                        pick = Some((range.start + offset, false));
                                    }
                                    if compare && ui.small_button("2枚を比較").clicked() {
                                        pick = Some((range.start + offset, true));
                                    }
                                    if self.enabled(Feature::DuplicateReview)
                                        && ui.small_button("根拠を表示").clicked()
                                    {
                                        explain = Some(group.clone());
                                    }
                                    ui.add(
                                        egui::Label::new(format!(
                                            "{} 枚 · {}",
                                            group.len(),
                                            self.photos[group[0]].name
                                        ))
                                        .truncate(),
                                    );
                                });
                            }
                        },
                    );
                }
            });
        self.similar.open = open;
        if let Some(group) = explain {
            self.similar.open = false;
            self.open_duplicate_details(group, self.similar.threshold, ctx);
        }
        if !open || stop {
            self.similar.search = None;
        }
        if let Some((index, compare)) = pick {
            if let Some(group) = self
                .similar
                .groups
                .as_ref()
                .and_then(|groups| groups.get(index))
            {
                self.selected = group
                    .iter()
                    .copied()
                    .filter(|&id| self.matches(id))
                    .collect();
                self.preview = group.iter().copied().find(|id| self.selected.contains(id));
                self.anchor = self.preview;
                self.similar.open = false;
                self.prioritize_view();
                if compare {
                    self.open_comparison();
                }
            }
        }
        if start {
            self.start_similar_search(ctx);
        }
        if reference_file
            && let Some(path) = rfd::FileDialog::new()
                .set_title("基準画像を選ぶ")
                .pick_file()
        {
            self.start_reference_search(ReferenceSource::File(path), ctx);
        }
        #[cfg(windows)]
        if paste_reference {
            self.start_reference_search(ReferenceSource::Clipboard, ctx);
        }
        if let Some(path) = open_match {
            self.similar.open = false;
            self.open_recent_file(path, ctx);
        }
    }

    fn start_similar_search(&mut self, ctx: &Context) {
        let files: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|index| !self.similar.selected_only || self.selected.contains(index))
            .filter(|&index| self.photos[index].is_still())
            .map(|index| (index, Arc::clone(&self.photos[index].path)))
            .collect();
        self.similar_reset();
        self.similar.total = files.len();
        self.similar.search = Some(similarity::start(files, self.similar.threshold, ctx));
    }

    fn reference_can_search(&self) -> bool {
        match self.similar.reference_area {
            ReferenceArea::List => !self.order.is_empty(),
            ReferenceArea::Selection => !self.selected.is_empty(),
            ReferenceArea::Catalog => self.library.catalog.has_sources(),
        }
    }

    fn start_reference_search(&mut self, source: ReferenceSource, ctx: &Context) {
        if !self.enabled(Feature::SimilarReference)
            || !self.reference_can_search()
            || self.similar.search.is_some()
        {
            return;
        }
        let reference = match &source {
            ReferenceSource::File(path) => path.display().to_string(),
            #[cfg(windows)]
            ReferenceSource::Clipboard => "クリップボードの画像".to_owned(),
        };
        let (scope, total) = if self.similar.reference_area == ReferenceArea::Catalog {
            let mut registry = self.library.catalog.clone();
            if !self.enabled(Feature::CatalogExclusions) {
                registry.excluded.clear();
            }
            (
                ReferenceScope::Catalog(registry, self.enabled(Feature::HiddenEntries)),
                0,
            )
        } else {
            let files: Vec<_> = self
                .order
                .iter()
                .copied()
                .filter(|index| {
                    self.similar.reference_area != ReferenceArea::Selection
                        || self.selected.contains(index)
                })
                .filter(|&index| self.photos[index].is_still() && !self.photos[index].pdf)
                .map(|index| Arc::clone(&self.photos[index].path))
                .collect();
            let total = files.len();
            (ReferenceScope::List(files), total)
        };
        self.similar_reset();
        self.similar.reference = Some(reference);
        self.similar.total = total;
        self.similar.search = Some(similarity::start_reference(
            source,
            scope,
            self.similar.threshold,
            self.similar.center_crops,
            ctx,
        ));
    }

    #[cfg(windows)]
    pub(super) fn paste_similar_reference(&mut self, ctx: &Context) -> bool {
        if self.similar.open
            && self.enabled(Feature::SimilarImages)
            && self.enabled(Feature::SimilarReference)
        {
            self.start_reference_search(ReferenceSource::Clipboard, ctx);
            true
        } else {
            false
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn verify_similar_search(&mut self, ctx: &Context) {
        if let Some(path) = crate::qa::reference_search()
            && self.probe.is_some()
            && self.changes.is_none()
            && !self.order.is_empty()
        {
            if self
                .similar
                .hits
                .as_ref()
                .and_then(|hits| hits.first())
                .is_some_and(|hit| hit.distance == 0 && hit.path.ends_with("原本.png"))
            {
                if let Some(probe) = &mut self.probe {
                    probe.capture_stable_surface(ctx, "reference-search.png");
                }
            } else if self.similar.reference.is_none() {
                self.similar.open = true;
                self.start_reference_search(ReferenceSource::File(path), ctx);
            }
            return;
        }
        if self.probe.is_some()
            && crate::qa::similar()
            && self.changes.is_none()
            && !self.order.is_empty()
            && self.similar.search.is_none()
            && self.similar.groups.is_none()
        {
            self.similar.open = true;
            self.start_similar_search(ctx);
        }
    }

    #[cfg(feature = "qa")]
    pub(super) fn similar_ready(&self) -> bool {
        self.similar.groups.as_ref().is_some_and(|groups| {
            groups.iter().any(|group| {
                let names: BTreeSet<_> = group
                    .iter()
                    .map(|&index| self.photos[index].name.as_str())
                    .collect();
                names.contains("original.jpg") && names.contains("resized.jpg")
            })
        })
    }
}
