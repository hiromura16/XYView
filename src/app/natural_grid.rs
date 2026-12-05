use super::grid::{Geometry, TilePaint};
use super::grouping::{self, Row};
use super::*;

#[derive(Clone, Copy, PartialEq)]
struct LayoutKey {
    width: i32,
    gap: i32,
    tile: i32,
    columns: usize,
    folders: usize,
}

#[derive(Default)]
pub(super) struct Rows {
    layout: Option<LayoutKey>,
    estimate: f32,
    deltas: Vec<f32>,
    measurements: HashMap<usize, f32>,
    aspect: HashMap<usize, f32>,
}

impl Rows {
    pub(super) fn forget_aspect(&mut self, index: usize) {
        self.aspect.remove(&index);
    }

    pub fn clear(&mut self) {
        self.clear_layout();
        self.aspect.clear();
    }

    pub fn clear_layout(&mut self) {
        self.layout = None;
        self.measurements.clear();
        self.deltas.clear();
    }

    fn prepare(&mut self, key: LayoutKey, row_count: usize, estimate: f32) {
        if self.layout != Some(key) || self.estimate != estimate {
            self.clear_layout();
            self.layout = Some(key);
            self.estimate = estimate;
        }
        let capacity = row_count.next_power_of_two();
        if self.deltas.len() <= capacity {
            self.deltas.resize(capacity + 1, 0.0);
            self.deltas.fill(0.0);
            for (&row, &height) in &self.measurements {
                add_delta(&mut self.deltas, row + 1, height - self.estimate);
            }
        }
    }

    fn measure(&mut self, row: usize, height: f32) {
        let before = self
            .measurements
            .insert(row, height)
            .unwrap_or(self.estimate);
        if before != height {
            add_delta(&mut self.deltas, row + 1, height - before);
        }
    }

    fn top_of(&self, row: usize, estimated: impl Fn(usize) -> f32) -> f32 {
        let mut total = estimated(row);
        let mut index = row;
        while index > 0 {
            total += self.deltas[index];
            index &= index - 1;
        }
        total
    }

    fn row_at(&self, offset: f32, row_count: usize, estimated: impl Fn(usize) -> f32) -> usize {
        let mut row = 0;
        let mut correction = 0.0;
        let mut step = self.deltas.len() - 1;
        while step > 0 {
            let next = row + step;
            if next < row_count {
                let sum = correction + self.deltas[next];
                if estimated(next) + sum <= offset {
                    row = next;
                    correction = sum;
                }
            }
            step >>= 1;
        }
        row
    }
}

fn add_delta(tree: &mut [f32], mut row: usize, delta: f32) {
    while row < tree.len() {
        tree[row] += delta;
        row += row & row.wrapping_neg();
    }
}

impl Browser {
    pub(super) fn measured_grid(
        &mut self,
        ui: &mut Ui,
        width: f32,
        layout: &Geometry,
        proportional: bool,
        paint: TilePaint,
    ) -> (std::ops::Range<usize>, Option<usize>, Rect, Vec2) {
        let folders = self.folder_count();
        let rows = self
            .grouping
            .rows(folders, self.order.len(), layout.columns);
        let row_count = rows.len();
        let estimate = if proportional {
            (layout.width / 1.35).max(24.0)
        } else {
            layout.height
        };
        let item_advance = estimate + layout.gap;
        let heading_advance = grouping::GRID_HEADING_HEIGHT + layout.gap;
        let estimated = |row| {
            item_advance * row as f32
                + (heading_advance - item_advance) * rows.headings_before(row) as f32
        };
        let mut state = std::mem::take(&mut self.photo_rows);
        state.prepare(
            LayoutKey {
                width: width.round() as i32,
                gap: layout.gap.round() as i32,
                tile: layout.width.round() as i32,
                columns: layout.columns,
                folders,
            },
            row_count,
            item_advance,
        );
        let mut visible = 0..0;
        let mut selected_folder = None;
        let mut area = egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .id_salt(("measured-photo-grid", self.folder_ticket));
        if let Some((position, inset)) = self.scroll_anchor.restore(&self.order) {
            let row = rows.row_for_file(position);
            area = area.vertical_scroll_offset((state.top_of(row, estimated) - inset).max(0.0));
        }
        let output = area.show_viewport(ui, |ui, viewport| {
            self.grid_selection.scroll(ui);
            let first = state.row_at(viewport.min.y.max(0.0), row_count, estimated);
            let mut top = state.top_of(first, estimated).max(0.0);
            ui.spacing_mut().item_spacing = vec2(layout.gap, 0.0);
            ui.add_space(top);
            for row in first..row_count {
                if row > first && top > viewport.max.y + estimate / 4.0 {
                    break;
                }
                let items = match rows.row(row) {
                    Row::Heading(section) => {
                        grouping::heading(ui, section, width, grouping::GRID_HEADING_HEIGHT);
                        ui.add_space(layout.gap);
                        top += heading_advance;
                        continue;
                    }
                    Row::Items(items) => items,
                };
                grouping::include_files(&mut visible, &items, folders);
                let aspects = items
                    .clone()
                    .map(|position| {
                        if !proportional {
                            return layout.width / layout.height;
                        } else if position < folders {
                            return 1.0;
                        }
                        let index = self.order[position - folders];
                        if let Some(aspect) = state.aspect.get(&index) {
                            return *aspect;
                        }
                        let texture = self
                            .thumbs
                            .get(&index)
                            .and_then(Option::as_ref)
                            .or_else(|| self.large_thumbs.get(&index).and_then(Option::as_ref));
                        if let Some(texture) = texture {
                            let size = texture.size_vec2();
                            let aspect = (size.x / size.y.max(1.0)).clamp(0.25, 4.0);
                            state.aspect.insert(index, aspect);
                            aspect
                        } else {
                            1.35
                        }
                    })
                    .collect::<Vec<_>>();
                let (height, tiles_width) = if proportional {
                    let aspect_sum = aspects.iter().sum::<f32>();
                    let height = row_height(
                        width,
                        layout.gap,
                        estimate,
                        aspect_sum,
                        items.len(),
                        items.len() < layout.columns,
                    );
                    (height, aspect_sum * height)
                } else {
                    (layout.height, layout.width * items.len() as f32)
                };
                let left = layout.row_offset(width, tiles_width, items.len());
                ui.horizontal(|ui| {
                    if left > 0.0 {
                        ui.add_space(left);
                    }
                    for (position, aspect) in items.zip(aspects) {
                        let size = vec2(
                            if proportional {
                                height * aspect
                            } else {
                                layout.width
                            },
                            height,
                        );
                        if position < folders {
                            if self.folder_card(ui, position, size, paint).clicked() {
                                selected_folder = Some(position);
                            }
                        } else {
                            self.card(ui, position - folders, size, paint);
                        }
                    }
                });
                ui.add_space(layout.gap);
                let advance = height + layout.gap;
                state.measure(row, advance);
                top += advance;
            }
            ui.set_min_height(state.top_of(row_count, estimated));
        });
        self.photo_rows = state;
        (
            visible,
            selected_folder,
            output.inner_rect,
            output.state.unclamped_offset(),
        )
    }
}

fn row_height(
    width: f32,
    gap: f32,
    estimate: f32,
    aspect_sum: f32,
    count: usize,
    partial: bool,
) -> f32 {
    let available = (width - count.saturating_sub(1) as f32 * gap).max(1.0);
    let max = if partial { estimate } else { estimate * 3.0 };
    (available / aspect_sum.max(0.1)).min(max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_portrait_and_landscape_tiles_without_cropping_or_unused_gaps() {
        let aspects = [0.5, 2.0, 1.0];
        let height = row_height(
            700.0,
            0.0,
            200.0,
            aspects.iter().sum(),
            aspects.len(),
            false,
        );
        assert_eq!(height, 200.0);
        assert_eq!(aspects.map(|ratio| ratio * height), [100.0, 400.0, 200.0]);
        assert_eq!(row_height(700.0, 0.0, 200.0, 0.5, 1, true), 200.0);
    }

    #[test]
    fn keeps_unmeasured_rows_virtual_and_does_not_shift_earlier_rows() {
        let mut rows = Rows::default();
        let key = LayoutKey {
            width: 600,
            gap: 0,
            tile: 200,
            columns: 3,
            folders: 0,
        };
        rows.prepare(key, 33_334, 120.0);
        rows.measure(100, 160.0);
        let estimated = |row| row as f32 * 120.0;
        assert_eq!(rows.top_of(100, estimated), 12_000.0);
        assert_eq!(rows.top_of(101, estimated), 12_160.0);
        assert_eq!(rows.row_at(12_159.0, 33_334, estimated), 100);
        assert_eq!(rows.row_at(12_160.0, 33_334, estimated), 101);
        assert_eq!(rows.measurements.len(), 1);
        rows.prepare(key, 70_000, 120.0);
        assert_eq!(rows.top_of(101, estimated), 12_160.0);
    }
}
