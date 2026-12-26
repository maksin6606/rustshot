//! Полноэкранный оверлей: выделение области, тулбар, рисовалки, текст.

use eframe::egui;

use crate::annotate::{self, Pt, Shape};
use crate::capture::PhysRect;
use image::RgbaImage;

const HANDLE_HIT: f32 = 9.0;
const HANDLE_SIZE: f32 = 7.0;
const MIN_SEL: f32 = 4.0;

const ACCENT: egui::Color32 = egui::Color32::from_rgb(90, 200, 255);
const RED: egui::Color32 = egui::Color32::from_rgb(235, 60, 60);

/// Радиус попадания по фигуре, в пикселях экрана.
const PICK_TOL: f32 = 7.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Select,
    Arrow,
    Rect,
    Ellipse,
    Pen,
    Marker,
    Blur,
    Text,
    Pipette,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Выделение и перемещение",
            Tool::Arrow => "Стрелка",
            Tool::Rect => "Рамка",
            Tool::Ellipse => "Эллипс",
            Tool::Pen => "Перо",
            Tool::Marker => "Маркер",
            Tool::Blur => "Размытие",
            Tool::Text => "Текст",
            Tool::Pipette => "Пипетка",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipetteFormat {
    HexUpper,
    HexLower,
    RgbFunc,
    RgbCsv,
    Hsl,
}

impl Default for PipetteFormat {
    fn default() -> Self { PipetteFormat::HexUpper }
}

impl PipetteFormat {
    pub const ALL: [PipetteFormat; 5] = [
        PipetteFormat::HexUpper,
        PipetteFormat::HexLower,
        PipetteFormat::RgbFunc,
        PipetteFormat::RgbCsv,
        PipetteFormat::Hsl,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PipetteFormat::HexUpper => "hex",
            PipetteFormat::HexLower => "hex_lower",
            PipetteFormat::RgbFunc => "rgb",
            PipetteFormat::RgbCsv => "rgb_csv",
            PipetteFormat::Hsl => "hsl",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "hex_lower" | "lower_hex" => PipetteFormat::HexLower,
            "rgb" | "rgb_func" => PipetteFormat::RgbFunc,
            "rgb_csv" | "csv" => PipetteFormat::RgbCsv,
            "hsl" => PipetteFormat::Hsl,
            _ => PipetteFormat::HexUpper,
        }
    }
    pub fn format(self, c: [u8; 4]) -> String {
        match self {
            PipetteFormat::HexUpper => format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]),
            PipetteFormat::HexLower => format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]),
            PipetteFormat::RgbFunc => format!("rgb({}, {}, {})", c[0], c[1], c[2]),
            PipetteFormat::RgbCsv => format!("{}, {}, {}", c[0], c[1], c[2]),
            PipetteFormat::Hsl => {
                let (h, s, l) = rgb_to_hsl(c[0], c[1], c[2]);
                format!("hsl({}, {}%, {}%)", h, s, l)
            }
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            PipetteFormat::HexUpper => "#RRGGBB",
            PipetteFormat::HexLower => "#rrggbb",
            PipetteFormat::RgbFunc => "rgb(r, g, b)",
            PipetteFormat::RgbCsv => "R, G, B",
            PipetteFormat::Hsl => "hsl(h, s%, l%)",
        }
    }
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 0.00001 {
        return (0, 0, (l * 100.0).round() as u8);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let mut h = if (max - rf).abs() < 0.00001 {
        ((gf - bf) / d) % 6.0
    } else if (max - gf).abs() < 0.00001 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h *= 60.0;
    if h < 0.0 { h += 360.0; }
    (h.round() as u16 % 360, (s * 100.0).round().clamp(0.0, 100.0) as u8, (l * 100.0).round().clamp(0.0, 100.0) as u8)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    Copy,
    Save,
    Ocr,
    Cancel,
}

pub struct TextEditState {
    pub at: Pt,
    pub text: String,
    pub size: f32,
    pub color: annotate::Color,
    pub first_frame: bool,
    pub original_index: Option<usize>,
}

/// Какой край/угол выделения тянут мышью.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handle {
    Nw,
    Ne,
    Sw,
    Se,
    N,
    S,
    W,
    E,
}

/// Иконки тулбара.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Icon {
    Select,
    Arrow,
    Rect,
    Ellipse,
    Pen,
    Marker,
    Blur,
    Text,
    Pipette,
    Undo,
    Redo,
    Ocr,
    Save,
    Copy,
    Trash,
    Close,
}

#[derive(Debug, Clone)]
enum Drag {
    None,
    /// создание нового выделения, в точке нажатия — «якорь»
    New(egui::Pos2),
    /// перетаскивание готового выделения
    Move {
        start: egui::Rect,
        grab: egui::Pos2,
    },
    /// изменение размера выделения за ручку
    Resize {
        handle: Handle,
        start: egui::Rect,
    },
    /// рисование аннотации
    Draw,
    /// перетаскивание уже нарисованной фигуры
    MoveShape {
        idx: usize,
        start: Shape,
        grab: Pt,
    },
}

pub struct Overlay {
    pub base: RgbaImage,
    pub rect: PhysRect,
    pub scale: f32,
    /// Монитор, где был курсор в момент захвата — на нём держим тулбар и шорткаты.
    pub focus_mon: PhysRect,

    sel: Option<egui::Rect>,
    shapes: Vec<Shape>,
    redo: Vec<Shape>,
    tool: Tool,
    color: annotate::Color,
    /// Множитель размера нового текста
    text_scale: f32,
    /// Множитель толщины линий
    stroke_scale: f32,
    pipette_format: PipetteFormat,
    /// индекс выбранной фигуры в `shapes`
    selected: Option<usize>,

    drag: Drag,
    draw_start: Option<Pt>,
    pen: Vec<Pt>,

    text: Option<TextEditState>,
    editing_text_idx: Option<usize>,
    toast: Option<(String, f64)>,
    pending_copy_text: Option<String>,
    /// Смещение тулбара относительно нижнего центра монитора с курсором.
    /// Сохраняется между запусками и переносится на другой монитор вместе с ним.
    pub toolbar_offset: egui::Vec2,
    dirty: bool,
    texture: Option<egui::TextureHandle>,
    toolbar_rect: egui::Rect,
}

impl Overlay {
        pub fn new(base: RgbaImage, rect: PhysRect, focus_mon: PhysRect, scale: f32) -> Self {
        Self {
            base,
            rect,
            scale,
            focus_mon,
            sel: None,
            shapes: Vec::new(),
            redo: Vec::new(),
            tool: Tool::Rect,
            color: annotate::PALETTE[0],
            text_scale: 1.0,
            stroke_scale: 1.0,
            pipette_format: PipetteFormat::HexUpper,
            selected: None,
            drag: Drag::None,
            draw_start: None,
            pen: Vec::new(),
            text: None,
            editing_text_idx: None,
            toast: None,
            pending_copy_text: None,
            toolbar_offset: egui::vec2(0.0, -24.0),
            dirty: true,
            texture: None,
            toolbar_rect: egui::Rect::NOTHING,
        }
    }

    pub fn has_selection(&self) -> bool {
        self.sel.is_some()
    }

    fn to_img(&self, p: egui::Pos2) -> Pt {
        Pt::new(p.x * self.scale, p.y * self.scale)
    }

    fn to_pts(&self, p: Pt) -> egui::Pos2 {
        egui::pos2(p.x / self.scale, p.y / self.scale)
    }

    /// Монитор под курсором в координатах окна (относительно снимка).
    /// Границы могут быть отрицательными — это нормально.
    fn focus_monitor_rect(&self) -> egui::Rect {
        let x = (self.focus_mon.x - self.rect.x) as f32 / self.scale;
        let y = (self.focus_mon.y - self.rect.y) as f32 / self.scale;
        egui::Rect::from_min_size(
            egui::pos2(x, y),
            egui::vec2(
                self.focus_mon.w as f32 / self.scale,
                self.focus_mon.h as f32 / self.scale,
            ),
        )
    }

    fn hit_tol(&self) -> f32 {
        PICK_TOL * self.scale
    }

    fn remove_selected(&mut self) {
        if let Some(idx) = self.selected.take() {
            if idx < self.shapes.len() {
                let s = self.shapes.remove(idx);
                self.redo.push(s);
                self.dirty = true;
            }
        }
    }

    /// Где рисуется крестик удаления у выбранной фигуры.
    fn delete_button_center(&self) -> Option<egui::Pos2> {
        let s = self.shapes.get(self.selected?)?;
        let (a, b) = s.bounds();
        Some(
            egui::Rect::from_two_pos(self.to_pts(a), self.to_pts(b))
                .expand(4.0)
                .left_top(),
        )
    }

    /// Фигура, которая сейчас «в процессе» рисования.
    fn live_shape(&self, pointer: egui::Pos2) -> Option<Shape> {
        let start = self.draw_start?;
        let end = self.to_img(pointer);
        let w = annotate::stroke_width_for(self.base.height(), self.stroke_scale);
        Some(match self.tool {
            Tool::Arrow => Shape::Arrow { a: start, b: end, color: self.color, width: w },
            Tool::Rect => Shape::Rect { a: start, b: end, color: self.color, width: w },
            Tool::Ellipse => Shape::Ellipse { a: start, b: end, color: self.color, width: w },
            Tool::Marker => Shape::Marker { a: start, b: end, color: self.color, width: (w * 1.4).max(2.0) },
            Tool::Blur => Shape::Blur { a: start, b: end },
            Tool::Pen => {
                let mut points = self.pen.clone();
                if points.last() != Some(&end) {
                    points.push(end);
                }
                Shape::Pen { points, color: self.color, width: w }
            }
            _ => return None,
        })
    }

    fn full_image(&self) -> RgbaImage {
        annotate::render(&self.base, &self.shapes)
    }

    pub fn output_image(&self) -> Option<RgbaImage> {
        let sel = self.sel?;
        Some(annotate::render_crop(
            &self.base,
            &self.shapes,
            sel.min.x * self.scale,
            sel.min.y * self.scale,
            sel.width() * self.scale,
            sel.height() * self.scale,
        ))
    }

    pub fn take_pending_copy_text(&mut self) -> Option<String> {
        self.pending_copy_text.take()
    }

    pub fn set_pipette_format(&mut self, f: PipetteFormat) {
        self.pipette_format = f;
    }

    pub fn set_toast(&mut self, ctx: &egui::Context, msg: impl Into<String>) {
        self.toast = Some((msg.into(), ctx.input(|i| i.time) + 2.5));
    }

    // ---------------------------------------------------------------- ввод

    fn on_press(&mut self, p: egui::Pos2) {
        // кнопка удаления у выбранной фигуры
        if let Some(c) = self.delete_button_center() {
            if p.distance(c) <= 11.0 {
                self.remove_selected();
                return;
            }
        }

        let pi = self.to_img(p);
        let tol = self.hit_tol();

        // ручки изменения размера выделения — в приоритете над фигурами
        if let Some(sel) = self.sel {
            if let Some(h) = hit_handle(sel, p) {
                self.drag = Drag::Resize {
                    handle: h,
                    start: sel,
                };
                return;
            }
        }

        // «Выделение»: клик по любой фигуре делает её активной.
        if self.tool == Tool::Select {
            if let Some(idx) = self.shapes.iter().rposition(|s| s.hit(pi, tol)) {
                self.selected = Some(idx);
                self.drag = Drag::MoveShape {
                    idx,
                    start: self.shapes[idx].clone(),
                    grab: pi,
                };
                return;
            }
        } else if let Some(idx) = self.selected {
            // выбранную фигуру можно тащить любым инструментом, но только
            // ухватившись за её контур, чтобы не мешать рисованию рядом
            let grab = self
                .shapes
                .get(idx)
                .map(|s| s.hit_border(pi, tol))
                .unwrap_or(false);
            if grab {
                self.drag = Drag::MoveShape {
                    idx,
                    start: self.shapes[idx].clone(),
                    grab: pi,
                };
                return;
            }
        }

        if let Some(sel) = self.sel {
            if sel.contains(p) {
                match self.tool {
                    Tool::Select => {
                        // double-click on text -> edit
                        if let Some(idx) = self.shapes.iter().rposition(|s| matches!(s, Shape::Text { .. }) && s.hit(pi, tol)) {
                            if self.selected == Some(idx) {
                                if let Shape::Text { at, text, size, color } = self.shapes[idx].clone() {
                                    self.editing_text_idx = Some(idx);
                                    self.text = Some(TextEditState {
                                        at,
                                        text,
                                        size,
                                        color,
                                        first_frame: true,
                                        original_index: Some(idx),
                                    });
                                    self.shapes.remove(idx);
                                    self.selected = None;
                                    self.dirty = true;
                                    self.drag = Drag::None;
                                    return;
                                }
                            }
                            self.selected = Some(idx);
                        } else {
                            self.selected = None;
                        }
                        self.drag = Drag::Move {
                            start: sel,
                            grab: p,
                        };
                    }
                    Tool::Text => {
                        self.text = Some(TextEditState {
                            at: self.to_img(p),
                            text: String::new(),
                            size: annotate::text_size(self.base.height()) * self.text_scale,
                            color: self.color,
                            first_frame: true,
                            original_index: None,
                        });
                        self.drag = Drag::None;
                    }
                    Tool::Pipette => {
                        let px = self.to_img(p);
                        let x = (px.x.round() as i32).clamp(0, self.base.width() as i32 - 1) as u32;
                        let y = (px.y.round() as i32).clamp(0, self.base.height() as i32 - 1) as u32;
                        let pxv = self.base.get_pixel(x, y).0;
                        let c = [pxv[0], pxv[1], pxv[2], 255];
                        self.color = c;
                        if let Some(idx) = self.selected {
                            if let Some(s) = self.shapes.get_mut(idx) { s.set_color(c); self.dirty = true; }
                        }
                        let txt = self.pipette_format.format(c);
                        self.pending_copy_text = Some(txt.clone());
                        self.toast = Some((format!("Цвет: {txt} (скопировано)"), 0.0));
                        self.drag = Drag::None;
                    }
                    _ => {
                        self.draw_start = Some(self.to_img(p));
                        self.pen = vec![self.to_img(p)];
                        self.drag = Drag::Draw;
                    }
                }
                return;
            }
        }
        self.selected = None;
        self.sel = Some(egui::Rect::from_min_max(p, p));
        self.drag = Drag::New(p);
    }

    fn on_drag(&mut self, p: egui::Pos2, screen: egui::Rect) {
        let drag = self.drag.clone();
        match drag {
            Drag::New(anchor) => {
                self.sel = Some(egui::Rect::from_two_pos(anchor, p).intersect(screen));
            }
            Drag::Move { start, grab } => {
                let mut r = start.translate(p - grab);
                if r.min.x < screen.min.x {
                    r = r.translate(egui::vec2(screen.min.x - r.min.x, 0.0));
                }
                if r.max.x > screen.max.x {
                    r = r.translate(egui::vec2(screen.max.x - r.max.x, 0.0));
                }
                if r.min.y < screen.min.y {
                    r = r.translate(egui::vec2(0.0, screen.min.y - r.min.y));
                }
                if r.max.y > screen.max.y {
                    r = r.translate(egui::vec2(0.0, screen.max.y - r.max.y));
                }
                self.sel = Some(r);
            }
            Drag::Resize { handle, start } => {
                self.sel = Some(resize_rect(start, handle, p, screen));
            }
            Drag::Draw => {
                if self.tool == Tool::Pen {
                    let end = self.to_img(p);
                    let far = self
                        .pen
                        .last()
                        .map(|q| (q.x - end.x).abs() > 1.2 || (q.y - end.y).abs() > 1.2)
                        .unwrap_or(true);
                    if far {
                        self.pen.push(end);
                    }
                }
            }
            Drag::MoveShape { idx, start, grab } => {
                let d = self.to_img(p);
                let mut s = start;
                s.translate(d.x - grab.x, d.y - grab.y);
                if let Some(slot) = self.shapes.get_mut(idx) {
                    *slot = s;
                }
                self.dirty = true;
            }
            Drag::None => {}
        }
    }

    fn on_release(&mut self, pointer: Option<egui::Pos2>) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        match drag {
            Drag::New(_) | Drag::Move { .. } | Drag::Resize { .. } => {
                if let Some(sel) = self.sel {
                    if sel.width() < MIN_SEL || sel.height() < MIN_SEL {
                        self.sel = None;
                    }
                }
            }
            Drag::Draw => {
                if let Some(p) = pointer {
                    if let Some(shape) = self.live_shape(p) {
                        let tiny = match &shape {
                            Shape::Pen { points, .. } => points.len() < 2,
                            Shape::Arrow { a, b, .. }
                            | Shape::Rect { a, b, .. }
                            | Shape::Ellipse { a, b, .. }
                            | Shape::Marker { a, b, .. }
                            | Shape::Blur { a, b } => {
                                (a.x - b.x).abs() < 3.0 && (a.y - b.y).abs() < 3.0
                            }
                            Shape::Text { .. } => true,
                        };
                        if !tiny {
                            self.shapes.push(shape);
                            self.selected = Some(self.shapes.len() - 1);
                            self.redo.clear();
                            self.dirty = true;
                        }
                    }
                }
                self.draw_start = None;
                self.pen.clear();
            }
            Drag::MoveShape { .. } => {}
            Drag::None => {}
        }
    }

    fn update_cursor(&self, ctx: &egui::Context, pointer: Option<egui::Pos2>) {
        let Some(p) = pointer else { return };
        // над тулбаром и полем ввода курсор не трогаем
        if self.toolbar_rect.contains(p) {
            return;
        }
        let tol = self.hit_tol();
        let pi = self.to_img(p);
        let icon = match &self.drag {
            Drag::Resize { handle, .. } => handle_cursor(*handle),
            Drag::Move { .. } | Drag::MoveShape { .. } => egui::CursorIcon::Grabbing,
            _ => {
                let over_shape = if self.tool == Tool::Select {
                    self.shapes.iter().rev().any(|s| s.hit(pi, tol))
                } else {
                    self.selected
                        .and_then(|i| self.shapes.get(i))
                        .map(|s| s.hit_border(pi, tol))
                        .unwrap_or(false)
                };
                if over_shape {
                    egui::CursorIcon::Grab
                } else {
                    match self.sel {
                        Some(sel) => {
                            if let Some(h) = hit_handle(sel, p) {
                                handle_cursor(h)
                            } else if sel.contains(p) {
                                match self.tool {
                                    Tool::Select => egui::CursorIcon::Grab,
                                    Tool::Text => egui::CursorIcon::Text,
                                    Tool::Pipette => egui::CursorIcon::Crosshair,
                                    Tool::Pipette => egui::CursorIcon::Crosshair,
                                    _ => egui::CursorIcon::Crosshair,
                                }
                            } else {
                                egui::CursorIcon::Crosshair
                            }
                        }
                        None => egui::CursorIcon::Crosshair,
                    }
                }
            }
        };
        ctx.set_cursor_icon(icon);
    }

    // ------------------------------------------------------------- картинка

    fn ensure_texture(&mut self, ctx: &egui::Context) {
        if !self.dirty {
            return;
        }
        let img = self.full_image();
        let ci = egui::ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            img.as_raw(),
        );
        match &mut self.texture {
            Some(t) => t.set(ci, egui::TextureOptions::NEAREST),
            None => {
                self.texture =
                    Some(ctx.load_texture("screenshot", ci, egui::TextureOptions::NEAREST))
            }
        }
        self.dirty = false;
    }

    /// Живой предпросмотр фигуры прямо поверх картинки (не меняя текстуру).
    fn paint_preview(&self, painter: &egui::Painter, shape: &Shape) {
        let k = |p: Pt| egui::pos2(p.x / self.scale, p.y / self.scale);
        let w = (match shape {
            Shape::Arrow { width, .. } | Shape::Rect { width, .. } | Shape::Ellipse { width, .. } | Shape::Pen { width, .. } | Shape::Marker { width, .. } => *width,
            _ => annotate::stroke_width(self.base.height()),
        } / self.scale).max(1.0);
        let col = shape.color().map(c32).unwrap_or(RED);
        let stroke = egui::Stroke::new(w, col);
        match shape {
            Shape::Arrow { a, b, .. } => {
                let (a, b) = (k(*a), k(*b));
                let d = b - a;
                let len = d.length();
                if len < 1.0 {
                    return;
                }
                painter.line_segment([a, b], stroke);
                let u = d / len;
                let head = (w * 4.5).min(len * 0.6);
                let base = b - u * head;
                let n = egui::vec2(-u.y, u.x);
                let hw = head * 0.42;
                painter.add(egui::Shape::convex_polygon(
                    vec![b, base + n * hw, base - n * hw],
                    col,
                    egui::Stroke::NONE,
                ));
            }
            Shape::Rect { a, b, .. } => {
                painter.rect_stroke(
                    egui::Rect::from_two_pos(k(*a), k(*b)),
                    0,
                    stroke,
                    egui::StrokeKind::Middle,
                );
            }
            Shape::Ellipse { a, b, .. } => {
                let (a, b) = (k(*a), k(*b));
                let c = egui::pos2((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                let rx = (b.x - a.x).abs() / 2.0;
                let ry = (b.y - a.y).abs() / 2.0;
                if rx < 1.0 || ry < 1.0 {
                    return;
                }
                let mut pts = Vec::with_capacity(65);
                for i in 0..64 {
                    let t = i as f32 / 64.0 * std::f32::consts::TAU;
                    pts.push(egui::pos2(c.x + rx * t.cos(), c.y + ry * t.sin()));
                }
                painter.add(egui::Shape::closed_line(pts, stroke));
            }
            Shape::Pen { points, .. } => {
                let pts: Vec<egui::Pos2> = points.iter().map(|p| k(*p)).collect();
                if pts.len() > 1 {
                    painter.add(egui::Shape::line(pts, stroke));
                }
            }
            Shape::Marker { a, b, color, .. } => {
                let r = egui::Rect::from_two_pos(k(*a), k(*b));
                let mut fill = c32(*color);
                fill = egui::Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 90);
                painter.rect_filled(r, 0, fill);
                painter.rect_stroke(
                    r,
                    0,
                    egui::Stroke::new(
                        w * 0.7,
                        egui::Color32::from_rgba_unmultiplied(200, 200, 200, 110),
                    ),
                    egui::StrokeKind::Middle,
                );
            }
            Shape::Blur { a, b } => {
                let r = egui::Rect::from_two_pos(k(*a), k(*b));
                painter.rect_filled(r, 0, egui::Color32::from_black_alpha(45));
                for s in egui::Shape::dashed_line(
                    &[
                        r.left_top(),
                        r.right_top(),
                        r.right_bottom(),
                        r.left_bottom(),
                        r.left_top(),
                    ],
                    egui::Stroke::new(1.5, egui::Color32::WHITE),
                    6.0,
                    4.0,
                ) {
                    painter.add(s);
                }
            }
            Shape::Text { .. } => {}
        }
    }

    // ------------------------------------------------------------------- ui

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Action {
        let ctx = ui.ctx().clone();
        let mut action = Action::None;
        let screen = ctx.content_rect();

        let (esc, enter, undo, redo, del, copy_key, save_key, scroll_y) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::Enter),
                i.modifiers.command && i.key_pressed(egui::Key::Z) && !i.modifiers.shift,
                i.modifiers.command
                    && (i.key_pressed(egui::Key::Y)
                        || (i.modifiers.shift && i.key_pressed(egui::Key::Z))),
                i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                i.modifiers.command && i.key_pressed(egui::Key::C),
                i.modifiers.command && i.key_pressed(egui::Key::S),
                i.smooth_scroll_delta.y,
            )
        });

        if self.text.is_some() {
            if esc {
                self.text = None;
                self.dirty = true;
            }
        } else {
            if esc {
                if self.selected.is_some() {
                    self.selected = None;
                } else {
                    action = Action::Cancel;
                }
            }
            if del && self.selected.is_some() {
                self.remove_selected();
            }
            if enter && self.sel.is_some() {
                action = Action::Copy;
            }
            if undo {
                if let Some(s) = self.shapes.pop() {
                    self.redo.push(s);
                    self.selected = None;
                    self.dirty = true;
                }
            }
            if redo {
                if let Some(s) = self.redo.pop() {
                    self.shapes.push(s);
                    self.selected = None;
                    self.dirty = true;
                }
            }
        }


        let has_sel = self.sel.is_some();
        if copy_key && self.text.is_none() && has_sel {
            action = Action::Copy;
        }
        if save_key && self.text.is_none() && has_sel {
            action = Action::Save;
        }

        // Хоткеи инструментов (когда не вводим текст)
        if self.text.is_none() {
            let (k_v, k_a, k_r, k_e, k_p, k_m, k_b, k_t, k_i) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::V),
                    i.key_pressed(egui::Key::A),
                    i.key_pressed(egui::Key::R),
                    i.key_pressed(egui::Key::E),
                    i.key_pressed(egui::Key::P),
                    i.key_pressed(egui::Key::M),
                    i.key_pressed(egui::Key::B),
                    i.key_pressed(egui::Key::T),
                    i.key_pressed(egui::Key::I),
                )
            });
            if k_v { self.tool = Tool::Select; }
            if k_a { self.tool = Tool::Arrow; }
            if k_r { self.tool = Tool::Rect; }
            if k_e { self.tool = Tool::Ellipse; }
            if k_p { self.tool = Tool::Pen; }
            if k_m { self.tool = Tool::Marker; }
            if k_b { self.tool = Tool::Blur; }
            if k_t { self.tool = Tool::Text; }
            if k_i { self.tool = Tool::Pipette; }

            // колесо мыши: толщина / размер текста
            if scroll_y.abs() > 0.0 {
                let dir = if scroll_y > 0.0 { 1.0 } else { -1.0 };
                let over_toolbar = ctx.input(|i| i.pointer.hover_pos().map(|p| self.toolbar_rect.contains(p)).unwrap_or(false));
                if !over_toolbar {
                    let selected_text = self.selected.and_then(|i| self.shapes.get(i)).map(|s| matches!(s, Shape::Text { .. })).unwrap_or(false);
                    if self.tool == Tool::Text || selected_text {
                        self.text_scale = (self.text_scale * (1.0 + dir * 0.08)).clamp(0.4, 5.0);
                        if let Some(idx) = self.selected {
                            if let Some(Shape::Text { size, .. }) = self.shapes.get_mut(idx) {
                                *size = (*size * (1.0 + dir * 0.08)).clamp(8.0, 220.0);
                                self.dirty = true;
                            }
                        }
                    } else {
                        self.stroke_scale = (self.stroke_scale * (1.0 + dir * 0.08)).clamp(0.3, 6.0);
                        if let Some(idx) = self.selected {
                            if let Some(w) = self.shapes.get_mut(idx).and_then(|s| s.width_mut()) {
                                *w = (*w * (1.0 + dir * 0.08)).clamp(1.0, 60.0);
                                self.dirty = true;
                            }
                        }
                    }
                }
            }
        }
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let pressed = ctx.input(|i| i.pointer.primary_pressed());
        let released = ctx.input(|i| i.pointer.primary_released());
        let down = ctx.input(|i| i.pointer.primary_down());

        // Рисуем тулбар до холста: свежий rect на этом же кадре.
        let toolbar_id = egui::Id::new("rustshot-toolbar");
        if self.text.is_none() {
            action = self.toolbar(&ctx, action);
        }
        let over_toolbar = pointer.map(|p| self.toolbar_rect.contains(p)).unwrap_or(false);
        let toolbar_dragging = ctx.is_being_dragged(toolbar_id) || ctx.dragged_id() == Some(toolbar_id);
        let block_canvas = over_toolbar || toolbar_dragging;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let painter = ui.painter().clone();
                // ВАЖНО: НЕ используем click_and_drag() на всём холсте — иначе egui тянет окно/viewport.
                // Холст только рисует; все drag'и выделения мы ведём сами через input() выше.
                let resp = ui.interact(
                    screen,
                    egui::Id::new("rustshot-surface"),
                    egui::Sense::click(),
                );
                let _ = resp;

                self.ensure_texture(&ctx);
                if let Some(tex) = &self.texture {
                    painter.image(
                        tex.id(),
                        screen,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                }

                let dim = egui::Color32::from_black_alpha(120);
                match self.sel {
                    Some(sel) => {
                        painter.rect_filled(
                            egui::Rect::from_min_max(
                                screen.min,
                                egui::pos2(screen.max.x, sel.min.y),
                            ),
                            0,
                            dim,
                        );
                        painter.rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(screen.min.x, sel.max.y),
                                screen.max,
                            ),
                            0,
                            dim,
                        );
                        painter.rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(screen.min.x, sel.min.y),
                                egui::pos2(sel.min.x, sel.max.y),
                            ),
                            0,
                            dim,
                        );
                        painter.rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(sel.max.x, sel.min.y),
                                egui::pos2(screen.max.x, sel.max.y),
                            ),
                            0,
                            dim,
                        );

                        painter.rect_stroke(
                            sel,
                            0,
                            egui::Stroke::new(1.0, ACCENT),
                            egui::StrokeKind::Outside,
                        );

                        // ручки: углы + середины сторон
                        for hp in handle_points(sel) {
                            painter.rect_filled(
                                egui::Rect::from_center_size(
                                    hp,
                                    egui::vec2(HANDLE_SIZE, HANDLE_SIZE),
                                ),
                                1,
                                egui::Color32::WHITE,
                            );
                            painter.rect_stroke(
                                egui::Rect::from_center_size(
                                    hp,
                                    egui::vec2(HANDLE_SIZE, HANDLE_SIZE),
                                ),
                                1,
                                egui::Stroke::new(1.0, ACCENT),
                                egui::StrokeKind::Outside,
                            );
                        }

                        let w = (sel.width() * self.scale).round() as i32;
                        let h = (sel.height() * self.scale).round() as i32;
                        let label = format!("{w} × {h}");
                        let lp = egui::pos2(sel.min.x, (sel.min.y - 22.0).max(4.0));
                        let galley = painter.layout_no_wrap(
                            label,
                            egui::FontId::monospace(12.0),
                            egui::Color32::WHITE,
                        );
                        let bg =
                            egui::Rect::from_min_size(lp, galley.size() + egui::vec2(10.0, 4.0));
                        painter.rect_filled(bg, 3, egui::Color32::from_black_alpha(190));
                        painter.galley(bg.min + egui::vec2(5.0, 2.0), galley, egui::Color32::WHITE);
                    }
                    None => {
                        painter.rect_filled(screen, 0, dim);
                        if let Some(p) = pointer {
                            let c = egui::Color32::from_white_alpha(200);
                            painter.line_segment(
                                [egui::pos2(p.x, screen.min.y), egui::pos2(p.x, screen.max.y)],
                                egui::Stroke::new(1.0, c),
                            );
                            painter.line_segment(
                                [egui::pos2(screen.min.x, p.y), egui::pos2(screen.max.x, p.y)],
                                egui::Stroke::new(1.0, c),
                            );
                        }
                        let hint = "Выдели область мышью   ·   Esc — отмена";
                        let galley = painter.layout_no_wrap(
                            hint.to_string(),
                            egui::FontId::proportional(15.0),
                            egui::Color32::WHITE,
                        );
                        let fm = self.focus_monitor_rect();
                        let pos = egui::pos2(
                            fm.center().x - galley.size().x / 2.0,
                            fm.min.y + 40.0,
                        );
                        let bg = egui::Rect::from_min_size(
                            pos - egui::vec2(12.0, 8.0),
                            galley.size() + egui::vec2(24.0, 16.0),
                        );
                        painter.rect_filled(bg, 6, egui::Color32::from_black_alpha(180));
                        painter.galley(pos, galley, egui::Color32::WHITE);
                    }
                }

                // подсветка выбранной фигуры + крестик удаления
                if let Some(idx) = self.selected {
                    if let Some(s) = self.shapes.get(idx) {
                        let (a, b) = s.bounds();
                        let r =
                            egui::Rect::from_two_pos(self.to_pts(a), self.to_pts(b)).expand(4.0);
                        for line in egui::Shape::dashed_line(
                            &[
                                r.left_top(),
                                r.right_top(),
                                r.right_bottom(),
                                r.left_bottom(),
                                r.left_top(),
                            ],
                            egui::Stroke::new(1.6, ACCENT),
                            5.0,
                            4.0,
                        ) {
                            painter.add(line);
                        }
                        let c = r.left_top();
                        painter.circle_filled(c, 8.0, egui::Color32::from_rgb(200, 56, 56));
                        let m = |x: f32, y: f32| c + egui::vec2(x, y);
                        painter.line_segment(
                            [m(-3.0, -3.0), m(3.0, 3.0)],
                            egui::Stroke::new(1.7, egui::Color32::WHITE),
                        );
                        painter.line_segment(
                            [m(3.0, -3.0), m(-3.0, 3.0)],
                            egui::Stroke::new(1.7, egui::Color32::WHITE),
                        );
                    }
                }

                // взаимодействие
                if self.text.is_none() {
                    if pressed && !block_canvas {
                        if let Some(p) = pointer {
                            self.on_press(p);
                        }
                    }
                    if down && !matches!(self.drag, Drag::None) {
                        if let Some(p) = pointer {
                            self.on_drag(p, screen);
                        }
                    }
                    if released && !matches!(self.drag, Drag::None) {
                        self.on_release(pointer);
                    }
                }

                // живой предпросмотр
                // Превью инструмента
                if matches!(self.drag, Drag::Draw) {
                    if let Some(p) = pointer {
                        if let Some(shape) = self.live_shape(p) {
                            self.paint_preview(&painter, &shape);
                        }
                    }
                }

                self.update_cursor(&ctx, pointer);
            });

        // Поле ввода текста
        let text_pos = self.text.as_ref().map(|t| self.to_pts(t.at));
        let text_col = c32(self.color);
        if let (Some(t), Some(pos)) = (&mut self.text, text_pos) {
            let font = t.size / self.scale;
            let mut commit = false;
            let mut cancel = false;
            egui::Area::new(egui::Id::new("rustshot-text"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_black_alpha(180))
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_gray(90)))
                        .inner_margin(4)
                        .show(ui, |ui| {
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut t.text)
                                    .font(egui::FontId::proportional(font.max(10.0)))
                                    .text_color(text_col)
                                    .desired_width(280.0)
                                    .hint_text("текст…"),
                            );
                            if t.first_frame {
                                r.request_focus();
                                t.first_frame = false;
                            }
                            if r.lost_focus() && !t.first_frame {
                                commit = true;
                            }
                            ui.horizontal(|ui| {
                                if ui.small_button("OK").clicked() {
                                    commit = true;
                                }
                                if ui.small_button("отмена").clicked() {
                                    cancel = true;
                                }
                                ui.label(
                                    egui::RichText::new("Enter — готово")
                                        .small()
                                        .color(egui::Color32::GRAY),
                                );
                            });
                        });
                });
            if cancel {
                let t = self.text.take().unwrap();
                // if editing existing text and cancelled, restore it
                if let Some(idx) = t.original_index {
                    let shape = Shape::Text { at: t.at, text: t.text, size: t.size, color: t.color };
                    let idx = idx.min(self.shapes.len());
                    self.shapes.insert(idx, shape);
                    self.selected = Some(idx);
                    self.dirty = true;
                }
            } else if commit && self.text.is_some() {
                let t = self.text.take().unwrap();
                if !t.text.trim().is_empty() {
                    let shape = Shape::Text { at: t.at, text: t.text, size: t.size, color: t.color };
                    if let Some(idx) = t.original_index {
                        let idx = idx.min(self.shapes.len());
                        self.shapes.insert(idx, shape);
                        self.selected = Some(idx);
                    } else {
                        self.shapes.push(shape);
                        self.selected = Some(self.shapes.len() - 1);
                    }
                    self.redo.clear();
                    self.dirty = true;
                } else if let Some(idx) = t.original_index {
                    // edited to empty => delete
                    self.selected = None;
                    let _ = idx;
                    self.dirty = true;
                }
            }
        }


        // тост
        if let Some((msg, until)) = self.toast.clone() {
            if ctx.input(|i| i.time) < until {
                let galley = ctx.fonts_mut(|f| {
                    f.layout_no_wrap(
                        msg.clone(),
                        egui::FontId::proportional(14.0),
                        egui::Color32::WHITE,
                    )
                });
                let fm = self.focus_monitor_rect();
                let pos = egui::pos2(
                    fm.center().x - galley.size().x / 2.0,
                    fm.max.y - 80.0,
                );
                let bg = egui::Rect::from_min_size(
                    pos - egui::vec2(14.0, 9.0),
                    galley.size() + egui::vec2(28.0, 18.0),
                );
                let p = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Tooltip,
                    egui::Id::new("rustshot-toast"),
                ));
                p.rect_filled(bg, 8, egui::Color32::from_rgb(30, 30, 34));
                p.rect_stroke(
                    bg,
                    8,
                    egui::Stroke::new(1.0, egui::Color32::from_gray(80)),
                    egui::StrokeKind::Inside,
                );
                p.galley(pos, galley, egui::Color32::WHITE);
                ctx.request_repaint();
            } else {
                self.toast = None;
            }
        }

        action
    }

    /// Тулбар: всегда внизу по центру, не привязан к выделению.
    fn toolbar(&mut self, ctx: &egui::Context, mut action: Action) -> Action {
        let has_sel = self.sel.is_some();
        let sel_text = self
            .selected
            .and_then(|i| self.shapes.get(i))
            .map(|s| matches!(s, Shape::Text { .. }))
            .unwrap_or(false);
        let show_colors =
            self.selected.is_some() || !matches!(self.tool, Tool::Select | Tool::Blur);
        let show_font = sel_text || self.tool == Tool::Text;
        let fm = self.focus_monitor_rect();
        let anchor = egui::pos2(fm.center().x, fm.max.y);
        let target = anchor + self.toolbar_offset;
        let area = egui::Area::new(egui::Id::new("rustshot-toolbar"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .current_pos(target)
            .constrain(true)
            .interactable(true)
            .movable(true);
        let resp = area
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(26, 26, 31))
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_gray(64)))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(6, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;



                            let tools: [(Tool, Icon); 9] = [
                                (Tool::Select, Icon::Select),
                                (Tool::Arrow, Icon::Arrow),
                                (Tool::Rect, Icon::Rect),
                                (Tool::Ellipse, Icon::Ellipse),
                                (Tool::Pen, Icon::Pen),
                                (Tool::Marker, Icon::Marker),
                                (Tool::Blur, Icon::Blur),
                                (Tool::Text, Icon::Text),
                                (Tool::Pipette, Icon::Pipette),
                            ];
                            for (tool, icon) in tools {
                                if icon_button(ui, icon, tool.label(), true, self.tool == tool)
                                    .clicked()
                                {
                                    self.tool = tool;
                                }
                            }

                            ui.separator();

                            if icon_button(
                                ui,
                                Icon::Undo,
                                "Отменить (Ctrl+Z)",
                                !self.shapes.is_empty(),
                                false,
                            )
                            .clicked()
                            {
                                if let Some(s) = self.shapes.pop() {
                                    self.redo.push(s);
                                    self.selected = None;
                                    self.dirty = true;
                                }
                            }
                            if icon_button(
                                ui,
                                Icon::Redo,
                                "Вернуть (Ctrl+Shift+Z)",
                                !self.redo.is_empty(),
                                false,
                            )
                            .clicked()
                            {
                                if let Some(s) = self.redo.pop() {
                                    self.shapes.push(s);
                                    self.selected = None;
                                    self.dirty = true;
                                }
                            }
                            if icon_button(
                                ui,
                                Icon::Trash,
                                "Удалить фигуру (Delete)",
                                self.selected.is_some(),
                                false,
                            )
                            .clicked()
                            {
                                self.remove_selected();
                            }

                            ui.separator();

                            if icon_button(ui, Icon::Ocr, "Распознать текст", has_sel, false)
                                .clicked()
                            {
                                action = Action::Ocr;
                            }
                            if icon_button(ui, Icon::Save, "Сохранить в файл…", has_sel, false)
                                .clicked()
                            {
                                action = Action::Save;
                            }
                            if icon_button(
                                ui,
                                Icon::Copy,
                                "Скопировать в буфер (Enter)",
                                has_sel,
                                false,
                            )
                            .clicked()
                            {
                                action = Action::Copy;
                            }

                            ui.separator();

                            if icon_button(ui, Icon::Close, "Закрыть (Esc)", true, false).clicked()
                            {
                                action = Action::Cancel;
                            }
                        });

                        if show_colors || show_font {
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if show_colors {
                                    for c in annotate::PALETTE {
                                        if swatch(ui, c, self.color == c).clicked() {
                                            self.color = c;
                                            if let Some(idx) = self.selected {
                                                if let Some(s) = self.shapes.get_mut(idx) {
                                                    s.set_color(c);
                                                    self.dirty = true;
                                                }
                                            }
                                        }
                                    }
                                }
                                if show_colors && show_font {
                                    ui.separator();
                                }
                                if show_font {
                                    let px = if sel_text {
                                        match self.selected.and_then(|i| self.shapes.get(i)) {
                                            Some(Shape::Text { size, .. }) => *size,
                                            _ => {
                                                annotate::text_size(self.base.height())
                                                    * self.text_scale
                                            }
                                        }
                                    } else {
                                        annotate::text_size(self.base.height()) * self.text_scale
                                    };
                                    ui.label(
                                        egui::RichText::new("шрифт")
                                            .small()
                                            .color(egui::Color32::from_gray(150)),
                                    );
                                    if ui
                                        .small_button("A−")
                                        .on_hover_text("Меньше шрифт")
                                        .clicked()
                                    {
                                        self.step_text_size(-1.0);
                                    }
                                    ui.label(
                                        egui::RichText::new(format!("{px:.0} px"))
                                            .monospace()
                                            .color(egui::Color32::WHITE),
                                    );
                                    if ui
                                        .small_button("A+")
                                        .on_hover_text("Больше шрифт")
                                        .clicked()
                                    {
                                        self.step_text_size(1.0);
                                    }
                                }
                            });
                        }
                    });
            });

        let r = resp.response.rect;
        self.toolbar_rect = r;

        // Перетаскивание: запоминаем смещение относительно монитора с курсором
        if resp.response.drag_stopped() {
            let bottom_center = egui::pos2(r.center().x, r.max.y);
            self.toolbar_offset = bottom_center - anchor;
            ctx.request_repaint();
        }

        // Двойной клик по тулбару — вернуть на дефолтную позицию
        let dbl = ctx.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary));
        if dbl {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                if r.contains(pos) {
                    self.toolbar_offset = egui::vec2(0.0, -24.0);
                    ctx.request_repaint();
                }
            }
        }
        action
    }

    fn step_text_size(&mut self, dir: f32) {
        let base = annotate::text_size(self.base.height());
        if let Some(idx) = self.selected {
            if let Some(Shape::Text { size, .. }) = self.shapes.get_mut(idx) {
                *size = (*size + dir * base * 0.12).clamp(8.0, 400.0);
                self.dirty = true;
                return;
            }
        }
        self.text_scale = (self.text_scale + dir * 0.12).clamp(0.35, 4.0);
    }
}

// ------------------------------------------------------------------ хелперы

fn c32(c: annotate::Color) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

fn swatch(ui: &mut egui::Ui, c: annotate::Color, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.circle_filled(rect.center(), 9.0, egui::Color32::from_white_alpha(28));
    }
    p.circle_filled(rect.center(), 7.0, c32(c));
    let ring = if active {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_gray(90)
    };
    p.circle_stroke(
        rect.center(),
        8.4,
        egui::Stroke::new(if active { 2.0 } else { 1.0 }, ring),
    );
    resp.on_hover_text("Цвет")
}

fn handle_points(sel: egui::Rect) -> [egui::Pos2; 8] {
    let c = sel.center();
    [
        sel.left_top(),
        sel.right_top(),
        sel.left_bottom(),
        sel.right_bottom(),
        egui::pos2(c.x, sel.min.y),
        egui::pos2(c.x, sel.max.y),
        egui::pos2(sel.min.x, c.y),
        egui::pos2(sel.max.x, c.y),
    ]
}

fn hit_handle(sel: egui::Rect, p: egui::Pos2) -> Option<Handle> {
    let order = [
        Handle::Nw,
        Handle::Ne,
        Handle::Sw,
        Handle::Se,
        Handle::N,
        Handle::S,
        Handle::W,
        Handle::E,
    ];
    let pts = handle_points(sel);
    for (i, hp) in pts.iter().enumerate() {
        if hp.distance(p) <= HANDLE_HIT {
            return Some(order[i]);
        }
    }
    None
}

fn handle_cursor(h: Handle) -> egui::CursorIcon {
    match h {
        Handle::Nw | Handle::Se => egui::CursorIcon::ResizeNwSe,
        Handle::Ne | Handle::Sw => egui::CursorIcon::ResizeNeSw,
        Handle::N | Handle::S => egui::CursorIcon::ResizeVertical,
        Handle::W | Handle::E => egui::CursorIcon::ResizeHorizontal,
    }
}

fn resize_rect(start: egui::Rect, h: Handle, p: egui::Pos2, bounds: egui::Rect) -> egui::Rect {
    let px = p.x.clamp(bounds.min.x, bounds.max.x);
    let py = p.y.clamp(bounds.min.y, bounds.max.y);
    let mut min = start.min;
    let mut max = start.max;
    match h {
        Handle::Nw => {
            min = egui::pos2(px, py);
        }
        Handle::Ne => {
            min.y = py;
            max.x = px;
        }
        Handle::Sw => {
            min.x = px;
            max.y = py;
        }
        Handle::Se => {
            max = egui::pos2(px, py);
        }
        Handle::N => min.y = py,
        Handle::S => max.y = py,
        Handle::W => min.x = px,
        Handle::E => max.x = px,
    }
    // не даём схлопнуться / вывернуться
    if max.x - min.x < MIN_SEL {
        match h {
            Handle::Nw | Handle::Sw | Handle::W => min.x = max.x - MIN_SEL,
            _ => max.x = min.x + MIN_SEL,
        }
    }
    if max.y - min.y < MIN_SEL {
        match h {
            Handle::Nw | Handle::Ne | Handle::N => min.y = max.y - MIN_SEL,
            _ => max.y = min.y + MIN_SEL,
        }
    }
    egui::Rect::from_min_max(min, max)
}

fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    tip: &str,
    enabled: bool,
    selected: bool,
) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), sense);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 5, egui::Color32::from_rgb(58, 92, 158));
    } else if enabled && resp.hovered() {
        painter.rect_filled(rect, 5, egui::Color32::from_rgb(48, 48, 57));
    }
    let col = if !enabled {
        egui::Color32::from_rgb(88, 88, 96)
    } else if selected {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_rgb(216, 216, 222)
    };
    draw_icon(painter, rect, icon, col);
    resp.on_hover_text(tip)
}

fn draw_icon(painter: &egui::Painter, rect: egui::Rect, icon: Icon, col: egui::Color32) {
    let c = rect.center();
    let stroke = egui::Stroke::new(1.7, col);
    let thick = egui::Stroke::new(2.6, col);
    // координаты иконки: [-9..9] от центра
    let m = |x: f32, y: f32| c + egui::vec2(x, y);

    match icon {
        Icon::Select => {
            let r = egui::Rect::from_center_size(c, egui::vec2(15.0, 12.0));
            for s in egui::Shape::dashed_line(
                &[
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                    r.left_top(),
                ],
                stroke,
                3.0,
                2.5,
            ) {
                painter.add(s);
            }
        }
        Icon::Arrow => {
            let a = m(-6.0, 6.0);
            let b = m(6.0, -6.0);
            painter.line_segment([a, b], stroke);
            let d = (b - a).normalized();
            let n = egui::vec2(-d.y, d.x);
            painter.line_segment([b, b - d * 6.0 + n * 3.2], stroke);
            painter.line_segment([b, b - d * 6.0 - n * 3.2], stroke);
        }
        Icon::Rect => {
            painter.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(15.0, 12.0)),
                1,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        Icon::Ellipse => {
            painter.circle_stroke(c, 7.0, stroke);
        }
        Icon::Pen => {
            let mut pts = Vec::with_capacity(12);
            for i in 0..=12 {
                let t = i as f32 / 12.0;
                pts.push(m(-7.0 + 14.0 * t, (t * 3.4).sin() * 4.0));
            }
            painter.add(egui::Shape::line(pts, egui::Stroke::new(2.0, col)));
        }
        Icon::Marker => {
            painter.line_segment([m(-5.5, 5.0), m(5.5, -5.0)], egui::Stroke::new(5.0, col));
        }
        Icon::Blur => {
            let alphas = [1.0, 0.45, 0.8, 0.35, 1.0, 0.6, 0.75, 0.4, 1.0];
            for i in 0..3 {
                for j in 0..3 {
                    let a = alphas[i * 3 + j];
                    let cc = egui::Color32::from_rgba_unmultiplied(
                        col.r(),
                        col.g(),
                        col.b(),
                        (255.0 * a) as u8,
                    );
                    painter.rect_filled(
                        egui::Rect::from_center_size(
                            m(-5.0 + i as f32 * 5.0, -5.0 + j as f32 * 5.0),
                            egui::vec2(4.0, 4.0),
                        ),
                        0,
                        cc,
                    );
                }
            }
        }
        Icon::Text => {
            painter.text(
                c + egui::vec2(0.0, 1.0),
                egui::Align2::CENTER_CENTER,
                "A",
                egui::FontId::proportional(16.0),
                col,
            );
        }
        Icon::Undo | Icon::Redo => {
            let dir = if icon == Icon::Undo { -1.0 } else { 1.0 };
            let mut pts = Vec::with_capacity(16);
            for i in 0..=15 {
                let t = i as f32 / 15.0;
                let ang = (200.0 + 140.0 * t).to_radians();
                pts.push(m(dir * 6.0 * ang.cos(), 2.0 + 6.0 * ang.sin()));
            }
            painter.add(egui::Shape::line(pts.clone(), stroke));
            let tip = if icon == Icon::Undo {
                pts[0]
            } else {
                pts[pts.len() - 1]
            };
            painter.line_segment([tip, tip + egui::vec2(dir * 3.0, 3.6)], stroke);
            painter.line_segment([tip, tip + egui::vec2(dir * 3.9, -2.2)], stroke);
        }
        Icon::Ocr => {
            painter.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(15.0, 12.0)),
                1,
                stroke,
                egui::StrokeKind::Middle,
            );
            for (y, w) in [(-3.5f32, 8.0f32), (0.0, 9.0), (3.5, 6.0)] {
                painter.line_segment([m(-w / 2.0, y), m(w / 2.0, y)], egui::Stroke::new(1.4, col));
            }
        }
        Icon::Save => {
            painter.line_segment([m(0.0, -7.0), m(0.0, 2.0)], stroke);
            painter.line_segment([m(0.0, 2.0), m(-3.4, -1.4)], stroke);
            painter.line_segment([m(0.0, 2.0), m(3.4, -1.4)], stroke);
            let tray = vec![m(-6.5, 3.0), m(-6.5, 7.0), m(6.5, 7.0), m(6.5, 3.0)];
            painter.add(egui::Shape::line(tray, stroke));
        }
        Icon::Copy => {
            let r1 = egui::Rect::from_min_size(m(-7.0, -7.0), egui::vec2(9.5, 9.5));
            let r2 = egui::Rect::from_min_size(m(-2.5, -2.5), egui::vec2(9.5, 9.5));
            painter.rect_stroke(r1, 1.5, stroke, egui::StrokeKind::Middle);
            painter.rect_stroke(r2, 1.5, stroke, egui::StrokeKind::Middle);
        }
        Icon::Trash => {
            painter.line_segment([m(-6.5, -4.5), m(6.5, -4.5)], stroke);
            painter.line_segment([m(-2.5, -7.0), m(2.5, -7.0)], stroke);
            painter.add(egui::Shape::line(
                vec![m(-4.6, -3.2), m(-3.7, 7.0), m(3.7, 7.0), m(4.6, -3.2)],
                stroke,
            ));
            painter.line_segment([m(-1.7, -0.8), m(-1.7, 4.8)], egui::Stroke::new(1.4, col));
            painter.line_segment([m(1.7, -0.8), m(1.7, 4.8)], egui::Stroke::new(1.4, col));
        }
        Icon::Pipette => {
            // eyedropper-like icon
            let body = egui::Rect::from_center_size(m(2.0, -2.0), egui::vec2(7.5, 7.5));
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Middle);
            painter.line_segment([m(-1.5, 1.5), m(-7.0, 7.0)], stroke);
            painter.line_segment([m(-7.0, 7.0), m(-4.5, 7.0)], stroke);
            painter.line_segment([m(-7.0, 7.0), m(-7.0, 4.5)], stroke);
            painter.line_segment([m(5.5, -5.5), m(7.5, -7.5)], stroke);
            painter.line_segment([m(0.5, -5.5), m(5.5, -0.5)], egui::Stroke::new(1.2, col));
        }
        Icon::Close => {
            painter.line_segment([m(-5.0, -5.0), m(5.0, 5.0)], thick);
            painter.line_segment([m(5.0, -5.0), m(-5.0, 5.0)], thick);
        }
    }
}
