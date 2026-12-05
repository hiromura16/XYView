use super::*;
use crate::settings::{
    GridAlignment, GridFrame, GridOptions, GridStyle, MAX_TILE_COLUMNS, MAX_TILE_WIDTH,
    MIN_TILE_WIDTH, TileSizing,
};

pub(super) struct Geometry {
    pub columns: usize,
    pub gap: f32,
    pub width: f32,
    pub height: f32,
    alignment: GridAlignment,
}

impl Geometry {
    pub fn row_offset(&self, available: f32, tile_width: f32, count: usize) -> f32 {
        if self.alignment == GridAlignment::Left {
            return 0.0;
        }
        let spare = (available - tile_width - self.gap * count.saturating_sub(1) as f32).max(0.0);
        if self.alignment == GridAlignment::Center {
            spare / 2.0
        } else {
            spare
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct TilePaint {
    pub frame: GridFrame,
    pub background: Option<Color32>,
}

impl TilePaint {
    pub fn framed(self, automatic: bool) -> bool {
        match self.frame {
            GridFrame::Automatic => automatic,
            GridFrame::None => false,
            GridFrame::Thin => true,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct TileContent {
    pub photo_grid: bool,
    pub name: bool,
    pub marks: bool,
    pub kind: bool,
}

impl TileContent {
    pub fn caption_height(self) -> f32 {
        if self.name || self.marks { 22.0 } else { 0.0 }
    }
}

fn geometry(
    available: f32,
    desired_width: f32,
    options: GridOptions,
    content: TileContent,
) -> Geometry {
    let requested = desired_width.clamp(MIN_TILE_WIDTH, MAX_TILE_WIDTH);
    let gap = if options.style == GridStyle::Tight {
        0.0
    } else {
        options.gap.clamp(0.0, 28.0)
    };
    let (columns, width) = match options.sizing {
        TileSizing::Size => {
            let width = requested.min(available);
            ((((available + gap) / (width + gap)) as usize).max(1), width)
        }
        TileSizing::Columns => {
            let capacity = (((available + gap) / (36.0 + gap)) as usize).max(1);
            let columns = options.columns.clamp(1, MAX_TILE_COLUMNS).min(capacity);
            let width = (available - (columns - 1) as f32 * gap) / columns as f32;
            (columns, width)
        }
    };
    let height = if content.photo_grid {
        width
    } else {
        width.mul_add(0.74, 6.0 + content.caption_height())
    };
    Geometry {
        columns,
        gap,
        width,
        height,
        alignment: options.alignment,
    }
}

impl Browser {
    pub(super) fn pause_large_thumbnails(&mut self) {
        if let Some(pool) = &self.large_thumb_decode {
            pool.prioritize([]);
            self.large_thumbs.clear();
        }
    }

    pub(super) fn request_large_thumbnails(
        &mut self,
        ctx: &Context,
        width: f32,
        visible: std::ops::Range<usize>,
    ) {
        if width * ctx.pixels_per_point() < 260.0 || !self.enabled(Feature::LargeThumbnails) {
            self.pause_large_thumbnails();
            return;
        }
        let visible = &self.order[visible];
        self.large_thumbs.retain(|index, _| visible.contains(index));
        let jobs: Vec<_> = visible
            .iter()
            .copied()
            .filter(|index| {
                self.photos[*index].is_visual()
                    && self.thumbs.get(index).is_some_and(Option::is_some)
                    && !self.large_thumbs.contains_key(index)
            })
            .map(|index| self.job(index))
            .collect();
        if !jobs.is_empty() || self.large_thumb_decode.is_some() {
            self.large_thumb_decode
                .get_or_insert_with(|| Pool::new(1, photos::PoolKind::LargeThumbnails, None, ctx))
                .prioritize(jobs);
        }
    }

    pub(super) fn thumbnail_options(&mut self, ui: &mut Ui) {
        let Some(mode) = self.effective_mode() else {
            return;
        };
        if mode == ViewMode::Details {
            return;
        }
        let allow_size = self.enabled(Feature::TileSize);
        if mode == ViewMode::ThumbnailDetails {
            if allow_size {
                let response = ui.add(
                    egui::Slider::new(
                        &mut self.settings.detail_thumbnail_edge,
                        crate::settings::MIN_DETAIL_THUMBNAIL_EDGE
                            ..=crate::settings::MAX_DETAIL_THUMBNAIL_EDGE,
                    )
                    .integer()
                    .text("画像サイズ"),
                );
                self.keyboard_editing |=
                    response.has_focus() && ui.ctx().egui_wants_keyboard_input();
                if response.drag_stopped() || response.changed() && !response.dragged() {
                    self.persist();
                }
            }
            return;
        }
        let allow_columns = mode == ViewMode::Grid && self.enabled(Feature::TileColumns);
        let allow_style = mode == ViewMode::Grid && self.enabled(Feature::GridStyles);
        let allow_caption = self.enabled(Feature::TileCaptions);
        let align = mode == ViewMode::Grid && self.enabled(Feature::GridAlignment);
        let frame = mode == ViewMode::Grid && self.enabled(Feature::GridFrames);
        let background = mode == ViewMode::Grid && self.enabled(Feature::GridBackground);
        let mut save = false;
        if mode == ViewMode::Filmstrip && self.enabled(Feature::FilmstripOrientation) {
            let initial = self.settings.filmstrip_direction;
            egui::ComboBox::from_id_salt("filmstrip-direction")
                .selected_text(initial.label())
                .show_ui(ui, |ui| {
                    for direction in FilmstripDirection::CHOICES {
                        ui.selectable_value(
                            &mut self.settings.filmstrip_direction,
                            direction,
                            direction.label(),
                        );
                    }
                });
            save |= initial != self.settings.filmstrip_direction;
        }
        if allow_columns && allow_size {
            let previous = self.settings.grid.sizing;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.settings.grid.sizing, TileSizing::Size, "固定幅");
                ui.selectable_value(&mut self.settings.grid.sizing, TileSizing::Columns, "列数");
            });
            save |= previous != self.settings.grid.sizing;
        }
        if allow_columns && self.thumbnail_sizing() == TileSizing::Columns {
            let response = ui.scope(|ui| {
                ui.spacing_mut().slider_width = 150.0;
                ui.add(egui::Slider::new(&mut self.settings.grid.columns, 1..=MAX_TILE_COLUMNS).suffix(" 枚"))
                    .on_hover_text("1行に並べる枚数。ペインが狭いときは、サムネイルを押せる幅に合わせて減らします。")
            }).inner;
            self.keyboard_editing |= response.has_focus() && ui.ctx().egui_wants_keyboard_input();
            save |= response.drag_stopped() || response.changed() && !response.dragged();
        } else if allow_size {
            let response = ui
                .scope(|ui| {
                    ui.spacing_mut().slider_width = 150.0;
                    ui.add(
                        egui::Slider::new(
                            &mut self.settings.tile_width,
                            MIN_TILE_WIDTH..=MAX_TILE_WIDTH,
                        )
                        .integer()
                        .logarithmic(true)
                        .suffix(" px"),
                    )
                    .on_hover_text("サムネイルの幅。表示中のペインに収まる大きさまで表示します。")
                })
                .inner;
            self.keyboard_editing |= response.has_focus() && ui.ctx().egui_wants_keyboard_input();
            save |= response.drag_stopped() || response.changed() && !response.dragged();
        }
        if allow_style || allow_caption || align || frame || background {
            ui.menu_button(
                if mode == ViewMode::Filmstrip {
                    "表示する項目"
                } else {
                    "写真グリッド"
                },
                |ui| {
                    let grid = &mut self.settings.grid;
                    if allow_style {
                        let previous = grid.style;
                        for (style, name) in [
                            (GridStyle::Cards, "通常"),
                            (GridStyle::Natural, "元の比率"),
                            (GridStyle::Square, "正方形"),
                            (GridStyle::Tight, "隙間なし"),
                        ] {
                            ui.selectable_value(&mut grid.style, style, name);
                        }
                        save |= grid.style != previous;
                        if grid.style != GridStyle::Tight {
                            let response = ui.add(
                                egui::Slider::new(&mut grid.gap, 0.0..=28.0)
                                    .integer()
                                    .text("隙間"),
                            );
                            save |= response.changed();
                        }
                    }
                    if align || frame || background {
                        if allow_style {
                            ui.separator();
                        }
                        if align {
                            ui.horizontal(|ui| {
                                ui.label("行揃え");
                                let previous = grid.alignment;
                                ui.selectable_value(&mut grid.alignment, GridAlignment::Left, "左");
                                ui.selectable_value(
                                    &mut grid.alignment,
                                    GridAlignment::Center,
                                    "中央",
                                );
                                ui.selectable_value(
                                    &mut grid.alignment,
                                    GridAlignment::Right,
                                    "右",
                                );
                                save |= previous != grid.alignment;
                            });
                        }
                        if frame {
                            ui.horizontal(|ui| {
                                ui.label("枠線");
                                let previous = grid.frame;
                                ui.selectable_value(&mut grid.frame, GridFrame::Automatic, "標準");
                                ui.selectable_value(&mut grid.frame, GridFrame::None, "なし");
                                ui.selectable_value(&mut grid.frame, GridFrame::Thin, "細い枠");
                                save |= previous != grid.frame;
                            });
                        }
                        if background {
                            ui.horizontal(|ui| {
                                let mut custom = grid.background.is_some();
                                if ui.checkbox(&mut custom, "画像枠の背景色").changed() {
                                    grid.background = custom.then_some([34, 39, 48]);
                                    save = true;
                                }
                                if let Some(color) = &mut grid.background {
                                    save |= ui.color_edit_button_srgb(color).changed();
                                }
                            });
                        }
                    }
                    if allow_caption {
                        if allow_style || align || frame || background {
                            ui.separator();
                        }
                        save |= ui.checkbox(&mut grid.name, "ファイル名").changed();
                        save |= ui.checkbox(&mut grid.marks, "評価・色・チェック").changed();
                        save |= ui.checkbox(&mut grid.kind, "RAW・動画の印").changed();
                        if ui.button("写真だけ").clicked() {
                            grid.name = false;
                            grid.marks = false;
                            grid.kind = false;
                            save = true;
                            ui.close();
                        }
                    }
                },
            );
        }
        if save {
            self.persist();
        }
    }

    pub(super) fn thumbnail_grid(&self, available: f32) -> Geometry {
        let mut options = self.settings.grid;
        options.sizing = self.thumbnail_sizing();
        options.style = self.grid_style();
        if !self.enabled(Feature::GridStyles) {
            options.gap = GridOptions::default().gap;
        }
        if !self.enabled(Feature::GridAlignment) {
            options.alignment = GridAlignment::Left;
        }
        let size = self.settings.tile_width;
        // Decide height using the actual tile width so very narrow tiles keep the whole row compact.
        let representative = geometry(
            available,
            size,
            options,
            self.tile_content(vec2(size, size)),
        );
        geometry(
            available,
            size,
            options,
            self.tile_content(vec2(representative.width, representative.width)),
        )
    }

    pub(super) fn thumbnail_sizing(&self) -> TileSizing {
        if !self.enabled(Feature::TileColumns) {
            TileSizing::Size
        } else if !self.enabled(Feature::TileSize) {
            TileSizing::Columns
        } else {
            self.settings.grid.sizing
        }
    }

    pub(super) fn grid_paint(&self) -> TilePaint {
        let options = self.settings.grid;
        TilePaint {
            frame: if self.enabled(Feature::GridFrames) {
                options.frame
            } else {
                GridFrame::Automatic
            },
            background: options
                .background
                .filter(|_| self.enabled(Feature::GridBackground))
                .map(|[r, g, b]| Color32::from_rgb(r, g, b)),
        }
    }

    pub(super) fn tile_content(&self, size: Vec2) -> TileContent {
        let flags = if self.enabled(Feature::TileCaptions) {
            self.settings.grid
        } else {
            GridOptions::default()
        };
        let photo_grid = self.grid_style() != GridStyle::Cards;
        let space = size.x >= 46.0;
        TileContent {
            photo_grid,
            name: flags.name && space,
            marks: flags.marks && space,
            kind: flags.kind && size.x >= 58.0,
        }
    }

    pub(super) fn grid_style(&self) -> GridStyle {
        if self.effective_mode() == Some(ViewMode::Grid) && self.enabled(Feature::GridStyles) {
            self.settings.grid.style
        } else {
            GridStyle::Cards
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_width_and_column_count_use_independent_values() {
        let context = Context::default();
        let state = tempfile::tempdir().unwrap();
        let mut browser = Browser::with_state(&context, None, Some(state.path().to_owned()));
        browser.settings.grid.style = GridStyle::Tight;
        browser.settings.tile_width = 120.0;
        browser.settings.grid.columns = 3;
        browser.settings.grid.sizing = TileSizing::Columns;
        let columns = browser.thumbnail_grid(720.0);
        assert_eq!((columns.columns, columns.width), (3, 240.0));

        browser.settings.grid.sizing = TileSizing::Size;
        let fixed = browser.thumbnail_grid(720.0);
        assert_eq!((fixed.columns, fixed.width), (6, 120.0));

        browser.settings.set(Feature::TileSize, false);
        assert!(browser.thumbnail_sizing() == TileSizing::Columns);
        browser.settings.set(Feature::TileSize, true);
        assert!(browser.thumbnail_sizing() == TileSizing::Size);
        assert_eq!(browser.settings.grid.columns, 3);
    }

    #[test]
    fn selected_sizes_and_counts_fill_the_requested_geometry() {
        let normal = TileContent {
            photo_grid: false,
            name: true,
            marks: false,
            kind: true,
        };
        let options = GridOptions::default();
        let small = geometry(760.0, 48.0, options, normal);
        let big = geometry(760.0, 768.0, options, normal);
        assert!(small.columns > big.columns);
        assert_eq!(small.width, 48.0);
        assert_eq!((big.columns, big.width), (1, 760.0));
        let options = GridOptions {
            sizing: TileSizing::Columns,
            columns: 5,
            style: GridStyle::Tight,
            ..options
        };
        let photo = TileContent {
            photo_grid: true,
            name: false,
            marks: false,
            kind: false,
        };
        let dense = geometry(750.0, 152.0, options, photo);
        assert_eq!(
            (dense.columns, dense.width, dense.height, dense.gap),
            (5, 150.0, 150.0, 0.0)
        );
        let thin = geometry(100.0, 152.0, options, photo);
        assert_eq!((thin.columns, thin.width), (2, 50.0));
    }

    #[test]
    fn thumbnail_appearance_uses_old_defaults_and_aligns_partial_rows() {
        let old: GridOptions = serde_json::from_str(r#"{"style":"Square","columns":4}"#).unwrap();
        assert_eq!(old.background, None);
        assert!(old.frame == GridFrame::Automatic);
        let content = TileContent {
            photo_grid: true,
            name: false,
            marks: false,
            kind: false,
        };
        for (alignment, expected) in [
            (GridAlignment::Left, 0.0),
            (GridAlignment::Center, 195.0),
            (GridAlignment::Right, 390.0),
        ] {
            let layout = geometry(
                600.0,
                100.0,
                GridOptions {
                    gap: 10.0,
                    alignment,
                    ..old
                },
                content,
            );
            assert_eq!(layout.row_offset(600.0, 200.0, 2), expected);
            assert_eq!(layout.row_offset(600.0, 590.0, 2), 0.0);
        }
        assert!(TilePaint::default().framed(true));
        assert!(!TilePaint::default().framed(false));
        assert!(
            !TilePaint {
                frame: GridFrame::None,
                ..Default::default()
            }
            .framed(true)
        );
        assert!(
            TilePaint {
                frame: GridFrame::Thin,
                ..Default::default()
            }
            .framed(false)
        );
    }
}
