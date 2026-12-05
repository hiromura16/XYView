use image::{Pixel, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io;

pub type DrawPoint = [f32; 2];

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum ShapeKind {
    Line,
    Arrow,
    #[default]
    Rectangle,
    Ellipse,
    Speech,
    Text,
}

impl ShapeKind {
    pub const ALL: [Self; 6] = [
        Self::Line,
        Self::Arrow,
        Self::Rectangle,
        Self::Ellipse,
        Self::Speech,
        Self::Text,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Line => "直線",
            Self::Arrow => "矢印",
            Self::Rectangle => "矩形",
            Self::Ellipse => "円・楕円",
            Self::Speech => "吹き出し",
            Self::Text => "文字",
        }
    }

    pub fn is_filled_shape(self) -> bool {
        matches!(self, Self::Rectangle | Self::Ellipse | Self::Speech)
    }

    pub fn has_text(self) -> bool {
        matches!(self, Self::Speech | Self::Text)
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ShapeStyle {
    pub kind: ShapeKind,
    pub stroke: [u8; 4],
    pub width: u32,
    pub filled: bool,
    pub fill: [u8; 4],
    pub text: String,
    pub font_size: u32,
    pub text_color: [u8; 3],
}

impl Default for ShapeStyle {
    fn default() -> Self {
        Self {
            kind: ShapeKind::Rectangle,
            stroke: [250, 96, 73, 255],
            width: 6,
            filled: false,
            fill: [255, 246, 217, 230],
            text: String::new(),
            font_size: 42,
            text_color: [37, 28, 23],
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub struct DrawShape {
    pub start: DrawPoint,
    pub end: DrawPoint,
    pub style: ShapeStyle,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Drawing {
    pub shapes: Vec<DrawShape>,
    pub tool: ShapeStyle,
    pub grid: bool,
    pub snap: bool,
    pub divisions: u8,
}

impl Default for Drawing {
    fn default() -> Self {
        Self {
            shapes: Vec::new(),
            tool: ShapeStyle::default(),
            grid: false,
            snap: false,
            divisions: 8,
        }
    }
}

impl Drawing {
    pub fn point(&self, point: DrawPoint) -> DrawPoint {
        let divisions = f32::from(self.divisions.clamp(2, 32));
        point.map(|n| {
            let n = n.clamp(0.0, 1.0);
            if self.snap {
                (n * divisions).round() / divisions
            } else {
                n
            }
        })
    }

    pub fn shape(&self, start: DrawPoint, end: DrawPoint) -> DrawShape {
        DrawShape {
            start: self.point(start),
            end: self.point(end),
            style: self.tool.clone(),
        }
    }
}

pub enum Geometry {
    Lines(Vec<[DrawPoint; 2]>),
    Polygon(Vec<DrawPoint>),
    Ellipse {
        center: DrawPoint,
        radius: DrawPoint,
    },
    Text,
}

impl DrawShape {
    pub fn geometry(&self, width: f32, height: f32) -> Geometry {
        let scale = |[x, y]: DrawPoint| [x.clamp(0.0, 1.0) * width, y.clamp(0.0, 1.0) * height];
        let start = scale(self.start);
        let end = scale(self.end);
        let [left, top, right, bottom] = self.box_pixels(width, height);
        match self.style.kind {
            ShapeKind::Line => Geometry::Lines(vec![[start, end]]),
            ShapeKind::Arrow => {
                let direction = [end[0] - start[0], end[1] - start[1]];
                let length = direction[0].hypot(direction[1]);
                let mut segments = vec![[start, end]];
                if length > 0.1 {
                    let [ux, uy] = direction.map(|d| d / length);
                    let head = (self.style.width.max(1) as f32 * 4.0)
                        .max(12.0)
                        .min(length * 0.6);
                    let base = [end[0] - ux * head, end[1] - uy * head];
                    let side = [-uy * head * 0.48, ux * head * 0.48];
                    for sign in [-1.0, 1.0] {
                        segments.push([[base[0] + sign * side[0], base[1] + sign * side[1]], end]);
                    }
                }
                Geometry::Lines(segments)
            }
            ShapeKind::Rectangle => Geometry::Polygon(vec![
                [left, top],
                [right, top],
                [right, bottom],
                [left, bottom],
            ]),
            ShapeKind::Ellipse => Geometry::Ellipse {
                center: [(left + right) / 2.0, (top + bottom) / 2.0],
                radius: [
                    ((right - left) / 2.0).max(0.5),
                    ((bottom - top) / 2.0).max(0.5),
                ],
            },
            ShapeKind::Speech => {
                let body = top + (bottom - top) * 0.78;
                let span = right - left;
                Geometry::Polygon(vec![
                    [left, top],
                    [right, top],
                    [right, body],
                    [left + span * 0.54, body],
                    [left + span * 0.22, bottom],
                    [left + span * 0.30, body],
                    [left, body],
                ])
            }
            ShapeKind::Text => Geometry::Text,
        }
    }

    pub fn text_box(&self, width: f32, height: f32) -> Option<[f32; 4]> {
        if !self.style.kind.has_text() {
            return None;
        }
        let [left, top, right, bottom] = self.box_pixels(width, height);
        if self.style.kind == ShapeKind::Speech {
            let padding =
                (self.style.width.max(1) as f32 + 4.0).min((right - left).min(bottom - top) / 5.0);
            Some([
                left + padding,
                top + padding,
                right - padding,
                top + (bottom - top) * 0.78 - padding,
            ])
        } else {
            Some([left, top, right, bottom])
        }
    }

    fn box_pixels(&self, width: f32, height: f32) -> [f32; 4] {
        let [x0, y0] = self.start.map(|x| x.clamp(0.0, 1.0));
        let [x1, y1] = self.end.map(|x| x.clamp(0.0, 1.0));
        [
            x0.min(x1) * width,
            y0.min(y1) * height,
            x0.max(x1) * width,
            y0.max(y1) * height,
        ]
    }
}

pub(super) fn apply(image: &mut RgbaImage, drawing: &Drawing) -> io::Result<()> {
    let width = image.width() as f32;
    let height = image.height() as f32;
    for shape in &drawing.shapes {
        let geometry = shape.geometry(width, height);
        if !matches!(geometry, Geometry::Text) {
            let [left, top, right, bottom] = geometry.bounds();
            let half = shape.style.width.clamp(1, 500) as f32 / 2.0;
            let x0 = (left - half - 1.0).max(0.0) as u32;
            let y0 = (top - half - 1.0).max(0.0) as u32;
            let x1 = (right + half + 1.0).ceil().min(width) as u32;
            let y1 = (bottom + half + 1.0).ceil().min(height) as u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let point = [x as f32 + 0.5, y as f32 + 0.5];
                    let (inside, distance) = geometry.coverage(point);
                    let pixel = image.get_pixel_mut(x, y);
                    if inside && shape.style.filled {
                        pixel.blend(&Rgba(shape.style.fill));
                    }
                    let coverage = (half + 0.5 - distance).clamp(0.0, 1.0);
                    if coverage > 0.0 {
                        let [r, g, b, a] = shape.style.stroke;
                        pixel.blend(&Rgba([r, g, b, (f32::from(a) * coverage).round() as u8]));
                    }
                }
            }
        }
        if !shape.style.text.trim().is_empty()
            && let Some(bounds) = shape.text_box(width, height)
        {
            draw_text(image, &shape.style, bounds)?;
        }
    }
    Ok(())
}

impl Geometry {
    fn bounds(&self) -> [f32; 4] {
        let extremes = |points: &[DrawPoint]| {
            points.iter().fold(
                [
                    f32::INFINITY,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                    f32::NEG_INFINITY,
                ],
                |[left, top, right, bottom], &[x, y]| {
                    [left.min(x), top.min(y), right.max(x), bottom.max(y)]
                },
            )
        };
        match self {
            Self::Lines(segments) => {
                extremes(&segments.iter().flatten().copied().collect::<Vec<_>>())
            }
            Self::Polygon(points) => extremes(points),
            Self::Ellipse {
                center: [x, y],
                radius: [rx, ry],
            } => [x - rx, y - ry, x + rx, y + ry],
            Self::Text => [0.0; 4],
        }
    }

    fn coverage(&self, point: DrawPoint) -> (bool, f32) {
        match self {
            Self::Lines(segments) => (
                false,
                segments
                    .iter()
                    .map(|&[a, b]| distance_squared(point, a, b))
                    .fold(f32::INFINITY, f32::min)
                    .sqrt(),
            ),
            Self::Polygon(points) => {
                let mut inside = false;
                let mut distance = f32::INFINITY;
                for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
                    let [px, py] = point;
                    if (a[1] > py) != (b[1] > py)
                        && px < a[0] + (b[0] - a[0]) * (py - a[1]) / (b[1] - a[1])
                    {
                        inside = !inside;
                    }
                    distance = distance.min(distance_squared(point, a, b));
                }
                (inside, distance.sqrt())
            }
            Self::Ellipse {
                center: [x, y],
                radius: [rx, ry],
            } => {
                let (a, b) = ((point[0] - x) / rx, (point[1] - y) / ry);
                let f = a * a + b * b - 1.0;
                let slope = ((2.0 * a) / rx).hypot((2.0 * b) / ry);
                (
                    f <= 0.0,
                    if slope > 0.001 {
                        (f / slope).abs()
                    } else {
                        rx.min(*ry)
                    },
                )
            }
            Self::Text => (false, f32::INFINITY),
        }
    }
}

fn distance_squared([px, py]: DrawPoint, [ax, ay]: DrawPoint, [bx, by]: DrawPoint) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)
}

#[cfg(windows)]
fn draw_text(image: &mut RgbaImage, style: &ShapeStyle, bounds: [f32; 4]) -> io::Result<()> {
    let [left, top, right, bottom] = bounds.map(|value| value.max(0.0).round() as u32);
    let width = right.min(image.width()).saturating_sub(left);
    let height = bottom.min(image.height()).saturating_sub(top);
    if width > 4 && height > 0 {
        let stamp = crate::sheet::raster_text_block(
            style.text.trim(),
            width,
            height,
            style.font_size.clamp(6, 500),
            style.text_color,
        )
        .map_err(io::Error::other)?;
        image::imageops::overlay(image, &stamp, i64::from(left), i64::from(top));
    }
    Ok(())
}

#[cfg(not(windows))]
fn draw_text(_: &mut RgbaImage, _: &ShapeStyle, _: [f32; 4]) -> io::Result<()> {
    Err(io::Error::other("文字の描画はWindowsで利用できます"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(kind: ShapeKind) -> DrawShape {
        DrawShape {
            start: [0.2, 0.2],
            end: [0.8, 0.8],
            style: ShapeStyle {
                kind,
                stroke: [220, 20, 35, 255],
                width: 6,
                fill: [210, 231, 240, 255],
                ..ShapeStyle::default()
            },
        }
    }

    fn render(shape: DrawShape) -> RgbaImage {
        let mut pixels = RgbaImage::from_pixel(100, 80, Rgba([23, 27, 30, 151]));
        apply(
            &mut pixels,
            &Drawing {
                shapes: vec![shape],
                ..Default::default()
            },
        )
        .unwrap();
        pixels
    }

    #[test]
    fn draws_filled_rectangles_ellipses_and_directional_arrows_without_changing_dimensions() {
        let mut rectangle = shape(ShapeKind::Rectangle);
        rectangle.style.filled = true;
        let filled = render(rectangle);
        assert_eq!(filled.dimensions(), (100, 80));
        assert_eq!(filled[(50, 40)].0, [210, 231, 240, 255]);
        assert_eq!(filled[(20, 40)].0, [220, 20, 35, 255]);
        assert_eq!(filled[(0, 0)].0, [23, 27, 30, 151]);
        let ellipse = render(shape(ShapeKind::Ellipse));
        assert_eq!(ellipse[(20, 40)].0, [220, 20, 35, 255]);
        assert_eq!(ellipse[(20, 16)].0, [23, 27, 30, 151]);
        assert_eq!(ellipse[(50, 40)].0, [23, 27, 30, 151]);
        let arrow = render(shape(ShapeKind::Arrow));
        assert_eq!(arrow[(50, 40)].0, [220, 20, 35, 255]);
        let line = render(shape(ShapeKind::Line));
        assert!(
            arrow
                .enumerate_pixels()
                .any(|(x, y, px)| x > 52 && px != line.get_pixel(x, y))
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_speech_bubble_renders_japanese_text_and_a_tail() {
        let mut shape = shape(ShapeKind::Speech);
        shape.style.filled = true;
        shape.style.width = 2;
        let empty = render(shape.clone());
        assert_eq!(empty[(50, 43)].0, [210, 231, 240, 255]);
        assert_ne!(empty[(38, 59)].0, [23, 27, 30, 151]);
        assert_eq!(empty[(65, 59)].0, [23, 27, 30, 151]);
        shape.style.text = "撮影\nメモ".into();
        shape.style.font_size = 10;
        let text = render(shape);
        assert!(
            text.enumerate_pixels()
                .filter(|(x, y, px)| (27..70).contains(x)
                    && (22..49).contains(y)
                    && *px != empty.get_pixel(*x, *y))
                .count()
                > 15
        );
    }
}
