//! Cairo drawing of the dependency graph canvas: dot grid, capsules, node
//! boxes, patch cables, drag feedback and the minimap. Everything off
//! screen is culled; text is skipped where it would be unreadable.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;

use gtk::{cairo, pango};
use viscas_scene::{EdgeKind, NodeId};

use super::geom::{Cable, Camera, Rect, grid_step};
use super::model::{GraphModel, HEADER, Highlight, Tint, Visibility, Wire};
use crate::editors::scene_tree::model::Dot;
use crate::theme::model::{Color, GraphColors};

/// Below this screen scale (pixels per local unit) boxes drop their text.
const TEXT_SCALE: f64 = 0.33;
/// Minimap panel size and margin, in screen pixels.
pub const MINIMAP_W: f64 = 184.0;
pub const MINIMAP_H: f64 = 124.0;
const MINIMAP_MARGIN: f64 = 12.0;

/// What a node box shows besides geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeInfo {
    pub title: String,
    /// Second line: value preview, parameters, expression or error.
    pub detail: Option<String>,
    pub glyph: &'static str,
    pub color: Color,
    pub dot: Option<Dot>,
    /// Descendant count (capsules).
    pub contents: usize,
}

/// Colors the canvas needs beyond its own section.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub graph: GraphColors,
    pub ok: Color,
    pub danger: Color,
}

/// A cable being re-pointed: its drawn wire (if still on screen), the
/// free end (world) and the box it would plug into.
pub type Repoint = (Option<usize>, (f64, f64), Option<usize>);

/// One frame's input.
pub struct Frame<'a> {
    pub model: &'a GraphModel,
    pub vis: &'a Visibility,
    pub wires: &'a [Wire],
    pub info: &'a HashMap<NodeId, NodeInfo>,
    pub cam: Camera,
    pub size: (f64, f64),
    pub colors: Palette,
    pub font: &'a pango::FontDescription,
    pub texts: &'a TextCache,
    pub selected: &'a HashSet<NodeId>,
    pub highlight: &'a Highlight,
    /// Flow animation phase while hovering (moving dashes on lit cables).
    pub flow: Option<f64>,
    pub matches: Option<&'a HashSet<NodeId>>,
    pub hover_item: Option<usize>,
    pub hover_wire: Option<usize>,
    /// Box selection rectangle (screen).
    pub drag_box: Option<Rect>,
    /// Cable being re-pointed: hidden wire, free end (world), drop target.
    pub repoint: Option<Repoint>,
    pub minimap: bool,
    pub empty_capsule_text: &'a str,
}

impl Frame<'_> {
    fn dimmed(&self, id: NodeId) -> bool {
        self.matches.is_some_and(|m| !m.contains(&id))
    }

    fn screen(&self, r: &Rect) -> Rect {
        self.cam.rect_to_screen(r, self.size)
    }

    fn pt(&self, p: (f64, f64)) -> (f64, f64) {
        self.cam.to_screen(p, self.size)
    }
}

fn set(cr: &cairo::Context, c: Color) {
    let (r, g, b, a) = c.rgba_f64();
    cr.set_source_rgba(r, g, b, a);
}

fn set_dim(cr: &cairo::Context, c: Color, dim: bool) {
    set(
        cr,
        if dim {
            c.with_alpha(c.alpha() * 0.25)
        } else {
            c
        },
    );
}

fn rounded(cr: &cairo::Context, r: &Rect, radius: f64) {
    let rad = radius.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(r.right() - rad, r.y + rad, rad, -PI / 2.0, 0.0);
    cr.arc(r.right() - rad, r.bottom() - rad, rad, 0.0, PI / 2.0);
    cr.arc(r.x + rad, r.bottom() - rad, rad, PI / 2.0, PI);
    cr.arc(r.x + rad, r.y + rad, rad, PI, 1.5 * PI);
    cr.close_path();
}

/// Shaped text lines, kept between frames: a redraw that only moves the
/// camera a little, or animates the hover flow, reuses every layout. Keyed
/// by text, size (quarter pixels), width (pixels) and weight; cleared when
/// box texts or fonts change, and when it grows large (zooming makes new
/// sizes every frame).
#[derive(Default)]
pub struct TextCache {
    context: RefCell<Option<pango::Context>>,
    layouts: RefCell<HashMap<(String, u32, u32, bool), pango::Layout>>,
}

const TEXT_CACHE_MAX: usize = 4000;

impl TextCache {
    pub fn clear(&self) {
        self.layouts.borrow_mut().clear();
    }

    /// Binds the cache to this frame's cairo context (font options,
    /// resolution); layouts re-shape only if those changed.
    fn begin(&self, cr: &cairo::Context) {
        let mut ctx = self.context.borrow_mut();
        match ctx.as_ref() {
            Some(c) => pangocairo::functions::update_context(cr, c),
            None => *ctx = Some(pangocairo::functions::create_context(cr)),
        }
        if self.layouts.borrow().len() > TEXT_CACHE_MAX {
            self.clear();
        }
    }

    fn layout(
        &self,
        font: &pango::FontDescription,
        s: &str,
        width: f64,
        px: f64,
        bold: bool,
    ) -> Option<pango::Layout> {
        let key = (
            s.to_owned(),
            (px * 4.0).round() as u32,
            width.round() as u32,
            bold,
        );
        if let Some(l) = self.layouts.borrow().get(&key) {
            return Some(l.clone());
        }
        let layout = pango::Layout::new(self.context.borrow().as_ref()?);
        let mut f = font.clone();
        f.set_absolute_size(f64::from(key.1) / 4.0 * f64::from(pango::SCALE));
        f.set_weight(if bold {
            pango::Weight::Bold
        } else {
            pango::Weight::Normal
        });
        layout.set_font_description(Some(&f));
        layout.set_width(key.2 as i32 * pango::SCALE);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        layout.set_text(s);
        self.layouts.borrow_mut().insert(key, layout.clone());
        Some(layout)
    }
}

/// Draws one line of text at `(x, y)` (top-left), ellipsized to `width`
/// pixels. Returns the text width.
#[allow(clippy::too_many_arguments, reason = "a drawing primitive")]
fn text(
    cr: &cairo::Context,
    texts: &TextCache,
    font: &pango::FontDescription,
    s: &str,
    (x, y): (f64, f64),
    width: f64,
    px: f64,
    bold: bool,
) -> f64 {
    if width < 4.0 || px < 3.0 {
        return 0.0;
    }
    let Some(layout) = texts.layout(font, s, width, px, bold) else {
        return 0.0;
    };
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
    // Leave no current point behind: the next arc would draw a line
    // from it.
    cr.new_path();
    f64::from(layout.pixel_size().0)
}

pub fn draw(cr: &cairo::Context, f: &Frame<'_>) {
    let g = &f.colors.graph;
    set(cr, g.background);
    let _ = cr.paint();
    draw_grid(cr, f);

    f.texts.begin(cr);
    let layout = f.texts;
    let view = Rect::new(0.0, 0.0, f.size.0, f.size.1).inflate(8.0);

    // 1. Open capsule bodies (parents first, so nested ones sit on top).
    for (i, it) in f.model.items.iter().enumerate() {
        if f.vis.open[i] && f.screen(&it.rect).intersects(&view) {
            draw_capsule(cr, layout, f, i, true);
        }
    }
    // 2. Cables, under the boxes.
    draw_wires(cr, layout, f);
    // 3. Boxes and closed capsules.
    for (i, it) in f.model.items.iter().enumerate() {
        if !f.vis.shown[i] || f.vis.open[i] || !f.screen(&it.rect).intersects(&view) {
            continue;
        }
        if it.is_capsule() {
            draw_capsule(cr, layout, f, i, false);
        } else {
            draw_node(cr, layout, f, i);
        }
    }
    // 4. Interaction feedback.
    if let Some((_, _, Some(t))) = f.repoint {
        let r = f.screen(&f.model.items[t].rect).inflate(3.0);
        set(cr, g.port_active);
        cr.set_line_width(2.0);
        rounded(cr, &r, 9.0);
        let _ = cr.stroke();
    }
    if let Some(b) = f.drag_box {
        set(cr, g.selection.with_alpha(0.12));
        cr.rectangle(b.x, b.y, b.w, b.h);
        let _ = cr.fill_preserve();
        set(cr, g.selection.with_alpha(0.8));
        cr.set_line_width(1.0);
        cr.set_dash(&[4.0, 3.0], 0.0);
        let _ = cr.stroke();
        cr.set_dash(&[], 0.0);
    }
    if f.minimap {
        draw_minimap(cr, f);
    }
}

fn draw_grid(cr: &cairo::Context, f: &Frame<'_>) {
    let (step, fade) = grid_step(24.0, f.cam.zoom, 14.0);
    let vis = f.cam.visible(f.size);
    let dots = f.colors.graph.dots;
    for (level, alpha) in [(step, 0.35 + 0.65 * fade), (step * 4.0, 1.0)] {
        set(cr, dots.with_alpha(dots.alpha() * alpha));
        let size = if level > step { 2.0 } else { 1.0 };
        let x0 = (vis.x / level).floor() * level;
        let y0 = (vis.y / level).floor() * level;
        let mut y = y0;
        while y <= vis.bottom() {
            let mut x = x0;
            while x <= vis.right() {
                let (sx, sy) = f.pt((x, y));
                cr.rectangle(sx.floor(), sy.floor(), size, size);
                x += level;
            }
            y += level;
        }
        let _ = cr.fill();
    }
}

fn tint_color(g: &GraphColors, t: Tint) -> Color {
    match t {
        Tint::Focus => g.selection,
        Tint::Upstream => g.upstream,
        Tint::Downstream => g.downstream,
    }
}

/// Outline width and color for a box.
fn outline(f: &Frame<'_>, i: usize, base: Color) -> (Color, f64) {
    let g = &f.colors.graph;
    let id = f.model.items[i].id;
    if f.selected.contains(&id) {
        (g.selection, 2.0)
    } else if let Some(t) = f.highlight.item_tint(f.model, f.vis, i) {
        (tint_color(g, t), 1.6)
    } else if f.hover_item == Some(i) {
        (g.text_dim, 1.2)
    } else {
        (base, 1.0)
    }
}

fn draw_ports(cr: &cairo::Context, f: &Frame<'_>, i: usize, dim: bool) {
    let it = &f.model.items[i];
    let sc = f.cam.zoom * it.scale;
    let r = (4.0 * sc).clamp(1.5, 6.0);
    let g = &f.colors.graph;
    for p in [it.in_port(), it.out_port()] {
        let (x, y) = f.pt(p);
        cr.new_path();
        cr.arc(x, y, r, 0.0, 2.0 * PI);
        set_dim(cr, g.background, dim);
        let _ = cr.fill_preserve();
        set_dim(cr, g.port, dim);
        cr.set_line_width(1.2);
        let _ = cr.stroke();
    }
}

fn dot_color(f: &Frame<'_>, d: &Dot) -> Color {
    match d {
        Dot::Ok => f.colors.ok,
        Dot::Pending => f.colors.graph.text_dim,
        Dot::Error(_) => f.colors.danger,
    }
}

fn draw_node(cr: &cairo::Context, layout: &TextCache, f: &Frame<'_>, i: usize) {
    let it = &f.model.items[i];
    let g = &f.colors.graph;
    let r = f.screen(&it.rect);
    let sc = f.cam.zoom * it.scale;
    let dim = f.dimmed(it.id);
    let info = f.info.get(&it.id);
    if r.w < 3.0 {
        set_dim(cr, info.map_or(g.port, |n| n.color), dim);
        cr.rectangle(r.x, r.y, r.w.max(1.0), r.h.max(1.0));
        let _ = cr.fill();
        return;
    }
    let radius = 7.0 * sc;
    rounded(cr, &r, radius);
    set_dim(cr, g.capsule, dim);
    let _ = cr.fill_preserve();
    if let Some(t) = f.highlight.item_tint(f.model, f.vis, i) {
        set(cr, tint_color(g, t).with_alpha(0.13));
        let _ = cr.fill_preserve();
    }
    let (oc, ow) = outline(f, i, g.capsule_border);
    set_dim(cr, oc, dim);
    cr.set_line_width(ow);
    let _ = cr.stroke();

    // Accent strip in the node color.
    if let Some(n) = info {
        cr.save().ok();
        rounded(cr, &r, radius);
        cr.clip();
        set_dim(cr, n.color, dim);
        cr.rectangle(r.x, r.y, (4.0 * sc).max(1.0), r.h);
        let _ = cr.fill();
        cr.restore().ok();
    }
    if sc >= TEXT_SCALE
        && let Some(n) = info
    {
        set_dim(cr, n.color, dim);
        text(
            cr,
            layout,
            f.font,
            n.glyph,
            (r.x + 12.0 * sc, r.y + 8.0 * sc),
            22.0 * sc,
            13.0 * sc,
            true,
        );
        set_dim(cr, g.text, dim);
        text(
            cr,
            layout,
            f.font,
            &n.title,
            (r.x + 36.0 * sc, r.y + 8.0 * sc),
            r.w - 58.0 * sc,
            13.5 * sc,
            true,
        );
        if let Some(d) = &n.detail {
            let c = if matches!(n.dot, Some(Dot::Error(_))) {
                f.colors.danger
            } else {
                g.text_dim
            };
            set_dim(cr, c, dim);
            text(
                cr,
                layout,
                f.font,
                d,
                (r.x + 36.0 * sc, r.y + 31.0 * sc),
                r.w - 46.0 * sc,
                12.0 * sc,
                false,
            );
        }
        if let Some(d) = &n.dot {
            set_dim(cr, dot_color(f, d), dim);
            cr.arc(
                r.right() - 12.0 * sc,
                r.y + 15.0 * sc,
                3.5 * sc,
                0.0,
                2.0 * PI,
            );
            let _ = cr.fill();
        }
    }
    draw_ports(cr, f, i, dim);
}

fn draw_capsule(cr: &cairo::Context, layout: &TextCache, f: &Frame<'_>, i: usize, open: bool) {
    let it = &f.model.items[i];
    let g = &f.colors.graph;
    let r = f.screen(&it.rect);
    let sc = f.cam.zoom * it.scale;
    let dim = f.dimmed(it.id);
    let info = f.info.get(&it.id);
    if r.w < 3.0 {
        set_dim(cr, g.folder_border, dim);
        cr.rectangle(r.x, r.y, r.w.max(1.0), r.h.max(1.0));
        let _ = cr.fill();
        return;
    }
    let radius = (16.0 * sc).min(r.h / 2.0);
    if !open {
        // A closed capsule looks like a little stack: its contents wait
        // inside.
        let back = Rect::new(r.x + 4.0 * sc, r.y + 4.0 * sc, r.w, r.h);
        rounded(cr, &back, radius);
        set_dim(
            cr,
            g.folder_border.with_alpha(g.folder_border.alpha() * 0.6),
            dim,
        );
        let _ = cr.fill();
    }
    rounded(cr, &r, radius);
    set_dim(cr, if open { g.folder } else { g.capsule }, dim);
    let _ = cr.fill_preserve();
    if let Some(t) = f.highlight.item_tint(f.model, f.vis, i).filter(|_| !open) {
        set(cr, tint_color(g, t).with_alpha(0.13));
        let _ = cr.fill_preserve();
    }
    let (oc, ow) = outline(f, i, g.folder_border);
    set_dim(cr, oc, dim);
    cr.set_line_width(ow);
    if open {
        cr.set_dash(&[6.0, 4.0], 0.0);
    }
    let _ = cr.stroke();
    cr.set_dash(&[], 0.0);
    // Header rule.
    let hy = r.y + HEADER * sc;
    set_dim(cr, g.folder_border, dim);
    cr.set_line_width(1.0);
    cr.move_to(r.x + radius * 0.5, hy.floor() + 0.5);
    cr.line_to(r.right() - radius * 0.5, hy.floor() + 0.5);
    let _ = cr.stroke();

    if sc >= TEXT_SCALE
        && let Some(n) = info
    {
        // Header text stops growing past 160 %: deep inside a capsule its
        // title is a label, not a billboard.
        let ts = sc.min(1.6);
        let ty = r.y + (HEADER * sc - 17.0 * ts) / 2.0;
        let count = match n.contents {
            1 => "1 node".to_owned(),
            k => format!("{k} nodes"),
        };
        set_dim(cr, g.text_dim, dim);
        text(
            cr,
            layout,
            f.font,
            &count,
            (r.right() - 90.0 * ts, ty + 2.0 * ts),
            80.0 * ts,
            10.5 * ts,
            false,
        );
        set_dim(cr, n.color, dim);
        text(
            cr,
            layout,
            f.font,
            if open { "▾" } else { "▸" },
            (r.x + 14.0 * ts, ty),
            20.0 * ts,
            13.0 * ts,
            true,
        );
        set_dim(cr, g.text, dim);
        text(
            cr,
            layout,
            f.font,
            &n.title,
            (r.x + 32.0 * ts, ty),
            r.w - 130.0 * ts,
            12.5 * ts,
            true,
        );
        if !open {
            draw_summary(cr, layout, f, i, &r, sc, dim);
        }
    }
    if !open || sc >= TEXT_SCALE {
        draw_ports(cr, f, i, dim);
    }
}

/// Body of a closed capsule: a dot per child in its color, or a quip when
/// it is empty.
#[allow(clippy::too_many_arguments, reason = "drawing helper")]
fn draw_summary(
    cr: &cairo::Context,
    layout: &TextCache,
    f: &Frame<'_>,
    i: usize,
    r: &Rect,
    sc: f64,
    dim: bool,
) {
    let it = &f.model.items[i];
    let g = &f.colors.graph;
    if it.children.is_empty() {
        set_dim(cr, g.text_dim, dim);
        text(
            cr,
            layout,
            f.font,
            f.empty_capsule_text,
            (r.x + 16.0 * sc, r.y + (HEADER + 14.0) * sc),
            r.w - 32.0 * sc,
            11.0 * sc,
            false,
        );
        return;
    }
    let step = 14.0 * sc;
    let cols = (((r.w - 32.0 * sc) / step).floor() as usize).max(1);
    let rows = (((r.h - (HEADER + 24.0) * sc) / step).floor() as usize).max(1);
    for (k, &c) in it.children.iter().take(cols * rows).enumerate() {
        let id = f.model.items[c].id;
        let color = f.info.get(&id).map_or(g.port, |n| n.color);
        let x = r.x + 16.0 * sc + (k % cols) as f64 * step + step / 2.0;
        let y = r.y + (HEADER + 12.0) * sc + (k / cols) as f64 * step + step / 2.0;
        set_dim(cr, color, dim || f.dimmed(id));
        if f.model.items[c].is_capsule() {
            cr.rectangle(x - 4.0 * sc, y - 4.0 * sc, 8.0 * sc, 8.0 * sc);
        } else {
            cr.arc(x, y, 4.0 * sc, 0.0, 2.0 * PI);
        }
        let _ = cr.fill();
    }
}

fn cable_path(cr: &cairo::Context, f: &Frame<'_>, c: &Cable) {
    let (p0, p1, p2, p3) = (f.pt(c.p0), f.pt(c.p1), f.pt(c.p2), f.pt(c.p3));
    cr.move_to(p0.0, p0.1);
    cr.curve_to(p1.0, p1.1, p2.0, p2.1, p3.0, p3.1);
}

/// Color of a lit wire: upstream of the focus or downstream of it.
fn lit_color(f: &Frame<'_>, w: &Wire) -> Color {
    let g = &f.colors.graph;
    let h = f.highlight;
    let into_focus = w
        .edges
        .iter()
        .any(|&(dep, _)| h.focus == Some(dep) || h.up.contains(&dep));
    if into_focus { g.upstream } else { g.downstream }
}

fn draw_wires(cr: &cairo::Context, layout: &TextCache, f: &Frame<'_>) {
    let g = &f.colors.graph;
    let vis_world = f.cam.visible(f.size).inflate(40.0 / f.cam.zoom);
    let hidden = f.repoint.and_then(|(w, _, _)| w);
    // Dark cables first, lit ones on top.
    let mut order: Vec<(bool, usize)> = f
        .wires
        .iter()
        .enumerate()
        .map(|(i, w)| (f.highlight.wire_lit(w) || f.hover_wire == Some(i), i))
        .collect();
    order.sort();
    for (lit, wi) in order {
        if hidden == Some(wi) {
            continue;
        }
        let w = &f.wires[wi];
        let c = w.cable(f.model);
        if !c.bounds().intersects(&vis_world) {
            continue;
        }
        let (a, b) = (&f.model.items[w.from], &f.model.items[w.to]);
        let sc = f.cam.zoom * a.scale.min(b.scale);
        let dim = f.dimmed(a.id) && f.dimmed(b.id);
        let bundle = w.edges.len() > 1;
        let mut width = (1.8 * sc).clamp(0.7, 3.0) * if bundle { 1.5 } else { 1.0 };
        let base = match w.kind {
            EdgeKind::Reads => g.wire,
            EdgeKind::Writes => g.write_wire,
        };
        let color = if lit { lit_color(f, w) } else { base };
        if lit {
            width *= 1.5;
        }
        if f.hover_wire == Some(wi) {
            width *= 1.4;
        }
        cable_path(cr, f, &c);
        set_dim(cr, color, dim);
        cr.set_line_width(width);
        if w.kind == EdgeKind::Writes {
            cr.set_dash(&[7.0, 4.0], 0.0);
        }
        let _ = cr.stroke();
        cr.set_dash(&[], 0.0);
        if lit && let Some(phase) = f.flow {
            // Signal flowing from the input to the dependent.
            cable_path(cr, f, &c);
            set(cr, color.mix(g.text, 0.55));
            cr.set_line_width(width * 0.8);
            cr.set_dash(&[3.0, 11.0], -phase * 28.0);
            cr.set_line_cap(cairo::LineCap::Round);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
            cr.set_line_cap(cairo::LineCap::Butt);
        }
        // Plug at the dependent's end.
        let end = f.pt(c.p3);
        cr.arc(end.0, end.1, (2.6 * sc).clamp(1.2, 4.0), 0.0, 2.0 * PI);
        set_dim(cr, if lit { g.port_active } else { color }, dim);
        let _ = cr.fill();
        if bundle && sc >= TEXT_SCALE {
            let mid = f.pt(c.point(0.5));
            let label = format!("×{}", w.edges.len());
            let r = Rect::new(mid.0 - 12.0, mid.1 - 8.0, 24.0, 16.0);
            rounded(cr, &r, 8.0);
            set(cr, g.background);
            let _ = cr.fill_preserve();
            set_dim(cr, color, dim);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
            set_dim(cr, g.text_dim, dim);
            text(
                cr,
                layout,
                f.font,
                &label,
                (r.x + 4.0, r.y + 1.0),
                22.0,
                10.0,
                false,
            );
        }
    }
    if let Some((Some(wi), end, _)) = f.repoint
        && let Some(w) = f.wires.get(wi)
        && let Some(b) = f.model.items.get(w.to)
    {
        // The grabbed cable follows the pointer from its dependent's end.
        let loose = Cable::between(end, b.in_port(), b.scale);
        cable_path(cr, f, &loose);
        set(cr, g.port_active);
        cr.set_line_width(2.4);
        let _ = cr.stroke();
        let (x, y) = f.pt(end);
        cr.arc(x, y, 5.0, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}

/// The minimap panel (screen) for a canvas of `size`.
pub fn minimap_panel(size: (f64, f64)) -> Rect {
    Rect::new(
        size.0 - MINIMAP_W - MINIMAP_MARGIN,
        size.1 - MINIMAP_H - MINIMAP_MARGIN,
        MINIMAP_W,
        MINIMAP_H,
    )
}

/// Uniform scale and offset mapping `world` into `panel` (centered, with
/// a small inset): `screen = offset + world * scale`.
pub fn minimap_map(world: &Rect, panel: &Rect) -> (f64, (f64, f64)) {
    let inset = panel.inflate(-6.0);
    let s = (inset.w / world.w.max(1e-9)).min(inset.h / world.h.max(1e-9));
    let (cx, cy) = world.center();
    let (px, py) = inset.center();
    (s, (px - cx * s, py - cy * s))
}

/// The world area the minimap shows: the graph plus the current view.
pub fn minimap_world(model: &GraphModel, cam: &Camera, size: (f64, f64)) -> Rect {
    let view = cam.visible(size);
    model
        .bounds()
        .map_or(view, |b| b.inflate(40.0).union(&view))
}

fn draw_minimap(cr: &cairo::Context, f: &Frame<'_>) {
    let g = &f.colors.graph;
    let panel = minimap_panel(f.size);
    rounded(cr, &panel, 6.0);
    set(cr, g.minimap);
    let _ = cr.fill_preserve();
    set(cr, g.folder_border);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    let world = minimap_world(f.model, &f.cam, f.size);
    let (s, (ox, oy)) = minimap_map(&world, &panel);
    let map = |r: &Rect| Rect::new(ox + r.x * s, oy + r.y * s, r.w * s, r.h * s);
    cr.save().ok();
    rounded(cr, &panel, 6.0);
    cr.clip();
    for it in &f.model.items {
        if it.depth > 1 {
            continue;
        }
        let r = map(&it.rect);
        let color = f.info.get(&it.id).map_or(g.port, |n| n.color);
        if it.is_capsule() {
            set(cr, g.folder_border);
            cr.rectangle(r.x, r.y, r.w.max(1.0), r.h.max(1.0));
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        } else {
            set_dim(cr, color, f.dimmed(it.id));
            cr.rectangle(r.x, r.y, r.w.max(1.5), r.h.max(1.5));
            let _ = cr.fill();
        }
    }
    let v = map(&f.cam.visible(f.size));
    set(cr, g.selection.with_alpha(0.06));
    cr.rectangle(v.x, v.y, v.w, v.h);
    let _ = cr.fill_preserve();
    set(cr, g.selection);
    cr.set_line_width(1.2);
    let _ = cr.stroke();
    cr.restore().ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimap_maps_world_into_the_panel() {
        let panel = minimap_panel((1000.0, 700.0));
        assert!(Rect::new(0.0, 0.0, 1000.0, 700.0).contains_rect(&panel));
        let world = Rect::new(-500.0, -100.0, 2000.0, 400.0);
        let (s, (ox, oy)) = minimap_map(&world, &panel);
        let mapped = Rect::new(ox + world.x * s, oy + world.y * s, world.w * s, world.h * s);
        assert!(panel.inflate(0.01).contains_rect(&mapped));
        // Centered and aspect-preserving.
        let (mx, my) = mapped.center();
        let (px, py) = panel.center();
        assert!((mx - px).abs() < 1e-9 && (my - py).abs() < 1e-9);
        assert!((mapped.w / mapped.h - 5.0).abs() < 1e-9);
    }
}
