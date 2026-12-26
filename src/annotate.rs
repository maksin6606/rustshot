//! Векторные аннотации поверх скриншота.
//! Всё рисуется вручную (AA через покрытие по расстоянию до отрезка), без тяжёлых зависимостей.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use image::RgbaImage;

pub type Color = [u8; 4];

pub const RED: Color = [235, 60, 60, 255];
pub const YELLOW: Color = [255, 214, 64, 255];

/// Палитра для тулбара.
pub const PALETTE: [Color; 9] = [
    RED,
    YELLOW,
    [96, 205, 96, 255],
    [76, 150, 255, 255],
    [90, 205, 255, 255],
    [255, 150, 60, 255],
    [232, 96, 200, 255],
    [255, 255, 255, 255],
    [22, 22, 26, 255],
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Arrow { a: Pt, b: Pt, color: Color, width: f32 },
    Rect { a: Pt, b: Pt, color: Color, width: f32 },
    Ellipse { a: Pt, b: Pt, color: Color, width: f32 },
    Pen { points: Vec<Pt>, color: Color, width: f32 },
    Marker { a: Pt, b: Pt, color: Color, width: f32 },
    Blur { a: Pt, b: Pt },
    Text { at: Pt, text: String, size: f32, color: Color },
}

impl Shape {
    /// Цвет фигуры (у размытия его нет).
    pub fn color(&self) -> Option<Color> {
        match self {
            Shape::Arrow { color, .. }
            | Shape::Rect { color, .. }
            | Shape::Ellipse { color, .. }
            | Shape::Pen { color, .. }
            | Shape::Marker { color, .. }
            | Shape::Text { color, .. } => Some(*color),
            Shape::Blur { .. } => None,
        }
    }

    pub fn set_color(&mut self, c: Color) {
        match self {
            Shape::Arrow { color, .. }
            | Shape::Rect { color, .. }
            | Shape::Ellipse { color, .. }
            | Shape::Pen { color, .. }
            | Shape::Marker { color, .. }
            | Shape::Text { color, .. } => *color = c,
            Shape::Blur { .. } => {}
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        let mv = |p: &mut Pt| {
            p.x += dx;
            p.y += dy;
        };
        match self {
            Shape::Arrow { a, b, .. }
            | Shape::Rect { a, b, .. }
            | Shape::Ellipse { a, b, .. }
            | Shape::Marker { a, b, .. }
            | Shape::Blur { a, b } => {
                mv(a);
                mv(b);
            }
            Shape::Pen { points, .. } => points.iter_mut().for_each(mv),
            Shape::Text { at, .. } => mv(at),
        }
    }

    /// Габариты в координатах картинки.
    pub fn bounds(&self) -> (Pt, Pt) {
        match self {
            Shape::Arrow { a, b, .. }
            | Shape::Rect { a, b, .. }
            | Shape::Ellipse { a, b, .. }
            | Shape::Marker { a, b, .. }
            | Shape::Blur { a, b } => (
                Pt::new(a.x.min(b.x), a.y.min(b.y)),
                Pt::new(a.x.max(b.x), a.y.max(b.y)),
            ),
            Shape::Pen { points, .. } => {
                let mut min = Pt::new(f32::MAX, f32::MAX);
                let mut max = Pt::new(f32::MIN, f32::MIN);
                for p in points {
                    min.x = min.x.min(p.x);
                    min.y = min.y.min(p.y);
                    max.x = max.x.max(p.x);
                    max.y = max.y.max(p.y);
                }
                if !min.x.is_finite() || !max.x.is_finite() {
                    return (Pt::new(0.0, 0.0), Pt::new(0.0, 0.0));
                }
                (min, max)
            }
            Shape::Text { at, text, size, .. } => {
                let (w, h) = text_extent(text, *size);
                (
                    Pt::new(at.x, at.y - size * 0.2),
                    Pt::new(at.x + w, at.y + h),
                )
            }
        }
    }

    /// Точное попадание (для инструмента «Выделение»): у рамок — по контуру,
    /// у заливок и текста — по всей площади.
    pub fn hit(&self, p: Pt, tol: f32) -> bool {
        match self {
            Shape::Arrow { a, b, .. } => dist_to_seg(p, *a, *b) <= tol,
            Shape::Rect { a, b, .. } => near_rect_border(*a, *b, p, tol + 2.0),
            Shape::Ellipse { a, b, .. } => near_ellipse(*a, *b, p, tol + 2.0),
            Shape::Pen { points, .. } => near_polyline(points, p, tol),
            Shape::Marker { a, b, .. } | Shape::Blur { a, b } => in_rect(*a, *b, p, tol),
            Shape::Text { at, text, size, .. } => in_text(*at, text, *size, p, tol),
        }
    }

    /// Попадание по контуру/рамке — чтобы выбранную фигуру нельзя было
    /// случайно зацепить, рисуя внутри неё другим инструментом.
    pub fn hit_border(&self, p: Pt, tol: f32) -> bool {
        match self {
            Shape::Marker { a, b, .. } | Shape::Blur { a, b } => {
                near_rect_border(*a, *b, p, tol + 2.0)
            }
            Shape::Text { at, text, size, .. } => near_text_border(*at, text, *size, p, tol + 2.0),
            other => other.hit(p, tol),
        }
    }

    /// Ширина линии для фигур с обводкой.
    pub fn width_mut(&mut self) -> Option<&mut f32> {
        match self {
            Shape::Arrow { width, .. }
            | Shape::Rect { width, .. }
            | Shape::Ellipse { width, .. }
            | Shape::Pen { width, .. }
            | Shape::Marker { width, .. } => Some(width),
            Shape::Blur { .. } | Shape::Text { .. } => None,
        }
    }
}

pub fn stroke_width_for(img_h: u32, scale: f32) -> f32 {
    (img_h as f32 / 320.0 * scale).clamp(1.0, 40.0)
}

pub fn stroke_width(img_h: u32) -> f32 {
    stroke_width_for(img_h, 1.0)
}

pub fn text_size(img_h: u32) -> f32 {
    (img_h as f32 / 34.0).clamp(16.0, 64.0)
}

// ------------------------------------------------------- геометрия для выбора

fn dist_to_seg(p: Pt, a: Pt, b: Pt) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= 0.0001 {
        0.0
    } else {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0)
    };
    let cx = a.x + dx * t;
    let cy = a.y + dy * t;
    ((p.x - cx).powi(2) + (p.y - cy).powi(2)).sqrt()
}

fn near_polyline(points: &[Pt], p: Pt, tol: f32) -> bool {
    match points.len() {
        0 => false,
        1 => dist_to_seg(p, points[0], points[0]) <= tol,
        _ => points.windows(2).any(|w| dist_to_seg(p, w[0], w[1]) <= tol),
    }
}

fn in_rect(a: Pt, b: Pt, p: Pt, pad: f32) -> bool {
    p.x >= a.x.min(b.x) - pad
        && p.x <= a.x.max(b.x) + pad
        && p.y >= a.y.min(b.y) - pad
        && p.y <= a.y.max(b.y) + pad
}

/// Близко к контуру прямоугольника (а не к его середине).
fn near_rect_border(a: Pt, b: Pt, p: Pt, tol: f32) -> bool {
    let (minx, maxx) = (a.x.min(b.x), a.x.max(b.x));
    let (miny, maxy) = (a.y.min(b.y), a.y.max(b.y));
    if !in_rect(a, b, p, tol) {
        return false;
    }
    let deep_x = p.x > minx + tol && p.x < maxx - tol;
    let deep_y = p.y > miny + tol && p.y < maxy - tol;
    !(deep_x && deep_y)
}

fn near_ellipse(a: Pt, b: Pt, p: Pt, tol: f32) -> bool {
    let cx = (a.x + b.x) / 2.0;
    let cy = (a.y + b.y) / 2.0;
    let rx = ((b.x - a.x).abs() / 2.0).max(0.5);
    let ry = ((b.y - a.y).abs() / 2.0).max(0.5);
    let nx = (p.x - cx) / rx;
    let ny = (p.y - cy) / ry;
    let d = ((nx * nx + ny * ny).sqrt() - 1.0).abs() * rx.min(ry);
    d <= tol + 2.0
}

/// Приблизительный размер текстового блока (для попадания и рамки выделения).
fn text_extent(text: &str, size: f32) -> (f32, f32) {
    let lines: Vec<&str> = text.split('\n').collect();
    let chars = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as f32;
    let w = (chars * size * 0.55).max(size * 0.4);
    let h = size * 1.3 * lines.len().max(1) as f32;
    (w, h)
}

fn text_box(a: Pt, text: &str, size: f32) -> (Pt, Pt) {
    let (w, h) = text_extent(text, size);
    (Pt::new(a.x, a.y - size * 0.2), Pt::new(a.x + w, a.y + h))
}

fn in_text(at: Pt, text: &str, size: f32, p: Pt, pad: f32) -> bool {
    let (min, max) = text_box(at, text, size);
    in_rect(min, max, p, pad)
}

fn near_text_border(at: Pt, text: &str, size: f32, p: Pt, tol: f32) -> bool {
    let (min, max) = text_box(at, text, size);
    near_rect_border(min, max, p, tol)
}

fn with_alpha(c: Color, a: u8) -> Color {
    [c[0], c[1], c[2], a]
}

fn shade(c: Color, k: f32) -> Color {
    [
        (c[0] as f32 * k).round().clamp(0.0, 255.0) as u8,
        (c[1] as f32 * k).round().clamp(0.0, 255.0) as u8,
        (c[2] as f32 * k).round().clamp(0.0, 255.0) as u8,
        c[3],
    ]
}

fn blend(dst: &mut [u8], w: u32, h: u32, x: i32, y: i32, c: Color, cov: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || cov <= 0.0 {
        return;
    }
    let i = ((y as u32 * w + x as u32) * 4) as usize;
    let a = (cov.clamp(0.0, 1.0)) * (c[3] as f32 / 255.0);
    if a <= 0.0 {
        return;
    }
    for k in 0..3 {
        let d = dst[i + k] as f32;
        dst[i + k] = (c[k] as f32 * a + d * (1.0 - a)).round() as u8;
    }
    dst[i + 3] = 255;
}

/// Отрезок с круглыми концами и мягким краем.
fn segment(data: &mut [u8], w: u32, h: u32, a: Pt, b: Pt, width: f32, c: Color) {
    let r = width / 2.0;
    let pad = r + 1.5;
    let minx = (a.x.min(b.x) - pad).floor() as i32;
    let maxx = (a.x.max(b.x) + pad).ceil() as i32;
    let miny = (a.y.min(b.y) - pad).floor() as i32;
    let maxy = (a.y.max(b.y) + pad).ceil() as i32;

    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len2 = dx * dx + dy * dy;

    for y in miny..=maxy {
        for x in minx..=maxx {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let t = if len2 <= 0.0001 {
                0.0
            } else {
                (((px - a.x) * dx + (py - a.y) * dy) / len2).clamp(0.0, 1.0)
            };
            let cx = a.x + dx * t;
            let cy = a.y + dy * t;
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            let cov = (r + 0.5 - d).clamp(0.0, 1.0);
            blend(data, w, h, x, y, c, cov);
        }
    }
}

fn polyline(data: &mut [u8], w: u32, h: u32, pts: &[Pt], width: f32, c: Color) {
    if pts.len() == 1 {
        segment(data, w, h, pts[0], pts[0], width, c);
        return;
    }
    for pair in pts.windows(2) {
        segment(data, w, h, pair[0], pair[1], width, c);
    }
}

fn rect_outline(data: &mut [u8], w: u32, h: u32, a: Pt, b: Pt, width: f32, c: Color) {
    let p1 = Pt::new(a.x, a.y);
    let p2 = Pt::new(b.x, a.y);
    let p3 = Pt::new(b.x, b.y);
    let p4 = Pt::new(a.x, b.y);
    segment(data, w, h, p1, p2, width, c);
    segment(data, w, h, p2, p3, width, c);
    segment(data, w, h, p3, p4, width, c);
    segment(data, w, h, p4, p1, width, c);
}

fn ellipse_outline(data: &mut [u8], w: u32, h: u32, a: Pt, b: Pt, width: f32, c: Color) {
    let cx = (a.x + b.x) / 2.0;
    let cy = (a.y + b.y) / 2.0;
    let rx = (b.x - a.x).abs() / 2.0;
    let ry = (b.y - a.y).abs() / 2.0;
    if rx < 0.5 || ry < 0.5 {
        return;
    }
    let steps = (((rx + ry) * 1.2) as i32).clamp(24, 360);
    let mut prev = Pt::new(cx + rx, cy);
    for i in 1..=steps {
        let t = i as f32 / steps as f32 * std::f32::consts::TAU;
        let p = Pt::new(cx + rx * t.cos(), cy + ry * t.sin());
        segment(data, w, h, prev, p, width, c);
        prev = p;
    }
}

fn fill_rect(data: &mut [u8], w: u32, h: u32, a: Pt, b: Pt, c: Color) {
    let x0 = a.x.min(b.x).floor().max(0.0) as i32;
    let x1 = a.x.max(b.x).ceil().min(w as f32) as i32;
    let y0 = a.y.min(b.y).floor().max(0.0) as i32;
    let y1 = a.y.max(b.y).ceil().min(h as f32) as i32;
    for y in y0..y1 {
        for x in x0..x1 {
            blend(data, w, h, x, y, c, 1.0);
        }
    }
}

fn arrow(data: &mut [u8], w: u32, h: u32, a: Pt, b: Pt, width: f32, c: Color) {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 2.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head = (width * 4.5).min(len * 0.6);
    let base = Pt::new(b.x - ux * head, b.y - uy * head);

    segment(data, w, h, a, base, width, c);

    // треугольник-остриё: несколько линий от кончика к основанию
    let hw = head * 0.42;
    let px = -uy;
    let py = ux;
    let l = Pt::new(base.x + px * hw, base.y + py * hw);
    let r = Pt::new(base.x - px * hw, base.y - py * hw);
    let steps = ((hw * 2.0) as i32).clamp(8, 200);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let p = Pt::new(l.x + (r.x - l.x) * t, l.y + (r.y - l.y) * t);
        segment(data, w, h, b, p, width * 0.9, c);
    }
}

/// Прямоугольное размытие (три прохода box blur).
pub fn blur_region(img: &mut RgbaImage, a: Pt, b: Pt) {
    let (w, h) = (img.width(), img.height());
    let x0 = a.x.min(b.x).floor().max(0.0) as u32;
    let y0 = a.y.min(b.y).floor().max(0.0) as u32;
    let x1 = a.x.max(b.x).ceil().min(w as f32) as u32;
    let y1 = a.y.max(b.y).ceil().min(h as f32) as u32;
    if x1 <= x0 + 2 || y1 <= y0 + 2 {
        return;
    }
    let radius = (((x1 - x0).min(y1 - y0)) as f32 * 0.12).clamp(3.0, 48.0) as usize;
    let cw = (x1 - x0) as usize;
    let ch = (y1 - y0) as usize;

    // вырезаем область в отдельный буфер
    let mut buf: Vec<[f32; 3]> = Vec::with_capacity(cw * ch);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.get_pixel(x, y);
            buf.push([p[0] as f32, p[1] as f32, p[2] as f32]);
        }
    }
    let mut tmp = vec![[0.0f32; 3]; cw * ch];
    for _ in 0..3 {
        blur_rows(&buf, &mut tmp, cw, ch, radius);
        blur_cols(&tmp, &mut buf, cw, ch, radius);
    }

    for (i, px) in buf.iter().enumerate() {
        let x = x0 + (i % cw) as u32;
        let y = y0 + (i / cw) as u32;
        let p = img.get_pixel_mut(x, y);
        p[0] = px[0].round().clamp(0.0, 255.0) as u8;
        p[1] = px[1].round().clamp(0.0, 255.0) as u8;
        p[2] = px[2].round().clamp(0.0, 255.0) as u8;
    }
}

fn blur_rows(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, r: usize) {
    let r = r.min(w.saturating_sub(1));
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let out = &mut dst[y * w..(y + 1) * w];
        let mut acc = [0.0f32; 3];
        let first_hi = r.min(w - 1);
        for p in &row[0..=first_hi] {
            acc[0] += p[0];
            acc[1] += p[1];
            acc[2] += p[2];
        }
        for x in 0..w {
            let lo = x.saturating_sub(r);
            let hi = (x + r).min(w - 1);
            let n = (hi - lo + 1) as f32;
            out[x] = [acc[0] / n, acc[1] / n, acc[2] / n];
            if x + 1 >= w {
                break;
            }
            let nx = x + 1;
            let nlo = nx.saturating_sub(r);
            let nhi = (nx + r).min(w - 1);
            if nlo > lo {
                let p = row[lo];
                acc[0] -= p[0];
                acc[1] -= p[1];
                acc[2] -= p[2];
            }
            if nhi > hi {
                let p = row[nhi];
                acc[0] += p[0];
                acc[1] += p[1];
                acc[2] += p[2];
            }
        }
    }
}

fn blur_cols(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, r: usize) {
    let r = r.min(h.saturating_sub(1));
    for x in 0..w {
        let mut acc = [0.0f32; 3];
        let first_hi = r.min(h - 1);
        for y in 0..=first_hi {
            let p = src[y * w + x];
            acc[0] += p[0];
            acc[1] += p[1];
            acc[2] += p[2];
        }
        for y in 0..h {
            let lo = y.saturating_sub(r);
            let hi = (y + r).min(h - 1);
            let n = (hi - lo + 1) as f32;
            dst[y * w + x] = [acc[0] / n, acc[1] / n, acc[2] / n];
            if y + 1 >= h {
                break;
            }
            let ny = y + 1;
            let nlo = ny.saturating_sub(r);
            let nhi = (ny + r).min(h - 1);
            if nlo > lo {
                let p = src[lo * w + x];
                acc[0] -= p[0];
                acc[1] -= p[1];
                acc[2] -= p[2];
            }
            if nhi > hi {
                let p = src[nhi * w + x];
                acc[0] += p[0];
                acc[1] += p[1];
                acc[2] += p[2];
            }
        }
    }
}

fn load_font() -> Option<FontRef<'static>> {
    let candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\tahoma.ttf",
        r"C:\Windows\Fonts\verdana.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = FontRef::try_from_slice(Box::leak(bytes.into_boxed_slice())) {
                return Some(font);
            }
        }
    }
    None
}

fn draw_text(
    data: &mut [u8],
    w: u32,
    h: u32,
    font: &FontRef<'static>,
    at: Pt,
    text: &str,
    size: f32,
    c: Color,
) {
    let scaled = font.as_scaled(PxScale::from(size));
    let line_h = size * 1.3;
    for (li, line) in text.split('\n').enumerate() {
        let baseline = at.y + size + li as f32 * line_h;
        let mut caret = at.x;
        for ch in line.chars() {
            let gid = font.glyph_id(ch);
            let glyph = gid.with_scale_and_position(size, point(caret, baseline));
            if let Some(outline) = font.outline_glyph(glyph) {
                let bounds = outline.px_bounds();
                let ox = bounds.min.x;
                let oy = bounds.min.y;
                outline.draw(|gx, gy, cov| {
                    blend(
                        data,
                        w,
                        h,
                        ox as i32 + gx as i32,
                        oy as i32 + gy as i32,
                        c,
                        cov,
                    )
                });
            }
            caret += scaled.h_advance(gid);
        }
    }
}

/// Собирает итоговую картинку: база + все аннотации по порядку.

fn crop_rgba(img: &RgbaImage, x: f32, y: f32, w: f32, h: f32) -> RgbaImage {
    let x0 = x.round().clamp(0.0, img.width() as f32) as u32;
    let y0 = y.round().clamp(0.0, img.height() as f32) as u32;
    let x1 = (x + w).round().clamp(0.0, img.width() as f32) as u32;
    let y1 = (y + h).round().clamp(0.0, img.height() as f32) as u32;
    let (cw, ch) = (x1.saturating_sub(x0).max(1), y1.saturating_sub(y0).max(1));
    image::imageops::crop_imm(img, x0, y0, cw, ch).to_image()
}

fn render_shapes(img: &mut RgbaImage, shapes: &[Shape], ox: f32, oy: f32) {
    let w = img.width();
    let h = img.height();
    let font = load_font();
    let shift = |p: Pt| Pt::new(p.x - ox, p.y - oy);

    // Размытие сначала, чтобы все остальные элементы рисовались поверх.
    for shape in shapes {
        match shape {
            Shape::Blur { a, b } => blur_region(img, shift(*a), shift(*b)),
            Shape::Marker { a, b, color, .. } => {
                fill_rect(img.as_mut(), w, h, shift(*a), shift(*b), with_alpha(*color, 90));
            }
            _ => {}
        }
    }

    for shape in shapes {
        match shape {
            Shape::Arrow { a, b, color, width } => {
                arrow(img.as_mut(), w, h, shift(*a), shift(*b), *width, *color)
            }
            Shape::Rect { a, b, color, width } => {
                rect_outline(img.as_mut(), w, h, shift(*a), shift(*b), *width, *color)
            }
            Shape::Ellipse { a, b, color, width } => {
                ellipse_outline(img.as_mut(), w, h, shift(*a), shift(*b), *width, *color)
            }
            Shape::Pen { points, color, width } => {
                let pts: Vec<Pt> = points.iter().map(|p| shift(*p)).collect();
                polyline(img.as_mut(), w, h, &pts, *width, *color);
            }
            Shape::Text { at, text, size, color } => {
                if let Some(f) = font.as_ref() {
                    draw_text(img.as_mut(), w, h, f, shift(*at), text, *size, *color);
                }
            }
            // Прозрачный цветовой блок уже нанесён на пиксели, но добавим
            // тонкую рамку того же цвета, чтобы границы было видно.
            Shape::Marker { a, b, color, width } => {
                rect_outline(
                    img.as_mut(),
                    w,
                    h,
                    shift(*a),
                    shift(*b),
                    (*width * 0.7).max(1.0),
                    with_alpha(shade(*color, 0.65), 120),
                );
            }
            Shape::Blur { .. } => {}
        }
    }
}

/// Рисует все аннотации поверх картинки (копия).
pub fn render(base: &RgbaImage, shapes: &[Shape]) -> RgbaImage {
    let mut img = base.clone();
    render_shapes(&mut img, shapes, 0.0, 0.0);
    img
}

/// Рендерит только выбранную область (быстрее полного виртуального экрана).
pub fn render_crop(base: &RgbaImage, shapes: &[Shape], x: f32, y: f32, cw: f32, ch: f32) -> RgbaImage {
    let mut img = crop_rgba(base, x, y, cw, ch);
    let ox = x.round().clamp(0.0, base.width() as f32);
    let oy = y.round().clamp(0.0, base.height() as f32);
    render_shapes(&mut img, shapes, ox, oy);
    img
}
