//! The dependency graph as drawn (GTK-free, unit tested): every node of
//! the scene placed on the infinite canvas, folders as nested capsules.
//!
//! Each capsule (a folder, or any node with children) has its own local
//! frame: its children are laid out in it (stored positions from the node
//! props [`POS_X`]/[`POS_Y`], else the automatic layered layout) and the
//! frame is drawn shrunk inside the capsule body. Zooming in far enough
//! shows the children (semantic zoom); further out the capsule is a
//! summary box and the cables of its contents attach to it.

use std::collections::{HashMap, HashSet};

use viscas_scene::{EdgeKind, KindTag, Node, NodeId, NodeKind, PropValue, Scene, SceneError};

use super::geom::{Cable, Camera, Rect};
use super::layout;

/// Node props holding a node's position in its capsule's frame.
pub const POS_X: &str = "graph.x";
pub const POS_Y: &str = "graph.y";

/// Node box size, in local units.
pub const NODE_W: f64 = 184.0;
pub const NODE_H: f64 = 60.0;
/// Capsule header height, padding and minimum size, in local units.
pub const HEADER: f64 = 34.0;
pub const PAD: f64 = 18.0;
pub const CAPSULE_MIN_W: f64 = 200.0;
pub const CAPSULE_MIN_H: f64 = 92.0;
/// Children are drawn at most at this scale inside their capsule, and the
/// capsule body at most this big (local units) before they shrink more.
pub const MAX_CHILD_SCALE: f64 = 0.5;
pub const MAX_BODY_W: f64 = 640.0;
pub const MAX_BODY_H: f64 = 440.0;
/// A capsule opens (shows its children) once they are drawn at least
/// this many screen pixels per local unit.
pub const OPEN_SCALE: f64 = 0.3;

/// Whether `node` is drawn as a capsule.
pub fn is_capsule(node: &Node) -> bool {
    matches!(node.kind, NodeKind::Folder) || !node.children.is_empty()
}

/// The stored position of a node in its capsule's frame.
pub fn stored_position(node: &Node) -> Option<(f64, f64)> {
    let num = |key: &str| match node.props.get(key)? {
        PropValue::Float(f) if f.is_finite() => Some(*f),
        PropValue::Int(i) => Some(*i as f64),
        _ => None,
    };
    Some((num(POS_X)?, num(POS_Y)?))
}

fn tidy(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Stores positions (one undo step labelled `label`).
pub fn store_positions(
    scene: &mut Scene,
    moves: &[(NodeId, (f64, f64))],
    label: &str,
) -> Result<(), SceneError> {
    scene.transaction(label, |s| {
        for &(id, (x, y)) in moves {
            s.update(id, |c| {
                c.props.insert(POS_X.into(), PropValue::Float(tidy(x)));
                c.props.insert(POS_Y.into(), PropValue::Float(tidy(y)));
            })?;
        }
        Ok(())
    })
}

/// Forgets the stored positions of `ids` so the automatic layout places
/// them again (one undo step). Returns how many nodes had one.
pub fn clear_positions(scene: &mut Scene, ids: &[NodeId]) -> Result<usize, SceneError> {
    let placed: Vec<NodeId> = ids
        .iter()
        .copied()
        .filter(|&id| {
            scene
                .get(id)
                .is_some_and(|n| n.props.contains_key(POS_X) || n.props.contains_key(POS_Y))
        })
        .collect();
    if placed.is_empty() {
        return Ok(0);
    }
    scene.transaction("Re-layout graph", |s| {
        for &id in &placed {
            s.update(id, |c| {
                c.props.remove(POS_X);
                c.props.remove(POS_Y);
            })?;
        }
        Ok::<(), SceneError>(())
    })?;
    Ok(placed.len())
}

/// A capsule's interior: where its children's frame sits in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Interior {
    /// World position of the frame's local origin.
    pub origin: (f64, f64),
    /// World units per local unit of the children.
    pub scale: f64,
    /// The body area (world), below the header.
    pub body: Rect,
}

impl Interior {
    pub fn to_world(self, local: (f64, f64)) -> (f64, f64) {
        (
            self.origin.0 + local.0 * self.scale,
            self.origin.1 + local.1 * self.scale,
        )
    }

    #[cfg(test)]
    pub fn to_local(self, world: (f64, f64)) -> (f64, f64) {
        (
            (world.0 - self.origin.0) / self.scale,
            (world.1 - self.origin.1) / self.scale,
        )
    }
}

/// How a capsule's frame fits its body: content bounds and child scale.
/// Frozen while dragging so the capsule does not breathe under the
/// pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub bounds: Rect,
    pub k: f64,
    /// Capsule size in its parent's local units.
    pub size: (f64, f64),
}

impl Fit {
    fn new(bounds: Option<Rect>) -> Fit {
        let Some(b) = bounds else {
            return Fit {
                bounds: Rect::default(),
                k: MAX_CHILD_SCALE,
                size: (CAPSULE_MIN_W, CAPSULE_MIN_H),
            };
        };
        let k = MAX_CHILD_SCALE
            .min(MAX_BODY_W / b.w.max(1.0))
            .min(MAX_BODY_H / b.h.max(1.0))
            .max(0.02);
        let size = (
            (b.w * k + 2.0 * PAD).max(CAPSULE_MIN_W),
            (b.h * k + 2.0 * PAD + HEADER).max(CAPSULE_MIN_H),
        );
        Fit { bounds: b, k, size }
    }
}

/// One drawn box.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: NodeId,
    /// Index of the enclosing capsule's item.
    pub parent: Option<usize>,
    pub depth: usize,
    pub tag: KindTag,
    /// World rectangle.
    pub rect: Rect,
    /// World units per local unit (1 at the top level).
    pub scale: f64,
    /// Position in the parent frame (local units).
    pub local: (f64, f64),
    /// Capsule interior, for capsules.
    pub interior: Option<Interior>,
    pub children: Vec<usize>,
}

impl Item {
    pub fn is_capsule(&self) -> bool {
        self.interior.is_some()
    }

    /// The header strip (capsules) or the whole box.
    pub fn header(&self) -> Rect {
        if self.is_capsule() {
            Rect::new(self.rect.x, self.rect.y, self.rect.w, HEADER * self.scale)
        } else {
            self.rect
        }
    }

    fn port_y(&self) -> f64 {
        let local = if self.is_capsule() {
            HEADER / 2.0
        } else {
            NODE_H / 2.0
        };
        self.rect.y + local * self.scale
    }

    /// Output port (right side): cables to dependents leave here.
    pub fn out_port(&self) -> (f64, f64) {
        (self.rect.right(), self.port_y())
    }

    /// Input port (left side): cables from inputs arrive here.
    pub fn in_port(&self) -> (f64, f64) {
        (self.rect.x, self.port_y())
    }
}

/// The placed graph of a scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphModel {
    /// Depth-first (parents before children).
    pub items: Vec<Item>,
    pub index: HashMap<NodeId, usize>,
    pub roots: Vec<usize>,
    /// Scene edges `(dependent, input, kind)`.
    pub edges: Vec<(NodeId, NodeId, EdgeKind)>,
    /// Fit of every capsule (`None` = the top level).
    pub fits: HashMap<Option<NodeId>, Fit>,
}

/// Inputs that override the scene while dragging.
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    /// Positions being dragged (local units).
    pub positions: HashMap<NodeId, (f64, f64)>,
    /// Frozen capsule fits.
    pub fits: HashMap<Option<NodeId>, Fit>,
}

/// The child of `frame` containing `id` (`id` itself when its parent is
/// `frame`), if `id` lies inside `frame`.
fn lift(scene: &Scene, id: NodeId, frame: Option<NodeId>) -> Option<NodeId> {
    let mut cur = id;
    loop {
        let p = scene.parent(cur);
        if p == frame {
            return Some(cur);
        }
        cur = p?;
    }
}

/// A child of a frame: node, local position, local size.
type Placement = (NodeId, (f64, f64), (f64, f64));

struct Frame {
    /// Child, local position, local size.
    children: Vec<Placement>,
    fit: Fit,
}

impl GraphModel {
    pub fn build(scene: &Scene, over: &Overrides) -> GraphModel {
        let edges = scene.graph().edges();
        let mut frames: HashMap<Option<NodeId>, Frame> = HashMap::new();
        measure(scene, None, &edges, over, &mut frames);
        let mut m = GraphModel {
            edges,
            ..GraphModel::default()
        };
        let top = Interior {
            origin: (0.0, 0.0),
            scale: 1.0,
            body: Rect::default(),
        };
        m.roots = m.place(None, None, top, 0, &frames);
        m.fits = frames.into_iter().map(|(k, f)| (k, f.fit)).collect();
        m
    }

    fn place(
        &mut self,
        frame: Option<NodeId>,
        parent: Option<usize>,
        interior: Interior,
        depth: usize,
        frames: &HashMap<Option<NodeId>, Frame>,
    ) -> Vec<usize> {
        let Some(f) = frames.get(&frame) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(f.children.len());
        for &(id, local, size) in &f.children {
            let (x, y) = interior.to_world(local);
            let scale = interior.scale;
            let rect = Rect::new(x, y, size.0 * scale, size.1 * scale);
            let idx = self.items.len();
            let child_interior = frames.get(&Some(id)).map(|cf| {
                let fit = cf.fit;
                let body = Rect::new(
                    rect.x + PAD * scale,
                    rect.y + (HEADER + PAD) * scale,
                    rect.w - 2.0 * PAD * scale,
                    rect.h - (HEADER + 2.0 * PAD) * scale,
                );
                let inner_scale = scale * fit.k;
                let (cw, ch) = (fit.bounds.w * inner_scale, fit.bounds.h * inner_scale);
                Interior {
                    origin: (
                        body.x + (body.w - cw) / 2.0 - fit.bounds.x * inner_scale,
                        body.y + (body.h - ch) / 2.0 - fit.bounds.y * inner_scale,
                    ),
                    scale: inner_scale,
                    body,
                }
            });
            self.items.push(Item {
                id,
                parent,
                depth,
                tag: KindTag::Folder,
                rect,
                scale,
                local,
                interior: child_interior,
                children: Vec::new(),
            });
            self.index.insert(id, idx);
            out.push(idx);
            if let Some(ci) = child_interior {
                let kids = self.place(Some(id), Some(idx), ci, depth + 1, frames);
                self.items[idx].children = kids;
            }
        }
        out
    }

    /// Kind tags are filled in by the caller-independent pass below.
    pub fn with_tags(mut self, scene: &Scene) -> GraphModel {
        for it in &mut self.items {
            if let Some(n) = scene.get(it.id) {
                it.tag = n.kind.tag();
            }
        }
        self
    }

    /// Builds and tags (the usual entry point).
    pub fn of(scene: &Scene, over: &Overrides) -> GraphModel {
        GraphModel::build(scene, over).with_tags(scene)
    }

    pub fn item(&self, id: NodeId) -> Option<&Item> {
        self.index.get(&id).map(|&i| &self.items[i])
    }

    /// Bounds of everything.
    pub fn bounds(&self) -> Option<Rect> {
        Rect::bounds(self.roots.iter().map(|&i| self.items[i].rect))
    }

    /// Whether item `a` is `b` or one of its ancestors.
    pub fn is_ancestor_or_self(&self, a: usize, b: usize) -> bool {
        let mut cur = Some(b);
        while let Some(c) = cur {
            if c == a {
                return true;
            }
            cur = self.items[c].parent;
        }
        false
    }

    /// The interior a node's position is expressed in (its parent's, or
    /// the top-level frame).
    pub fn frame_of(&self, i: usize) -> Interior {
        match self.items[i].parent {
            Some(p) => self.items[p].interior.unwrap_or(TOP),
            None => TOP,
        }
    }
}

const TOP: Interior = Interior {
    origin: (0.0, 0.0),
    scale: 1.0,
    body: Rect::new(0.0, 0.0, 0.0, 0.0),
};

/// Lays out the children of `frame` (recursively measuring capsules) and
/// records the result in `frames`. Returns the capsule size for `frame`.
fn measure(
    scene: &Scene,
    frame: Option<NodeId>,
    edges: &[(NodeId, NodeId, EdgeKind)],
    over: &Overrides,
    frames: &mut HashMap<Option<NodeId>, Frame>,
) -> (f64, f64) {
    let kids: Vec<NodeId> = scene.children(frame).to_vec();
    let sizes: Vec<(f64, f64)> = kids
        .iter()
        .map(|&c| match scene.get(c) {
            Some(n) if is_capsule(n) => measure(scene, Some(c), edges, over, frames),
            _ => (NODE_W, NODE_H),
        })
        .collect();
    let pos_of: HashMap<NodeId, usize> = kids.iter().enumerate().map(|(i, &c)| (c, i)).collect();
    let mut positions: Vec<Option<(f64, f64)>> = kids
        .iter()
        .map(|&c| {
            over.positions
                .get(&c)
                .copied()
                .or_else(|| scene.get(c).and_then(stored_position))
        })
        .collect();
    let unplaced: Vec<usize> = (0..kids.len())
        .filter(|&i| positions[i].is_none())
        .collect();
    if !unplaced.is_empty() {
        let sub: HashMap<usize, usize> =
            unplaced.iter().enumerate().map(|(j, &i)| (i, j)).collect();
        let mut lifted: Vec<(usize, usize)> = Vec::new();
        for &(dep, input, kind) in edges {
            if kind != EdgeKind::Reads {
                continue;
            }
            let (Some(d), Some(u)) = (lift(scene, dep, frame), lift(scene, input, frame)) else {
                continue;
            };
            if d == u {
                continue;
            }
            if let (Some(&jd), Some(&ju)) = (
                pos_of.get(&d).and_then(|i| sub.get(i)),
                pos_of.get(&u).and_then(|i| sub.get(i)),
            ) && !lifted.contains(&(ju, jd))
            {
                lifted.push((ju, jd));
            }
        }
        let sub_sizes: Vec<(f64, f64)> = unplaced.iter().map(|&i| sizes[i]).collect();
        let auto = layout::layout(&sub_sizes, &lifted);
        // New boxes go below the ones the user placed.
        let placed = Rect::bounds(
            (0..kids.len())
                .filter_map(|i| positions[i].map(|p| Rect::new(p.0, p.1, sizes[i].0, sizes[i].1))),
        );
        let (ox, oy) = placed.map_or((0.0, 0.0), |r| (r.x, r.bottom() + 2.0 * layout::ROW_GAP));
        for (j, &i) in unplaced.iter().enumerate() {
            positions[i] = Some((ox + auto[j].0, oy + auto[j].1));
        }
    }
    let children: Vec<Placement> = kids
        .iter()
        .enumerate()
        .map(|(i, &c)| (c, positions[i].unwrap_or_default(), sizes[i]))
        .collect();
    let fit = over.fits.get(&frame).copied().unwrap_or_else(|| {
        Fit::new(Rect::bounds(
            children
                .iter()
                .map(|(_, p, s)| Rect::new(p.0, p.1, s.0, s.1)),
        ))
    });
    frames.insert(frame, Frame { children, fit });
    fit.size
}

// ---------------------------------------------------------------------------
// Semantic zoom: what is visible at a zoom level
// ---------------------------------------------------------------------------

/// Per item: shown, and (capsules) open with their children drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Visibility {
    pub shown: Vec<bool>,
    pub open: Vec<bool>,
}

impl Visibility {
    pub fn at(model: &GraphModel, zoom: f64) -> Visibility {
        let n = model.items.len();
        let mut v = Visibility {
            shown: vec![false; n],
            open: vec![false; n],
        };
        // Items come parents first.
        for (i, it) in model.items.iter().enumerate() {
            let shown = it.parent.is_none_or(|p| v.open[p]);
            v.shown[i] = shown;
            v.open[i] = shown
                && it.interior.is_some_and(|inner| {
                    inner.scale * zoom >= OPEN_SCALE && !it.children.is_empty()
                });
        }
        v
    }

    /// The shown item standing for item `i` (itself, or its closed
    /// capsule).
    pub fn rep(&self, model: &GraphModel, mut i: usize) -> usize {
        while !self.shown[i] {
            match model.items[i].parent {
                Some(p) => i = p,
                None => break,
            }
        }
        i
    }
}

/// A cable as drawn: between shown items, standing for one or more scene
/// edges.
#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    /// Item the cable leaves (the input).
    pub from: usize,
    /// Item it enters (the dependent).
    pub to: usize,
    pub kind: EdgeKind,
    /// Scene edges `(dependent, input)` it stands for.
    pub edges: Vec<(NodeId, NodeId)>,
}

impl Wire {
    pub fn cable(&self, model: &GraphModel) -> Cable {
        let (a, b) = (&model.items[self.from], &model.items[self.to]);
        // Signal flows from `src` to `dst`: the input feeds its reader, an
        // action (the dependent in scene terms) writes its target.
        let (src, dst) = match self.kind {
            EdgeKind::Reads => (a, b),
            EdgeKind::Writes => (b, a),
        };
        route(src, dst)
    }
}

/// The cable from `src` to `dst`: right side to left side when `dst` lies
/// to the right; when it lies entirely to the left (a write back to an
/// input, a box dragged backwards) it leaves `src` on the left and enters
/// `dst` on the right, so it never curls around either box.
pub fn route(src: &Item, dst: &Item) -> Cable {
    let unit = src.scale.min(dst.scale);
    if dst.rect.right() <= src.rect.x {
        Cable::backward(src.in_port(), dst.out_port(), unit)
    } else {
        Cable::between(src.out_port(), dst.in_port(), unit)
    }
}

/// The cables at visibility `vis`: scene edges lifted to the shown items,
/// merged per (from, to, kind). Edges inside one closed capsule vanish.
pub fn wires(model: &GraphModel, vis: &Visibility) -> Vec<Wire> {
    let mut out: Vec<Wire> = Vec::new();
    let mut at: HashMap<(usize, usize, EdgeKind), usize> = HashMap::new();
    for &(dep, input, kind) in &model.edges {
        let (Some(&d), Some(&u)) = (model.index.get(&dep), model.index.get(&input)) else {
            continue;
        };
        let (d, u) = (vis.rep(model, d), vis.rep(model, u));
        if model.is_ancestor_or_self(d, u) || model.is_ancestor_or_self(u, d) {
            continue;
        }
        let key = (u, d, kind);
        match at.get(&key) {
            Some(&w) => out[w].edges.push((dep, input)),
            None => {
                at.insert(key, out.len());
                out.push(Wire {
                    from: u,
                    to: d,
                    kind,
                    edges: vec![(dep, input)],
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Hit testing
// ---------------------------------------------------------------------------

/// The deepest shown item under `p` (world). Open capsules are hit only
/// on their header, so their body belongs to the children (and to box
/// selection).
pub fn hit(model: &GraphModel, vis: &Visibility, p: (f64, f64)) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, it) in model.items.iter().enumerate() {
        if !vis.shown[i] || !it.rect.contains(p) {
            continue;
        }
        if vis.open[i] && !it.header().contains(p) {
            continue;
        }
        if best.is_none_or(|b| model.items[b].depth <= it.depth) {
            best = Some(i);
        }
    }
    best
}

/// The wire whose cable passes within `tolerance` (world units) of `p`.
pub fn hit_wire(
    model: &GraphModel,
    wires: &[Wire],
    p: (f64, f64),
    tolerance: f64,
) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, w) in wires.iter().enumerate() {
        let c = w.cable(model);
        if !c.bounds().inflate(tolerance).contains(p) {
            continue;
        }
        let d = c.distance(p);
        if d <= tolerance && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

/// Shown items entirely inside `r`, without the descendants of selected
/// capsules.
pub fn in_box(model: &GraphModel, vis: &Visibility, r: &Rect) -> Vec<NodeId> {
    let picked: Vec<usize> = (0..model.items.len())
        .filter(|&i| vis.shown[i] && r.contains_rect(&model.items[i].rect))
        .collect();
    picked
        .iter()
        .copied()
        .filter(|&i| {
            !picked
                .iter()
                .any(|&a| a != i && model.is_ancestor_or_self(a, i))
        })
        .map(|i| model.items[i].id)
        .collect()
}

/// Drops selected items whose ancestor is selected too (moving the
/// capsule moves them already).
pub fn drag_roots(model: &GraphModel, ids: &[NodeId]) -> Vec<usize> {
    let idx: Vec<usize> = ids
        .iter()
        .filter_map(|id| model.index.get(id).copied())
        .collect();
    idx.iter()
        .copied()
        .filter(|&i| {
            !idx.iter()
                .any(|&a| a != i && model.is_ancestor_or_self(a, i))
        })
        .collect()
}

/// Current positions of every box sharing a capsule with one of `ids`
/// (the boxes a drag of `ids` must hold still).
pub fn pin_siblings(
    model: &GraphModel,
    ids: &[NodeId],
    locked: &HashSet<NodeId>,
) -> Vec<(NodeId, (f64, f64))> {
    let mut frames: Vec<Option<usize>> = Vec::new();
    for id in ids {
        if let Some(&i) = model.index.get(id) {
            let p = model.items[i].parent;
            if !frames.contains(&p) {
                frames.push(p);
            }
        }
    }
    frames
        .into_iter()
        .flat_map(|p| match p {
            Some(p) => model.items[p].children.as_slice(),
            None => model.roots.as_slice(),
        })
        .map(|&c| (model.items[c].id, model.items[c].local))
        .filter(|(id, _)| !locked.contains(id))
        .collect()
}

/// Whether a cable may be plugged from `source` into `dependent`: not
/// the node itself, nor its capsule or anything inside it.
pub fn can_feed(model: &GraphModel, source: NodeId, dependent: NodeId) -> bool {
    match (model.index.get(&source), model.index.get(&dependent)) {
        (Some(&s), Some(&d)) => {
            !model.is_ancestor_or_self(s, d) && !model.is_ancestor_or_self(d, s)
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Navigation
// ---------------------------------------------------------------------------

/// The capsules the camera is inside, outermost first: each one open,
/// covering the view center and filling most of the view.
pub fn entered(model: &GraphModel, vis: &Visibility, cam: &Camera, size: (f64, f64)) -> Vec<usize> {
    let center = cam.to_world((size.0 / 2.0, size.1 / 2.0), size);
    let mut chain = Vec::new();
    let mut level: &[usize] = &model.roots;
    loop {
        let next = level.iter().copied().find(|&i| {
            let it = &model.items[i];
            vis.open[i] && it.rect.contains(center) && {
                let s = cam.rect_to_screen(&it.rect, size);
                s.w >= 0.6 * size.0 || s.h >= 0.6 * size.1
            }
        });
        match next {
            Some(i) => {
                chain.push(i);
                level = &model.items[i].children;
            }
            None => return chain,
        }
    }
}

/// Where the camera goes to show item `i`: capsules fill the view with
/// their body (flying in), nodes are framed with room around them.
pub fn focus_rect(model: &GraphModel, i: usize, enter: bool) -> Rect {
    let it = &model.items[i];
    match it.interior {
        Some(inner) if enter => inner.body,
        _ => {
            let m = it.rect.w.max(it.rect.h) * 0.6;
            it.rect.inflate(m)
        }
    }
}

// ---------------------------------------------------------------------------
// Highlights
// ---------------------------------------------------------------------------

/// How an item is tinted for the focus node (hovered or selected).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    Focus,
    Upstream,
    Downstream,
}

/// Upstream and downstream of the focus, for tinting.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Highlight {
    pub focus: Option<NodeId>,
    pub up: HashSet<NodeId>,
    pub down: HashSet<NodeId>,
}

impl Highlight {
    pub fn of(scene: &Scene, focus: Option<NodeId>) -> Highlight {
        match focus {
            Some(f) if scene.contains(f) => Highlight {
                focus,
                up: scene.upstream(f).into_iter().collect(),
                down: scene.downstream(f).into_iter().collect(),
            },
            _ => Highlight::default(),
        }
    }

    pub fn tint(&self, id: NodeId) -> Option<Tint> {
        if self.focus == Some(id) {
            Some(Tint::Focus)
        } else if self.up.contains(&id) {
            Some(Tint::Upstream)
        } else if self.down.contains(&id) {
            Some(Tint::Downstream)
        } else {
            None
        }
    }

    /// Whether the wire lies on a path into or out of the focus.
    pub fn wire_lit(&self, w: &Wire) -> bool {
        let Some(f) = self.focus else {
            return false;
        };
        w.edges.iter().any(|&(dep, input)| {
            let up = (dep == f || self.up.contains(&dep)) && self.up.contains(&input);
            let down = (input == f || self.down.contains(&input)) && self.down.contains(&dep);
            let direct = dep == f || input == f;
            up || down || direct
        })
    }

    /// Tint of a shown item: its own, or (closed capsules) the strongest
    /// among its contents.
    pub fn item_tint(&self, model: &GraphModel, vis: &Visibility, i: usize) -> Option<Tint> {
        let it = &model.items[i];
        if let Some(t) = self.tint(it.id) {
            return Some(t);
        }
        if vis.open[i] || it.children.is_empty() || self.focus.is_none() {
            return None;
        }
        let mut stack = it.children.clone();
        let mut found = None;
        while let Some(c) = stack.pop() {
            match self.tint(model.items[c].id) {
                Some(Tint::Focus) => return Some(Tint::Focus),
                Some(t) => found = found.or(Some(t)),
                None => {}
            }
            stack.extend(model.items[c].children.iter().copied());
        }
        found
    }
}

/// Nodes matching the search `query` (name, label or expression), plus
/// the capsules containing them. `None` when the query is empty.
pub fn search(scene: &Scene, query: &str) -> Option<HashSet<NodeId>> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let threshold = crate::fuzzy::threshold(q);
    let mut hits = HashSet::new();
    for n in scene.iter() {
        let name = crate::editors::scene_tree::model::display_name(scene, n.id);
        let source = crate::editors::scene_tree::model::main_source(&n.kind).unwrap_or("");
        let matched = [name.as_str(), source]
            .iter()
            .any(|text| crate::fuzzy::fuzzy_match(q, text).is_some_and(|m| m.score >= threshold));
        if matched {
            hits.insert(n.id);
            let mut p = scene.parent(n.id);
            while let Some(id) = p {
                hits.insert(id);
                p = scene.parent(id);
            }
        }
    }
    Some(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use viscas_scene::NodeContent;

    /// a, b := a + 1, folder F { c := b * 2, d := c + a }, plot of d.
    fn sample() -> (Scene, [NodeId; 6]) {
        let mut s = Scene::new();
        let a = s.add(None, NodeContent::variable("a", "1")).unwrap();
        let b = s.add(None, NodeContent::variable("b", "a + 1")).unwrap();
        let f = s.add(None, NodeContent::folder("F")).unwrap();
        let c = s.add(Some(f), NodeContent::variable("c", "b * 2")).unwrap();
        let d = s.add(Some(f), NodeContent::variable("d", "c + a")).unwrap();
        let p = s.add(None, NodeContent::plot("y = d x")).unwrap();
        (s, [a, b, f, c, d, p])
    }

    #[test]
    fn capsules_nest_their_children() {
        let (s, [a, b, f, c, d, p]) = sample();
        let m = GraphModel::of(&s, &Overrides::default());
        assert_eq!(m.items.len(), 6);
        assert_eq!(m.roots.len(), 4);
        let cap = m.item(f).unwrap();
        assert!(cap.is_capsule());
        assert_eq!(cap.children.len(), 2);
        let inner = cap.interior.unwrap();
        for id in [c, d] {
            let it = m.item(id).unwrap();
            assert!(cap.rect.contains_rect(&it.rect), "child inside capsule");
            assert!(inner.body.inflate(0.5).contains_rect(&it.rect));
            assert!((it.scale - inner.scale).abs() < 1e-12);
            assert!(it.scale < 1.0);
        }
        // Layered: inputs to the left of dependents.
        let x = |id| m.item(id).unwrap().rect.x;
        assert!(x(a) < x(b));
        assert!(x(b) < x(f));
        assert!(x(f) < x(p));
        assert!(x(c) < x(d));
        assert_eq!(m.item(a).unwrap().tag, KindTag::Variable);
    }

    #[test]
    fn layout_is_deterministic() {
        let (s, _) = sample();
        let a = GraphModel::of(&s, &Overrides::default());
        let b = GraphModel::of(&s, &Overrides::default());
        assert_eq!(a, b);
    }

    #[test]
    fn semantic_zoom_opens_capsules_and_lifts_wires() {
        let (s, [a, b, f, c, d, p]) = sample();
        let m = GraphModel::of(&s, &Overrides::default());
        let idx = |id| m.index[&id];
        let far = Visibility::at(&m, 0.1);
        assert!(!far.open[idx(f)]);
        assert!(!far.shown[idx(c)]);
        assert_eq!(far.rep(&m, idx(c)), idx(f));
        let ws = wires(&m, &far);
        // b -> F (for c), a -> F (for d), F -> plot (for d); c -> d is
        // inside the closed capsule.
        let pairs: HashSet<(usize, usize)> = ws.iter().map(|w| (w.from, w.to)).collect();
        assert!(pairs.contains(&(idx(b), idx(f))));
        assert!(pairs.contains(&(idx(a), idx(f))));
        assert!(pairs.contains(&(idx(f), idx(p))));
        assert!(pairs.contains(&(idx(a), idx(b))));
        assert_eq!(ws.len(), 4);

        let near = Visibility::at(&m, 2.0);
        assert!(near.open[idx(f)]);
        assert!(near.shown[idx(c)]);
        let ws = wires(&m, &near);
        let pairs: HashSet<(usize, usize)> = ws.iter().map(|w| (w.from, w.to)).collect();
        assert!(pairs.contains(&(idx(c), idx(d))));
        assert!(pairs.contains(&(idx(b), idx(c))));
        assert!(pairs.contains(&(idx(d), idx(p))));
        assert!(ws.iter().all(|w| w.edges.len() == 1));
    }

    #[test]
    fn hit_testing_prefers_the_deepest_box() {
        let (s, [a, _, f, c, _, _]) = sample();
        let m = GraphModel::of(&s, &Overrides::default());
        let idx = |id| m.index[&id];
        let near = Visibility::at(&m, 2.0);
        let ci = m.item(c).unwrap();
        assert_eq!(hit(&m, &near, ci.rect.center()), Some(idx(c)));
        let cap = m.item(f).unwrap();
        assert_eq!(hit(&m, &near, cap.header().center()), Some(idx(f)));
        // Open capsule body (between children) is empty space.
        let pad = (cap.rect.x + PAD * cap.scale / 2.0, cap.rect.bottom() - 1.0);
        assert_eq!(hit(&m, &near, pad), None);
        // Closed, the whole capsule answers.
        let far = Visibility::at(&m, 0.1);
        assert_eq!(hit(&m, &far, ci.rect.center()), Some(idx(f)));
        assert_eq!(
            hit(&m, &far, m.item(a).unwrap().rect.center()),
            Some(idx(a))
        );
        assert_eq!(hit(&m, &far, (-1e6, -1e6)), None);
    }

    #[test]
    fn cable_endpoints_sit_on_ports() {
        let (s, [a, b, ..]) = sample();
        let m = GraphModel::of(&s, &Overrides::default());
        let vis = Visibility::at(&m, 1.0);
        let ws = wires(&m, &vis);
        let w = ws
            .iter()
            .find(|w| m.items[w.from].id == a && m.items[w.to].id == b)
            .unwrap();
        let c = w.cable(&m);
        let (ia, ib) = (m.item(a).unwrap(), m.item(b).unwrap());
        assert_eq!(c.p0, ia.out_port());
        assert_eq!(c.p3, ib.in_port());
        assert_eq!(c.p0.0, ia.rect.right());
        assert_eq!(c.p3.0, ib.rect.x);
        assert!((c.p0.1 - ia.rect.center().1).abs() < 1e-9);
        let mid = c.point(0.5);
        assert_eq!(hit_wire(&m, &ws, mid, 4.0), ws.iter().position(|x| x == w));
    }

    #[test]
    fn box_select_skips_children_of_picked_capsules() {
        let (s, [a, b, f, ..]) = sample();
        let m = GraphModel::of(&s, &Overrides::default());
        let near = Visibility::at(&m, 2.0);
        let all = m.bounds().unwrap().inflate(10.0);
        let mut picked = in_box(&m, &near, &all);
        picked.sort();
        let mut roots: Vec<NodeId> = m.roots.iter().map(|&i| m.items[i].id).collect();
        roots.sort();
        assert_eq!(picked, roots);
        assert!(picked.contains(&f) && picked.contains(&a) && picked.contains(&b));
    }

    #[test]
    fn stored_positions_round_trip_with_undo_and_save() {
        let (mut s, [a, _, f, c, ..]) = sample();
        store_positions(
            &mut s,
            &[(a, (12.34, -50.0)), (c, (300.0, 7.0))],
            "Move nodes",
        )
        .unwrap();
        assert_eq!(stored_position(s.get(a).unwrap()), Some((12.3, -50.0)));
        assert_eq!(s.undo_label(), Some("Move nodes"));
        let m = GraphModel::of(&s, &Overrides::default());
        assert_eq!(m.item(a).unwrap().local, (12.3, -50.0));
        assert_eq!(m.item(a).unwrap().rect.x, 12.3);
        // Positions are per capsule: c's is in F's frame.
        let inner = m.item(f).unwrap().interior.unwrap();
        let cr = m.item(c).unwrap().rect;
        assert!((inner.to_local((cr.x, cr.y)).0 - 300.0).abs() < 1e-9);

        let text = s.save_to_string().unwrap();
        let back = Scene::load_from_str(&text).unwrap();
        assert_eq!(stored_position(back.get(c).unwrap()), Some((300.0, 7.0)));

        assert!(s.undo());
        assert_eq!(stored_position(s.get(a).unwrap()), None);
        assert_eq!(stored_position(s.get(c).unwrap()), None);
        assert!(s.redo());
        assert_eq!(
            {
                let all = s.dfs_ids();
                clear_positions(&mut s, &all)
            }
            .unwrap(),
            2
        );
        assert_eq!(stored_position(s.get(c).unwrap()), None);
        assert_eq!(s.undo_label(), Some("Re-layout graph"));
        assert_eq!(
            {
                let all = s.dfs_ids();
                clear_positions(&mut s, &all)
            }
            .unwrap(),
            0
        );
    }

    #[test]
    fn new_nodes_go_below_placed_ones() {
        let (mut s, [a, b, _, _, _, p]) = sample();
        let ids: Vec<NodeId> = s.roots().to_vec();
        let moves: Vec<(NodeId, (f64, f64))> = ids
            .iter()
            .filter(|&&id| id != p)
            .enumerate()
            .map(|(i, &id)| (id, (i as f64 * 300.0, 0.0)))
            .collect();
        store_positions(&mut s, &moves, "Move").unwrap();
        let m = GraphModel::of(&s, &Overrides::default());
        let placed_bottom = [a, b]
            .iter()
            .map(|&id| m.item(id).unwrap().rect.bottom())
            .fold(0.0, f64::max);
        assert!(m.item(p).unwrap().rect.y > placed_bottom);
    }

    #[test]
    fn overrides_move_and_freeze() {
        let (s, [a, _, f, c, ..]) = sample();
        let base = GraphModel::of(&s, &Overrides::default());
        let mut over = Overrides::default();
        over.positions.insert(a, (-500.0, -500.0));
        over.positions.insert(c, (9999.0, 0.0));
        over.fits = base.fits.clone();
        let m = GraphModel::of(&s, &over);
        assert_eq!(m.item(a).unwrap().rect.x, -500.0);
        // The frozen capsule keeps its size and frame.
        assert_eq!(m.item(f).unwrap().rect.w, base.item(f).unwrap().rect.w);
        let inner = m.item(f).unwrap().interior.unwrap();
        assert_eq!(inner.scale, base.item(f).unwrap().interior.unwrap().scale);
    }

    #[test]
    fn dragging_one_box_keeps_its_siblings_still() {
        let (s, [a, b, f, c, d, p]) = sample();
        let m = GraphModel::of(&s, &Overrides::default());
        let mut pins = pin_siblings(&m, &[b], &HashSet::new());
        pins.sort_by_key(|x| x.0);
        let mut want: Vec<(NodeId, (f64, f64))> = [a, b, f, p]
            .iter()
            .map(|&id| (id, m.item(id).unwrap().local))
            .collect();
        want.sort_by_key(|x| x.0);
        assert_eq!(pins, want);
        let mut over = Overrides::default();
        over.positions.extend(pins);
        over.positions.insert(b, (-900.0, 0.0));
        let moved = GraphModel::of(&s, &over);
        for id in [a, f, p, c, d] {
            assert_eq!(moved.item(id).unwrap().rect, m.item(id).unwrap().rect);
        }
        assert_eq!(
            pin_siblings(&m, &[c], &HashSet::new()).len(),
            2,
            "c's capsule only"
        );
        let locked = HashSet::from([a]);
        assert!(
            !pin_siblings(&m, &[b], &locked).iter().any(|x| x.0 == a),
            "locked siblings are not stored"
        );
    }

    #[test]
    fn backward_cables_use_the_facing_ports() {
        let (s, [a, _, _, _, _, _]) = sample();
        let act = {
            let mut s = s;
            let id = s
                .add(None, viscas_scene::NodeContent::action("a -> a + 1"))
                .unwrap();
            (s, id)
        };
        let (s, act) = act;
        let m = GraphModel::of(&s, &Overrides::default());
        let ws = wires(&m, &Visibility::at(&m, 1.0));
        let w = ws
            .iter()
            .find(|w| w.kind == EdgeKind::Writes)
            .expect("write cable");
        let (ia, iact) = (m.item(a).unwrap(), m.item(act).unwrap());
        assert!(
            iact.rect.x > ia.rect.right(),
            "the action is laid out after a"
        );
        let c = w.cable(&m);
        // Leaves the action on its left, enters `a` on its right.
        assert_eq!(c.p0, iact.in_port());
        assert_eq!(c.p3, ia.out_port());
        assert!(
            c.p1.0 < c.p0.0 && c.p2.0 > c.p3.0,
            "handles face each other"
        );
        let b = c.bounds();
        assert!(b.x >= ia.rect.right() - 1e-9 && b.right() <= iact.rect.x + 1e-9);
        // Forward reads keep right-to-left ports.
        let r = ws.iter().find(|w| w.kind == EdgeKind::Reads).unwrap();
        let c = r.cable(&m);
        assert_eq!(c.p0, m.items[r.from].out_port());
    }

    #[test]
    fn cables_never_feed_a_node_from_itself_or_its_capsule() {
        let (s, [a, b, f, c, d, _]) = sample();
        let m = GraphModel::of(&s, &Overrides::default());
        assert!(can_feed(&m, a, b));
        assert!(!can_feed(&m, b, b), "itself");
        assert!(!can_feed(&m, f, c), "its capsule");
        assert!(!can_feed(&m, c, f), "a capsule from its contents");
        assert!(can_feed(&m, c, d));
        assert!(!can_feed(&m, NodeId(999), d));
    }

    #[test]
    fn highlight_tints_paths() {
        let (s, [a, b, f, c, d, p]) = sample();
        let h = Highlight::of(&s, Some(c));
        assert_eq!(h.tint(c), Some(Tint::Focus));
        assert_eq!(h.tint(b), Some(Tint::Upstream));
        assert_eq!(h.tint(a), Some(Tint::Upstream));
        assert_eq!(h.tint(d), Some(Tint::Downstream));
        assert_eq!(h.tint(p), Some(Tint::Downstream));
        let m = GraphModel::of(&s, &Overrides::default());
        let far = Visibility::at(&m, 0.1);
        assert_eq!(h.item_tint(&m, &far, m.index[&f]), Some(Tint::Focus));
        let ws = wires(&m, &Visibility::at(&m, 2.0));
        let lit = ws.iter().filter(|w| h.wire_lit(w)).count();
        // a->b, b->c, c->d, d->plot; a->d is not on a path through c... it
        // is (a is upstream of c and d downstream) but not a path *through*
        // c, so it stays dark.
        assert_eq!(lit, 4);
        assert!(Highlight::of(&s, None).tint(a).is_none());
    }

    #[test]
    fn search_lights_matches_and_their_capsules() {
        let (s, [a, _, f, _, d, _]) = sample();
        assert!(search(&s, "  ").is_none());
        let hits = search(&s, "c + a").unwrap();
        assert!(hits.contains(&d));
        assert!(hits.contains(&f), "capsule of a match");
        let hits = search(&s, "zzzz").unwrap();
        assert!(!hits.contains(&a));
    }

    #[test]
    fn entered_follows_the_camera() {
        let (s, [_, _, f, ..]) = sample();
        let m = GraphModel::of(&s, &Overrides::default());
        let size = (800.0, 600.0);
        let all = Camera::framing(&m.bounds().unwrap(), size, 20.0, 1.0);
        assert!(entered(&m, &Visibility::at(&m, all.zoom), &all, size).is_empty());
        let fi = m.index[&f];
        let inside = Camera::framing(&focus_rect(&m, fi, true), size, 20.0, 20.0);
        let vis = Visibility::at(&m, inside.zoom);
        assert_eq!(entered(&m, &vis, &inside, size), vec![fi]);
    }
}
