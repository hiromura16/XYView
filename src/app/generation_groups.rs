use super::*;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct Panel {
    pub(super) open: bool,
    selected_only: bool,
    job: Option<GroupingJob>,
    groups: Vec<Group>,
    searched: bool,
}

struct GroupingJob {
    total: usize,
    checked: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
    result: Receiver<Vec<Group>>,
}

impl Drop for GroupingJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct Group {
    seeds: Vec<String>,
    items: Vec<usize>,
}

impl Browser {
    #[cfg(feature = "qa")]
    pub(super) fn verify_generation_grouping(&mut self, ctx: &Context) {
        if !crate::qa::generation_grouping()
            || self.probe.is_none()
            || self.changes.is_some()
            || self.order.len() < 3
            || self.generation_groups.open
        {
            return;
        }
        self.generation_groups.open = true;
        self.start_generation_groups(ctx);
    }

    pub(super) fn generation_groups_reset(&mut self) {
        self.generation_groups.job = None;
        self.generation_groups.groups.clear();
        self.generation_groups.searched = false;
    }

    pub(super) fn generation_groups_ui(&mut self, ctx: &Context) {
        if !self.enabled(Feature::GenerationGrouping) {
            self.generation_groups_reset();
            return;
        }
        if !self.generation_groups.open {
            return;
        }
        if let Some(job) = &self.generation_groups.job {
            match job.result.try_recv() {
                Ok(groups) => {
                    self.generation_groups.groups = groups;
                    self.generation_groups.job = None;
                    self.generation_groups.searched = true;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.generation_groups.job = None,
            }
        }
        let mut open = true;
        let mut start = false;
        let mut select = None;
        let mut compare = false;
        let selection_enabled = self.enabled(Feature::Selection);
        let comparison_enabled = selection_enabled && self.enabled(Feature::Compare);
        let panel = &mut self.generation_groups;
        egui::Window::new("同じ生成条件の画像")
            .open(&mut open)
            .default_width(570.0)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut panel.selected_only, "選択した画像だけ");
                    if let Some(job) = &panel.job {
                        ui.label(format!(
                            "確認 {} / {} 件",
                            job.checked.load(Ordering::Relaxed),
                            job.total
                        ));
                        if ui.button("中止").clicked() {
                            panel.job = None;
                        }
                    } else {
                        start = ui
                            .add_enabled(
                                !self.order.is_empty()
                                    && (!panel.selected_only || !self.selected.is_empty()),
                                egui::Button::new("同じプロンプトとシードを探す"),
                            )
                            .clicked();
                    }
                });
                if panel.searched && panel.groups.is_empty() {
                    ui.label("プロンプトとシードが共通する画像の組が見つかりません");
                }
                egui::ScrollArea::vertical().max_height(420.0).show_rows(
                    ui,
                    72.0,
                    panel.groups.len(),
                    |ui, rows| {
                        for index in rows {
                            let group = &panel.groups[index];
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(format!(
                                    "シード {} · {} 枚",
                                    group.seeds.join("、"),
                                    group.items.len()
                                ));
                                if selection_enabled && ui.small_button("この組を選択").clicked()
                                {
                                    select = Some(index);
                                }
                                if comparison_enabled
                                    && ui.small_button("先頭の2枚を比較").clicked()
                                {
                                    select = Some(index);
                                    compare = true;
                                }
                            });
                            let names = group
                                .items
                                .iter()
                                .take(4)
                                .map(|&index| self.photos[index].name.as_str())
                                .collect::<Vec<_>>()
                                .join(" / ");
                            ui.add(egui::Label::new(&names).truncate())
                                .on_hover_text(names);
                            ui.separator();
                        }
                    },
                );
            });
        self.generation_groups.open = open;
        if !open {
            self.generation_groups.job = None;
        }
        if start {
            self.start_generation_groups(ctx);
        }
        if let Some(index) = select {
            let chosen: BTreeSet<_> = self.generation_groups.groups[index]
                .items
                .iter()
                .copied()
                .collect();
            let visible = self
                .order
                .iter()
                .copied()
                .filter(|index| chosen.contains(index));
            self.selected = if compare {
                visible.take(2).collect()
            } else {
                visible.collect()
            };
            self.preview = self.selected.first().copied();
            self.prioritize_view();
            if compare {
                self.open_comparison();
            }
        }
        #[cfg(feature = "qa")]
        if crate::qa::generation_grouping()
            && self.generation_groups.searched
            && self.generation_groups.groups.len() == 1
            && self.generation_groups.groups[0].items.len() == 2
            && let Some(probe) = &mut self.probe
        {
            probe.capture_stable_surface(ctx, "generation-groups.png");
        }
    }

    fn start_generation_groups(&mut self, ctx: &Context) {
        let panel = &mut self.generation_groups;
        let selected_only = panel.selected_only;
        let images: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|&index| {
                self.photos[index].is_still() && (!selected_only || self.selected.contains(&index))
            })
            .map(|index| (index, Arc::clone(&self.photos[index].path)))
            .collect();
        let total = images.len();
        let checked = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let updates = Arc::clone(&checked);
        let running = Arc::clone(&cancel);
        let (send, result) = mpsc::sync_channel(1);
        if self.generation_groups.job.is_some() {
            return;
        }
        self.generation_groups.job = Some(GroupingJob {
            total,
            checked,
            cancel,
            result,
        });
        self.generation_groups.searched = false;
        self.generation_groups.groups.clear();
        let json = self.enabled(Feature::GenerationSidecars);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut grouped = BTreeMap::<(Vec<String>, Vec<String>), Vec<usize>>::new();
            let mut last = Instant::now();
            for (index, path) in images {
                if running.load(Ordering::Relaxed) {
                    return;
                }
                let details = crate::generation::read_for_grouping(&path, json);
                if let Some(seeds) = details.settings.get("シード")
                    && !details.prompts.is_empty()
                {
                    let mut seeds = seeds.clone();
                    seeds.sort_unstable();
                    seeds.dedup();
                    let mut prompts: Vec<_> = details
                        .prompts
                        .iter()
                        .map(|prompt| prompt.trim().to_owned())
                        .collect();
                    prompts.sort_unstable();
                    prompts.dedup();
                    grouped.entry((prompts, seeds)).or_default().push(index);
                }
                updates.fetch_add(1, Ordering::Relaxed);
                if last.elapsed() >= Duration::from_millis(65) {
                    ctx.request_repaint();
                    last = Instant::now();
                }
            }
            let mut groups: Vec<_> = grouped
                .into_iter()
                .filter_map(|((_, seeds), items)| {
                    (items.len() >= 2).then_some(Group { seeds, items })
                })
                .collect();
            groups.sort_unstable_by(|left, right| {
                right
                    .items
                    .len()
                    .cmp(&left.items.len())
                    .then_with(|| left.items[0].cmp(&right.items[0]))
            });
            let _ = send.send(groups);
            ctx.request_repaint();
        });
    }
}
