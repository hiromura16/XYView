use super::*;
use crate::duplicates::details::{Details, Entry, Job, Relation};

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    ids: Vec<usize>,
    threshold: u32,
    job: Option<Job>,
    result: Option<Details>,
    unavailable: bool,
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_duplicate_details(&mut self, ctx: &Context) {
        if !crate::qa::duplicate_details() || self.probe.is_none() || self.changes.is_some() {
            return;
        }
        if !self.duplicate_details.open && self.order.len() >= 3 {
            self.open_duplicate_details(self.order.clone(), 12, ctx);
        }
        if self
            .duplicate_details
            .result
            .as_ref()
            .is_some_and(|details| {
                [Relation::Bytes, Relation::Pixels]
                    .iter()
                    .all(|expected| details.rows.iter().any(|row| row.relation == *expected))
                    && details
                        .rows
                        .iter()
                        .any(|row| matches!(row.relation, Relation::Similar(_)))
            })
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "duplicate-details.png");
        }
    }

    pub(super) fn open_duplicate_details(
        &mut self,
        ids: Vec<usize>,
        threshold: u32,
        ctx: &Context,
    ) {
        if !self.enabled(Feature::DuplicateReview) || ids.len() < 2 {
            return;
        }
        self.duplicate_details = Panel {
            open: true,
            ids,
            threshold,
            ..Default::default()
        };
        self.load_duplicate_details(None, ctx);
    }

    fn load_duplicate_details(&mut self, keeper: Option<usize>, ctx: &Context) {
        let panel = &mut self.duplicate_details;
        let entries = panel
            .ids
            .iter()
            .map(|&index| Entry {
                index,
                path: self.photos[index].path.to_path_buf(),
            })
            .collect();
        panel.result = None;
        panel.unavailable = false;
        panel.job = Some(Job::start(entries, keeper, panel.threshold, ctx));
    }

    pub(super) fn duplicate_details_ui(&mut self, ctx: &Context) {
        if !self.duplicate_details.open {
            return;
        }
        if !self.enabled(Feature::DuplicateReview) {
            self.duplicate_details = Panel::default();
            return;
        }
        let panel = &mut self.duplicate_details;
        if let Some(job) = &panel.job {
            match job.result() {
                Ok(details) => {
                    panel.result = Some(details);
                    panel.job = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    panel.job = None;
                    panel.unavailable = true;
                }
            }
        }
        let mut open = true;
        let mut stop = false;
        let mut keep = None;
        let mut view = None;
        egui::Window::new("残す候補の比較")
            .open(&mut open)
            .default_width(685.0)
            .default_height(510.0)
            .show(ctx, |ui| {
                if panel.job.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("元ファイルの画素や撮影情報を照合中");
                        stop = ui.button("中止").clicked();
                    });
                }
                if panel.unavailable {
                    ui.label("比較できるファイルを開けませんでした");
                }
                let Some(details) = &panel.result else { return };
                ui.label("残す候補の初期値は、解像度、確認できる撮影情報、RAW・可逆画像形式の順で選びます。");
                ui.strong(format!(
                    "完全一致で空けられる容量の目安　{}（{} 件）",
                    super::panels::detail_size(details.reclaimable), details.reclaimable_count,
                ));
                ui.label(RichText::new("本体の全バイトが一致し、単リンクの割当容量を確認できるファイルを集計しています。").color(muted_text()));
                egui::ScrollArea::vertical()
                    .max_height(440.0)
                    .show(ui, |ui| {
                        let order = std::iter::once(details.keeper)
                            .chain((0..details.rows.len()).filter(|&index| index != details.keeper));
                        for index in order {
                            let row = &details.rows[index];
                            let facts = &row.facts;
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                let name = facts.entry.path.file_name().unwrap_or(facts.entry.path.as_os_str()).to_string_lossy();
                                ui.strong(name);
                                match row.relation {
                                    Relation::Keeper => { ui.colored_label(accent_color(), "残す候補"); }
                                    Relation::Bytes => { ui.label("本体の全バイトが一致"); }
                                    Relation::Pixels => { ui.label("原寸の表示画素が一致"); }
                                    Relation::Similar(distance) => { ui.label(format!("見た目が近い · 差 {distance}/63")); }
                                    Relation::Unconfirmed => { ui.label("基準との一致を確認できません"); }
                                }
                                if row.relation != Relation::Keeper && facts.bytes.is_some()
                                    && ui.small_button("このファイルを基準にする").clicked()
                                {
                                    keep = Some(facts.entry.index);
                                }
                                if crate::catalog::supported(&facts.entry.path) && ui.small_button("開く").clicked() {
                                    view = Some(facts.entry.path.clone());
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                let ext = facts.entry.path.extension().unwrap_or_default().to_string_lossy().to_ascii_uppercase();
                                ui.label(ext);
                                if let Some((width, height)) = facts.dimensions {
                                    ui.label(format!("{width} × {height} px"));
                                }
                                if let Some(bytes) = facts.bytes {
                                    ui.label(super::panels::detail_size(bytes));
                                }
                                for (field, value) in &facts.metadata {
                                    ui.label(format!("{field} {value}"));
                                }
                            });
                            let path = facts.entry.path.display().to_string();
                            ui.add(egui::Label::new(RichText::new(&path).color(muted_text())).truncate()).on_hover_text(path);
                        }
                    });
            });
        if !open || stop {
            self.duplicate_details = Panel::default();
        } else if let Some(keep) = keep {
            self.load_duplicate_details(Some(keep), ctx);
        }
        if let Some(path) = view {
            self.duplicate_details = Panel::default();
            self.open_recent_file(path, ctx);
        }
    }
}
