#[cfg(windows)]
use std::collections::BTreeSet;

use eframe::egui::Rect;

use crate::settings::ViewMode;

#[derive(Clone, Copy)]
struct VisibleFile {
    index: usize,
    inset: f32,
}

#[derive(Default)]
pub(super) struct ViewportAnchor {
    layout: Option<(ViewMode, bool)>,
    visible: Vec<VisibleFile>,
    pending: Option<((ViewMode, bool), VisibleFile)>,
}

impl ViewportAnchor {
    pub(super) fn begin(&mut self, mode: ViewMode, horizontal: bool) {
        self.layout = Some((mode, horizontal));
        self.visible.clear();
    }

    pub(super) fn record(&mut self, index: usize, rect: Rect, clip: Rect) {
        let (start, end, viewport) = if self.layout.is_some_and(|(_, horizontal)| horizontal) {
            (rect.left(), rect.right(), clip.x_range())
        } else {
            (rect.top(), rect.bottom(), clip.y_range())
        };
        if start < viewport.max && end > viewport.min {
            self.visible.push(VisibleFile {
                index,
                inset: start - viewport.min,
            });
        }
    }

    #[cfg(windows)]
    pub(super) fn before_deletion(&mut self, order: &[usize], removed: &BTreeSet<usize>) {
        let Some(layout) = self.layout else { return };
        let Some(first) = self.visible.first() else {
            return;
        };
        let retained = self
            .visible
            .iter()
            .find(|file| !removed.contains(&file.index))
            .copied();
        let nearby = || {
            let position = order.iter().position(|&index| index == first.index)?;
            let index = order[position..]
                .iter()
                .chain(order[..position].iter().rev())
                .copied()
                .find(|index| !removed.contains(index))?;
            Some(VisibleFile {
                index,
                inset: first.inset,
            })
        };
        self.pending = retained.or_else(nearby).map(|file| (layout, file));
    }

    pub(super) fn restore(&mut self, order: &[usize]) -> Option<(usize, f32)> {
        let (layout, file) = self.pending.take()?;
        if Some(layout) != self.layout {
            return None;
        }
        let position = order.iter().position(|&index| index == file.index)?;
        Some((position, file.inset))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::app::*;

    #[test]
    fn deleting_from_a_scrolled_gallery_keeps_a_surviving_file_in_view() {
        use crate::settings::{FilmstripDirection, GridStyle};
        for (mode, style, horizontal) in [
            (ViewMode::Grid, GridStyle::Natural, false),
            (ViewMode::Grid, GridStyle::Square, false),
            (ViewMode::Details, GridStyle::Natural, false),
            (ViewMode::ThumbnailDetails, GridStyle::Natural, false),
            (ViewMode::Filmstrip, GridStyle::Natural, true),
            (ViewMode::Filmstrip, GridStyle::Natural, false),
        ] {
            let ctx = Context::default();
            let root = tempfile::tempdir().unwrap();
            let state = root.path().join("state");
            let mut app = Browser::with_state(&ctx, None, Some(state));
            app.settings.mode = mode;
            app.settings.filmstrip_direction = if horizontal {
                FilmstripDirection::Horizontal
            } else {
                FilmstripDirection::Vertical
            };
            app.settings.grid.style = style;
            app.settings.tile_width = 170.0;
            let texture = ctx.load_texture(
                "portrait",
                egui::ColorImage::filled([30, 150], accent_color()),
                egui::TextureOptions::LINEAR,
            );
            for index in 0..126 {
                let name = format!("{index:03}.png");
                app.photos.push(Photo {
                    path: Arc::from(root.path().join(&name)),
                    name: name.clone(),
                    search_name: name,
                    video: false,
                    raw: false,
                    pdf: false,
                    hdr: None,
                    extra: None,
                });
                app.thumbs.insert(index, Some(texture.clone()));
            }
            app.order = (0..app.photos.len()).collect();
            let frame = |app: &mut Browser, events| {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(820.0, 560.0))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        app.update_shortcuts(ui.ctx());
                        app.gallery(ui, 820.0);
                    },
                );
                ctx.tessellate(output.shapes, output.pixels_per_point)
                    .iter()
                    .any(|clipped| {
                        matches!(&clipped.primitive, egui::epaint::Primitive::Mesh(mesh)
                        if mesh.texture_id == texture.id()
                            && mesh.calc_bounds().intersect(clipped.clip_rect).is_positive())
                    })
            };
            for index in [0, 8, 16, 24, 32, 40, 48] {
                app.scroll_anchor.pending =
                    Some(((mode, horizontal), VisibleFile { index, inset: -7.0 }));
                frame(&mut app, vec![]);
                frame(&mut app, vec![]);
            }
            let files = &app.scroll_anchor.visible;
            let deleted = files[0].index;
            assert!(deleted >= 44, "view must be scrolled before deletion");
            let retained = files[1];
            let path = app.photos[deleted].path.to_path_buf();
            std::fs::write(&path, b"photo to quarantine").unwrap();
            let position = app
                .order
                .iter()
                .position(|&index| index == deleted)
                .unwrap();
            app.pick(position, egui::Modifiers::NONE);
            let events = [true, false].map(|pressed| egui::Event::Key {
                key: Key::Delete,
                physical_key: Some(Key::Delete),
                modifiers: egui::Modifiers::NONE,
                pressed,
                repeat: false,
            });
            let painted_while_pending = frame(&mut app, events.into());
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.order.contains(&deleted) && Instant::now() < deadline {
                app.file_actions_update(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!path.exists());
            assert!(!app.order.contains(&deleted));
            assert!(app.selected.contains(&retained.index));
            let painted_after_delete = frame(&mut app, vec![]);
            frame(&mut app, vec![]);
            if mode != ViewMode::Details {
                assert!(
                    painted_while_pending && painted_after_delete,
                    "{mode:?}: the gallery stopped painting its remaining thumbnails during deletion"
                );
            }
            let current = app
                .scroll_anchor
                .visible
                .iter()
                .find(|file| file.index == retained.index)
                .unwrap_or_else(|| panic!("{mode:?}: surviving file left the viewport"));
            assert!(
                (current.inset - retained.inset).abs() <= 24.0,
                "{mode:?}: expected inset {}, actual {}",
                retained.inset,
                current.inset
            );
        }
    }
}
