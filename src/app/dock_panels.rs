use super::*;
use egui_tiles::{
    Behavior, EditAction, SimplificationOptions, TabState, Tile, TileId, Tiles, UiResponse,
};

impl Browser {
    pub(super) fn dock_enabled(&self) -> bool {
        self.enabled(Feature::Layouts)
            && self.enabled(Feature::DockPanels)
            && self.settings.layout == LayoutMode::Custom
    }

    pub(super) fn dock_panels(&mut self, ui: &mut Ui) {
        let mut layout = self
            .dock_layout
            .take()
            .unwrap_or_else(|| PanelLayout::valid_or_default(self.settings.panel_layout.as_ref()));
        layout.set_visibility(|pane| match pane {
            Pane::Gallery => true,
            Pane::Navigation => {
                self.navigation_available() && !self.settings.dock_navigation_hidden
            }
            Pane::Preview => self.enabled(Feature::Preview) && !self.filmstrip_preview_visible(),
            Pane::Information => self.enabled(Feature::Info),
            Pane::Histogram => self.histogram_visible(),
            Pane::Marks => self.can_mark(),
        });
        let focused = self
            .dock_focus
            .take()
            .is_some_and(|pane| layout.activate(pane));
        let previous = self.dock_visible;
        self.dock_visible = layout.active();
        let mut behavior = DockUi {
            browser: self,
            edited: focused,
            close: None,
        };
        layout.tree.ui(&mut behavior, ui);
        let DockUi { edited, close, .. } = behavior;
        let visible = layout.active();
        self.dock_visible = visible;
        if edited {
            self.settings.panel_layout = Some(layout.clone());
            let delay = Duration::from_millis(350);
            self.dock_save_at = Some(Instant::now() + delay);
            ui.ctx().request_repaint_after(delay);
        }
        self.dock_layout = Some(layout);

        if let Some(pane) = close {
            self.close_dock_pane(pane, ui.ctx());
        }
        if visible != previous {
            self.prioritize_view();
        }
        if !visible.contains(Pane::Information) {
            self.stop_basic_properties();
        }
        if !visible.contains(Pane::Gallery) {
            self.pause_photo_thumbnails();
            self.video_thumbs.prioritize([]);
            self.raw_thumbs.prioritize([]);
            self.pause_large_thumbnails();
            self.folder_covers.pause();
        }
    }

    fn close_dock_pane(&mut self, pane: Pane, ctx: &Context) {
        let feature = match pane {
            Pane::Gallery => return,
            Pane::Navigation => {
                self.settings.dock_navigation_hidden = true;
                self.persist();
                ctx.request_repaint();
                return;
            }
            Pane::Preview => Feature::Preview,
            Pane::Information => Feature::Info,
            Pane::Marks => Feature::InspectorMarks,
            Pane::Histogram => {
                self.settings.histogram_visible = false;
                self.persist();
                ctx.request_repaint();
                return;
            }
        };
        self.update_features(ctx, &[(feature, false)]);
    }
}

struct DockUi<'a> {
    browser: &'a mut Browser,
    edited: bool,
    close: Option<Pane>,
}

impl Behavior<Pane> for DockUi<'_> {
    fn pane_ui(&mut self, ui: &mut Ui, _id: TileId, pane: &mut Pane) -> UiResponse {
        let mut area = ui.available_rect_before_wrap();
        area = area.intersect(ui.clip_rect());
        ui.set_clip_rect(area);
        match pane {
            Pane::Gallery => self.browser.gallery_pane(ui),
            Pane::Navigation => self.browser.dock_navigation_pane(ui),
            pane => {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| self.browser.inspector_content(ui, Some(*pane)));
            }
        }
        UiResponse::None
    }

    fn tab_title_for_pane(&mut self, pane: &Pane) -> egui::WidgetText {
        pane.label().into()
    }

    fn is_tab_closable(&self, tiles: &Tiles<Pane>, id: TileId) -> bool {
        matches!(tiles.get(id), Some(Tile::Pane(pane)) if *pane != Pane::Gallery)
    }

    fn on_tab_close(&mut self, tiles: &mut Tiles<Pane>, id: TileId) -> bool {
        if let Some(Tile::Pane(pane)) = tiles.get(id) {
            self.close = Some(*pane);
        }
        // Hiding a pane keeps its place for reopening it from the View menu.
        false
    }

    fn tab_bar_height(&self, _: &egui::Style) -> f32 {
        27.0
    }

    fn tab_bg_color(
        &self,
        _: &egui::Visuals,
        _: &Tiles<Pane>,
        _: TileId,
        tab: &TabState,
    ) -> Color32 {
        if tab.active {
            tile_fill()
        } else {
            chrome_fill()
        }
    }

    fn is_container_resizable(&self, _: &Tiles<Pane>, _: TileId) -> bool {
        self.browser.enabled(Feature::Resizable)
    }

    fn min_size(&self) -> f32 {
        92.0
    }

    fn preview_dragged_panes(&self) -> bool {
        false
    }

    #[cfg(test)]
    fn on_tab_button(
        &mut self,
        tiles: &mut Tiles<Pane>,
        id: TileId,
        response: egui::Response,
    ) -> egui::Response {
        if let Some(Tile::Pane(pane)) = tiles.get(id) {
            response.ctx.data_mut(|data| {
                data.insert_temp(
                    egui::Id::unique(("test dock tab", *pane as u8)),
                    response.rect,
                );
            });
        }
        response
    }

    fn simplification_options(&self) -> SimplificationOptions {
        SimplificationOptions {
            all_panes_must_have_tabs: true,
            ..Default::default()
        }
    }

    fn on_edit(&mut self, action: EditAction) {
        self.edited |= action != EditAction::TileDragged;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(app: &mut Browser, ctx: &Context, time: f64, events: Vec<egui::Event>) {
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 720.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| app.browser_panels(ui),
        );
    }

    fn tab(ctx: &Context, pane: Pane) -> Rect {
        ctx.data_mut(|data| data.get_temp(egui::Id::unique(("test dock tab", pane as u8))))
            .unwrap()
    }

    fn parent(app: &Browser, pane: Pane) -> TileId {
        let layout = app.dock_layout.as_ref().unwrap();
        layout.tree.tiles.parent_of(layout.tile(pane)).unwrap()
    }

    fn drag(app: &mut Browser, ctx: &Context, from: egui::Pos2, to: egui::Pos2, time: f64) {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(app, ctx, time, vec![egui::Event::PointerMoved(from)]);
        frame(app, ctx, time + 0.01, vec![button(from, true)]);
        frame(app, ctx, time + 0.04, vec![egui::Event::PointerMoved(to)]);
        frame(app, ctx, time + 0.1, vec![]);
        frame(app, ctx, time + 0.2, vec![button(to, false)]);
        frame(app, ctx, time + 0.3, vec![]);
    }

    #[test]
    fn tabs_can_be_grouped_split_hidden_and_restored_on_restart() {
        let fixture = tempfile::tempdir().unwrap();
        let state = fixture.path().join("settings.json");
        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(state.clone()));
        app.settings.layout = LayoutMode::Custom;
        frame(&mut app, &ctx, 0.0, vec![]);
        frame(&mut app, &ctx, 0.1, vec![]);
        assert_ne!(parent(&app, Pane::Preview), parent(&app, Pane::Information));

        let preview = tab(&ctx, Pane::Preview).center();
        let info = tab(&ctx, Pane::Information);
        drag(
            &mut app,
            &ctx,
            preview,
            info.right_center() - vec2(16.0, 0.0),
            1.0,
        );
        assert_eq!(parent(&app, Pane::Preview), parent(&app, Pane::Information));

        let preview = tab(&ctx, Pane::Preview).center();
        let gallery = app.dock_layout.as_ref().unwrap();
        let area = gallery
            .tree
            .tiles
            .rect(gallery.tile(Pane::Gallery))
            .unwrap();
        drag(
            &mut app,
            &ctx,
            preview,
            egui::pos2(area.center().x, area.bottom() - 8.0),
            2.0,
        );
        let split = parent(&app, Pane::Preview);
        assert_ne!(split, parent(&app, Pane::Information));
        assert!(app.dock_visible.contains(Pane::Preview));
        assert!(app.dock_visible.contains(Pane::Gallery));

        app.close_dock_pane(Pane::Preview, &ctx);
        frame(&mut app, &ctx, 3.0, vec![]);
        assert!(!app.dock_visible.contains(Pane::Preview));
        drop(app);

        let ctx = Context::default();
        let mut app = Browser::with_state(&ctx, None, Some(state));
        frame(&mut app, &ctx, 0.0, vec![]);
        assert_eq!(parent(&app, Pane::Preview), split);
        assert!(!app.dock_visible.contains(Pane::Preview));
        app.update_features(&ctx, &[(Feature::Preview, true)]);
        frame(&mut app, &ctx, 1.0, vec![]);
        assert_eq!(parent(&app, Pane::Preview), split);
        assert!(app.dock_visible.contains(Pane::Preview));
    }
}
