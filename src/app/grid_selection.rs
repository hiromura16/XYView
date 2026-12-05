use super::*;
use egui::Pos2;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Selection {
    in_grid: bool,
    enabled: bool,
    tiles: Vec<(Option<usize>, Rect)>,
    drag: Option<Drag>,
}

struct Drag {
    origin: Pos2,
    started_at: Pos2,
    additive: bool,
    active: bool,
    visited: BTreeMap<usize, Rect>,
}

impl Selection {
    pub fn begin(&mut self, enabled: bool) {
        self.in_grid = true;
        self.enabled = enabled;
        self.tiles.clear();
        if !enabled {
            self.drag = None;
        }
    }

    #[cfg(windows)]
    pub fn in_grid(&self) -> bool {
        self.in_grid
    }

    pub fn selecting(&self) -> bool {
        self.in_grid && self.drag.as_ref().is_some_and(|drag| drag.active)
    }

    pub fn record(&mut self, index: Option<usize>, rect: Rect) {
        if self.in_grid && self.enabled {
            self.tiles.push((index, rect));
        }
    }

    pub fn scroll(&self, ui: &Ui) {
        if !self.selecting() {
            return;
        }
        let Some(pointer) = ui.input(|input| input.pointer.latest_pos()) else {
            return;
        };
        let viewport = ui.clip_rect();
        if pointer.x < viewport.left() || pointer.x > viewport.right() {
            return;
        }
        let distance = (viewport.top() + 20.0 - pointer.y).clamp(0.0, 24.0)
            - (pointer.y - viewport.bottom() + 20.0).clamp(0.0, 24.0);
        if distance != 0.0 {
            ui.scroll_with_delta(vec2(0.0, distance * 0.7));
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
    }

    fn finish(
        &mut self,
        ui: &Ui,
        viewport: Rect,
        offset: Vec2,
        selected: &BTreeSet<usize>,
        file_drag: bool,
    ) -> Option<(BTreeSet<usize>, Option<usize>)> {
        self.in_grid = false;
        if !self.enabled {
            return None;
        }
        let (point, pressed, down, released, modifiers) = ui.input(|input| {
            let pointer = &input.pointer;
            (
                pointer.latest_pos(),
                pointer.primary_pressed(),
                pointer.primary_down(),
                pointer.primary_released(),
                input.modifiers,
            )
        });
        let Some(point) = point else {
            self.drag = None;
            return None;
        };
        let delta = offset - viewport.min.to_vec2();
        if pressed && viewport.contains(point) && ui.ctx().layer_id_at(point) == Some(ui.layer_id())
        {
            let hit = self.tiles.iter().find(|(_, rect)| rect.contains(point));
            let allowed = hit.is_none_or(|(tile, _)| {
                tile.is_some_and(|index| {
                    !file_drag || !selected.contains(&index) || modifiers.command || modifiers.shift
                })
            });
            self.drag = allowed.then(|| Drag {
                origin: point + delta,
                started_at: point,
                additive: modifiers.command || modifiers.shift,
                active: false,
                visited: BTreeMap::new(),
            });
        }
        if !down && !released {
            self.drag = None;
        }
        let drag = self.drag.as_mut()?;
        drag.active |= point.distance(drag.started_at) >= 5.0;
        if !drag.active {
            if released {
                self.drag = None;
            }
            return None;
        }
        let clamped = viewport.clamp(point);
        let bounds = Rect::from_two_pos(drag.origin, clamped + delta);
        drag.visited.extend(
            self.tiles
                .iter()
                .filter(|(_, rect)| rect.intersects(viewport))
                .filter_map(|(index, rect)| index.map(|index| (index, rect.translate(delta)))),
        );
        let painter = ui.painter().with_clip_rect(viewport);
        let display = bounds.translate(-delta);
        painter.rect_filled(
            display,
            0.0,
            Color32::from_rgba_unmultiplied(247, 194, 99, 48),
        );
        painter.rect_stroke(
            display,
            0.0,
            Stroke::new(1.0, accent_color()),
            StrokeKind::Inside,
        );
        if !released {
            return None;
        }
        let drag = self.drag.take()?;
        let mut selection = if drag.additive {
            selected.clone()
        } else {
            BTreeSet::new()
        };
        let mut focus = None;
        for (index, rect) in drag.visited {
            if bounds.intersect(rect).is_positive() {
                selection.insert(index);
                focus = Some(index);
            }
        }
        Some((selection, focus))
    }
}

impl Browser {
    pub(super) fn finish_grid_selection(&mut self, ui: &Ui, viewport: Rect, offset: Vec2) {
        #[cfg(windows)]
        let file_drag = self.file_drag_enabled() && self.file_action_ready();
        #[cfg(not(windows))]
        let file_drag = false;
        if let Some((selection, focus)) =
            self.grid_selection
                .finish(ui, viewport, offset, &self.selected, file_drag)
        {
            self.selected = selection;
            self.preview = focus
                .or_else(|| self.preview.filter(|index| self.selected.contains(index)))
                .or_else(|| self.selected.last().copied());
            self.anchor = self.preview;
            self.category_input.clear();
            self.prioritize_view();
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_selection_adds_visible_intersections_and_keeps_the_starting_selection() {
        let ctx = Context::default();
        let mut selection = Selection::default();
        let origin = pos2(20.0, 25.0);
        let end = pos2(235.0, 112.0);
        let viewport = Rect::from_min_size(pos2(0.0, 0.0), vec2(420.0, 285.0));
        let existing = BTreeSet::from([8]);
        let modifiers = egui::Modifiers::COMMAND;
        let mut result = None;
        let mut frame = |time, events| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(viewport),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    selection.begin(true);
                    selection.record(
                        Some(3),
                        Rect::from_min_max(pos2(40.0, 50.0), pos2(114.0, 125.0)),
                    );
                    selection.record(
                        Some(4),
                        Rect::from_min_max(pos2(125.0, 50.0), pos2(208.0, 125.0)),
                    );
                    selection.record(
                        Some(6),
                        Rect::from_min_max(pos2(246.0, 50.0), pos2(336.0, 125.0)),
                    );
                    if let Some(value) = selection.finish(ui, viewport, Vec2::ZERO, &existing, true)
                    {
                        result = Some(value);
                    }
                },
            );
        };
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            modifiers,
            button: egui::PointerButton::Primary,
        };
        frame(
            0.0,
            vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::PointerMoved(origin),
            ],
        );
        frame(0.1, vec![press(origin, true)]);
        frame(0.2, vec![egui::Event::PointerMoved(end)]);
        frame(0.3, vec![press(end, false)]);
        assert_eq!(result, Some((BTreeSet::from([3, 4, 8]), Some(4))));
    }
}
