use super::*;

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Back,
    Forward,
    Up,
    Folder,
    Favorite,
    Category,
    Album,
    Catalog,
    Search,
    Clear,
    Trash,
    Play,
    Down,
    Grid,
    Filmstrip,
    Details,
    ThumbnailDetails,
    Columns,
    Photo,
    Filter,
    Size,
    Refresh,
    External,
    More,
}

impl Icon {
    pub fn paint(self, painter: &egui::Painter, center: egui::Pos2, color: Color32) {
        self.paint_scaled(painter, center, color, 1.0);
    }

    pub fn paint_scaled(
        self,
        painter: &egui::Painter,
        center: egui::Pos2,
        color: Color32,
        scale: f32,
    ) {
        let point = |x, y| center + vec2(x, y) * scale;
        let stroke = Stroke::new(1.45 * scale, color);
        let line = |points: &[(f32, f32)]| {
            painter.add(egui::Shape::line(
                points.iter().map(|&(x, y)| point(x, y)).collect(),
                stroke,
            ))
        };
        let rectangle = |a: (f32, f32), b: (f32, f32), radius| {
            painter.rect_stroke(
                Rect::from_min_max(point(a.0, a.1), point(b.0, b.1)),
                radius,
                stroke,
                StrokeKind::Middle,
            );
        };
        match self {
            Self::Back | Self::Forward | Self::Up => {
                let transform = |(x, y): (f32, f32)| match self {
                    Self::Forward => (-x, y),
                    Self::Up => (y, x),
                    _ => (x, y),
                };
                line(&[(-1.0, -5.5), (-6.5, 0.0), (-1.0, 5.5)].map(transform));
                line(&[(-6.5, 0.0), (6.5, 0.0)].map(transform));
            }
            Self::Folder => {
                line(&[
                    (-7.0, 5.5),
                    (-7.0, -5.5),
                    (-2.0, -5.5),
                    (0.0, -3.5),
                    (7.0, -3.5),
                    (7.0, 5.5),
                    (-7.0, 5.5),
                ]);
                line(&[(-7.0, -0.7), (7.0, -0.7)]);
            }
            Self::Favorite => {
                let mut points = Vec::with_capacity(11);
                for index in 0_u8..=10 {
                    let angle = f32::from(index) * std::f32::consts::TAU / 10.0
                        - std::f32::consts::FRAC_PI_2;
                    let radius = if index % 2 == 0 { 7.8 } else { 3.6 };
                    points.push((angle.cos() * radius, angle.sin() * radius));
                }
                line(&points);
            }
            Self::Category => {
                line(&[
                    (-7.0, -6.0),
                    (-0.8, -6.0),
                    (7.0, 1.8),
                    (1.7, 7.0),
                    (-7.0, -1.7),
                    (-7.0, -6.0),
                ]);
                painter.circle_filled(point(-3.6, -3.0), 1.1, color);
            }
            Self::Album => {
                rectangle((-5.0, -4.0), (7.5, 6.5), 1.5);
                line(&[(-7.5, 4.0), (-7.5, -6.5), (5.0, -6.5)]);
                line(&[(-3.5, 4.0), (0.0, 0.9), (2.0, 2.3), (4.0, 0.4), (6.0, 2.2)]);
            }
            Self::Catalog => {
                rectangle((-6.0, -6.5), (6.0, 6.5), 1.6);
                line(&[(-2.5, -6.0), (-2.5, 6.0)]);
                line(&[(0.0, -2.5), (3.6, -2.5)]);
                line(&[(0.0, 1.2), (3.6, 1.2)]);
            }
            Self::Search => {
                painter.circle_stroke(point(-1.6, -1.6), 4.7, stroke);
                line(&[(1.9, 1.9), (6.5, 6.5)]);
            }
            Self::Trash => {
                line(&[(-6.5, -4.5), (6.5, -4.5)]);
                line(&[(-3.0, -4.5), (-3.0, -6.5), (3.0, -6.5), (3.0, -4.5)]);
                line(&[(-5.0, -4.5), (-4.0, 6.0), (4.0, 6.0), (5.0, -4.5)]);
                line(&[(-1.5, -2.0), (-1.5, 3.5)]);
                line(&[(1.5, -2.0), (1.5, 3.5)]);
            }
            Self::Clear => {
                line(&[(-4.0, -4.0), (4.0, 4.0)]);
                line(&[(-4.0, 4.0), (4.0, -4.0)]);
            }
            Self::Play => {
                painter.add(egui::Shape::convex_polygon(
                    vec![point(-4.5, -7.0), point(7.0, 0.0), point(-4.5, 7.0)],
                    color,
                    Stroke::NONE,
                ));
            }
            Self::Down => {
                line(&[(-4.0, -2.0), (0.0, 2.0), (4.0, -2.0)]);
            }
            Self::Grid => {
                for y in [-6.5, 1.1] {
                    for x in [-6.5, 1.1] {
                        rectangle((x, y), (x + 5.4, y + 5.4), 0.9);
                    }
                }
            }
            Self::Filmstrip => {
                rectangle((-7.0, -5.0), (7.0, 5.0), 1.3);
                line(&[(-2.4, -4.4), (-2.4, 4.4)]);
                line(&[(2.4, -4.4), (2.4, 4.4)]);
            }
            Self::Details => {
                for y in [-5.0, 0.0, 5.0] {
                    painter.circle_filled(point(-6.0, y), 1.1, color);
                    line(&[(-2.6, y), (6.7, y)]);
                }
            }
            Self::ThumbnailDetails => {
                for y in [-7.0, 1.0] {
                    rectangle((-7.0, y), (-1.8, y + 5.5), 0.9);
                    line(&[(1.0, y + 1.3), (7.0, y + 1.3)]);
                    line(&[(1.0, y + 4.2), (5.0, y + 4.2)]);
                }
            }
            Self::Columns => {
                rectangle((-7.0, -5.6), (7.0, 5.6), 1.2);
                line(&[(-2.0, -5.2), (-2.0, 5.2)]);
                line(&[(2.5, -5.2), (2.5, 5.2)]);
            }
            Self::Photo => {
                rectangle((-7.0, -5.5), (7.0, 5.5), 1.1);
                painter.circle_filled(point(3.1, -2.4), 1.1, color);
                line(&[
                    (-5.6, 3.3),
                    (-2.3, -0.8),
                    (1.1, 3.3),
                    (3.5, 0.9),
                    (5.6, 3.3),
                ]);
            }
            Self::Filter => {
                line(&[
                    (-7.0, -6.0),
                    (7.0, -6.0),
                    (2.1, -0.1),
                    (2.1, 5.8),
                    (-2.1, 4.0),
                    (-2.1, -0.1),
                    (-7.0, -6.0),
                ]);
            }
            Self::Size => {
                rectangle((-6.5, -6.5), (6.5, 6.5), 1.3);
                line(&[(-3.4, 2.7), (3.4, -2.7)]);
                line(&[(-3.4, -0.6), (-3.4, 2.7), (0.0, 2.7)]);
                line(&[(0.0, -2.7), (3.4, -2.7), (3.4, 0.6)]);
            }
            Self::Refresh => {
                line(&[
                    (5.6, -3.2),
                    (2.4, -6.0),
                    (-1.8, -6.0),
                    (-5.6, -3.2),
                    (-6.3, 0.7),
                    (-4.3, 4.6),
                    (-0.6, 6.2),
                    (3.6, 4.9),
                    (5.8, 1.5),
                ]);
                line(&[(5.6, -7.0), (5.6, -3.2), (1.8, -3.2)]);
            }
            Self::External => {
                line(&[
                    (-1.0, -5.6),
                    (-6.0, -5.6),
                    (-6.0, 6.0),
                    (5.6, 6.0),
                    (5.6, 0.5),
                ]);
                line(&[(-1.6, 1.6), (6.0, -6.0), (0.9, -6.0)]);
                line(&[(6.0, -6.0), (6.0, -0.9)]);
            }
            Self::More => {
                for x in [-5.0, 0.0, 5.0] {
                    painter.circle_filled(point(x, 0.0), 1.2, color);
                }
            }
        }
    }

    pub fn button(
        self,
        ui: &mut Ui,
        label: &str,
        size: Vec2,
        enabled: bool,
        selected: bool,
    ) -> egui::Response {
        let (rect, response) = ui
            .add_enabled_ui(enabled, |ui| ui.allocate_exact_size(size, Sense::click()))
            .inner;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, label)
        });
        if ui.is_rect_visible(rect) {
            let visuals = ui.visuals();
            let fill = if !visuals.dark_mode {
                if selected {
                    visuals.selection.bg_fill
                } else if response.is_pointer_button_down_on() {
                    visuals.widgets.active.weak_bg_fill
                } else if response.hovered() {
                    visuals.widgets.hovered.weak_bg_fill
                } else {
                    Color32::TRANSPARENT
                }
            } else if selected {
                Color32::from_rgb(66, 50, 30)
            } else if response.is_pointer_button_down_on() {
                Color32::from_rgb(57, 65, 79)
            } else if response.hovered() {
                Color32::from_rgb(42, 49, 61)
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, 6.0, fill);
            if response.has_focus() {
                ui.painter().rect_stroke(
                    rect,
                    6.0,
                    Stroke::new(1.0, accent_color()),
                    StrokeKind::Inside,
                );
            }
            let color = if !enabled {
                muted_text().gamma_multiply(0.52)
            } else if selected {
                accent_color()
            } else {
                text_ink()
            };
            self.paint(ui.painter(), rect.center(), color);
        }
        response.on_hover_text(label)
    }
}
