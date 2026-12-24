//! Dependency Graph editor (REQUIREMENTS §2.1.1, decision 8): the scene
//! as boxes on an infinite pan/zoom canvas, folders as nested capsules
//! you fly into, references as patch cables.
//!
//! - Pure parts: [`geom`] (camera, flights, cables), [`layout`] (layered
//!   layout), [`model`] (placement, semantic zoom, hit testing, stored
//!   positions); [`draw`] paints a frame with cairo.
//! - Selection and hover are the shared ones of [`AppCtx`]: hovering a box
//!   tints its inputs and dependents in every editor, and hovering a node
//!   anywhere tints it here with flowing cables.
//! - Dragging a box moves it (stored in its props, one undo step);
//!   dragging a cable re-points its reference to the node it is dropped
//!   on ([`viscas_scene::Scene::repoint_edge`], undoable).

pub mod draw;
pub mod geom;
pub mod layout;
pub mod model;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use viscas_scene::{Change, KindTag, NodeId, NodeKind, SceneEvent};

use self::draw::{Frame, NodeInfo, Palette};
use self::geom::{Camera, Flight, Rect};
use self::model::{GraphModel, Highlight, Overrides, Visibility};
use crate::ctx::AppCtx;
use crate::doc::{DocEvent, Subscription};
use crate::editors::scene_tree::model as tree_model;
use crate::keymap::{self, Context};
use crate::theme::model::Color;

const TOAST_TIME: Duration = Duration::from_millis(2600);
/// Pointer travel (pixels) before a press becomes a drag.
const DRAG_SLOP: f64 = 4.0;
/// Zoom per mouse-wheel notch.
const WHEEL_ZOOM: f64 = 1.18;
/// Cable grab tolerance in screen pixels.
const WIRE_TOLERANCE: f64 = 6.0;
/// Margin around framed content, in screen pixels.
const FRAME_MARGIN: f64 = 36.0;
/// Zoom limits when framing everything and when gliding to a target.
const HOME_MAX_ZOOM: f64 = 1.5;
const GOTO_MAX_ZOOM: f64 = 20.0;
/// Frame interval of the hover flow animation (~20 fps), in µs.
const FLOW_FRAME_US: i64 = 50_000;

/// What a press landed on. Nodes, not item indices: the model may be
/// rebuilt between a press and the drag it starts.
#[derive(Clone, Debug, PartialEq)]
enum Target {
    Item(NodeId),
    /// A cable: the scene edges `(dependent, input)` it stands for.
    Wire(Vec<(NodeId, NodeId)>),
    Empty,
    Minimap,
}

#[derive(Clone, Debug, Default)]
enum Drag {
    #[default]
    None,
    /// Pressed, not moved past the slop yet.
    Pending {
        start: (f64, f64),
        target: Target,
        mods: gdk::ModifierType,
    },
    /// Moving boxes: item index, node, start position (local units),
    /// screen-to-local factor.
    Move {
        start: (f64, f64),
        items: Vec<(NodeId, (f64, f64), f64)>,
    },
    Box {
        start: (f64, f64),
        cur: (f64, f64),
        additive: bool,
    },
    /// Re-pointing the scene edge `(dependent, input)`; `end` is the free
    /// end (world). The drawn cable is looked up by edge every frame.
    Cable {
        edge: (NodeId, NodeId),
        end: (f64, f64),
    },
    Pan {
        last: (f64, f64),
    },
    Minimap,
}

#[derive(Default)]
struct State {
    cam: Camera,
    size: (f64, f64),
    /// The camera follows the content (frames everything) until the user
    /// moves it; `homed` is what it was last framed for.
    auto_cam: bool,
    homed: Option<(Rect, (f64, f64))>,
    /// A node to glide to once the canvas has a size.
    pending_goto: Option<NodeId>,
    model: GraphModel,
    /// Placement (box geometry) is out of date.
    placement_dirty: bool,
    over: Overrides,
    info: HashMap<NodeId, NodeInfo>,
    info_dirty: bool,
    highlight: Highlight,
    highlight_dirty: bool,
    search: String,
    matches: Option<HashSet<NodeId>>,
    search_dirty: bool,
    minimap: bool,
    flight: Option<Flight>,
    drag: Drag,
    pointer: Option<(f64, f64)>,
    hover_item: Option<NodeId>,
    /// First scene edge of the hovered cable.
    hover_wire: Option<(NodeId, NodeId)>,
    /// The hover we published to the shared model (cleared on leave).
    published_hover: Option<NodeId>,
    flow_phase: f64,
    last_tick: Option<i64>,
    last_flow_draw: Option<i64>,
    /// Capsule path shown in the breadcrumb.
    crumbs: Vec<NodeId>,
    pinch_start: f64,
}

struct Inner {
    ctx: AppCtx,
    root: gtk::Overlay,
    area: gtk::DrawingArea,
    crumbs: gtk::Box,
    empty: gtk::Label,
    toast: gtk::Revealer,
    toast_label: gtk::Label,
    toast_timer: RefCell<Option<glib::SourceId>>,
    actions: gio::SimpleActionGroup,
    header: RefCell<Vec<gtk::Widget>>,
    search_entry: RefCell<Option<gtk::SearchEntry>>,
    state: RefCell<State>,
    texts: draw::TextCache,
    tick: RefCell<Option<gtk::TickCallbackId>>,
    sub: RefCell<Option<Subscription>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(t) = self.tick.borrow_mut().take() {
            t.remove();
        }
        if let Some(t) = self.toast_timer.borrow_mut().take() {
            t.remove();
        }
    }
}

thread_local! {
    /// Every graph editor, newest last.
    static INSTANCES: RefCell<Vec<Weak<Inner>>> = const { RefCell::new(Vec::new()) };
}

/// Glides the graph editor to `id` as soon as one is on screen (it may be
/// created by the next layout rebuild); gives up after about a second.
pub fn go_to_when_shown(id: NodeId) {
    fn attempt(id: NodeId, left: u32) {
        if let Some(g) = active() {
            g.go_to(id);
        } else if left > 0 {
            glib::timeout_add_local_once(Duration::from_millis(40), move || attempt(id, left - 1));
        }
    }
    attempt(id, 25);
}

/// The newest dependency graph editor on screen.
pub fn active() -> Option<DepGraph> {
    INSTANCES
        .try_with(|v| {
            v.borrow()
                .iter()
                .rev()
                .filter_map(Weak::upgrade)
                .find(|i| i.area.is_mapped())
                .map(|inner| DepGraph { inner })
        })
        .ok()
        .flatten()
}

/// The dependency graph editor. Cloning shares it.
#[derive(Clone)]
pub struct DepGraph {
    inner: Rc<Inner>,
}

impl DepGraph {
    pub fn new(ctx: &AppCtx) -> DepGraph {
        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .focusable(true)
            .can_focus(true)
            .css_classes(["dep-graph"])
            .build();
        let root = gtk::Overlay::builder().child(&area).build();
        let crumbs = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_start(8)
            .margin_top(8)
            .css_classes(["graph-crumbs"])
            .build();
        root.add_overlay(&crumbs);
        let empty = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .max_width_chars(44)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .can_target(false)
            .css_classes(["graph-empty"])
            .visible(false)
            .build();
        root.add_overlay(&empty);
        let toast_label = gtk::Label::builder().css_classes(["tree-toast"]).build();
        let toast = gtk::Revealer::builder()
            .child(&toast_label)
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .margin_bottom(12)
            .can_target(false)
            .build();
        root.add_overlay(&toast);

        let g = DepGraph {
            inner: Rc::new(Inner {
                ctx: ctx.clone(),
                root,
                area,
                crumbs,
                empty,
                toast,
                toast_label,
                toast_timer: RefCell::default(),
                actions: gio::SimpleActionGroup::new(),
                header: RefCell::default(),
                search_entry: RefCell::default(),
                state: RefCell::new(State {
                    auto_cam: true,
                    placement_dirty: true,
                    info_dirty: true,
                    highlight_dirty: true,
                    search_dirty: true,
                    minimap: true,
                    ..State::default()
                }),
                texts: draw::TextCache::default(),
                tick: RefCell::default(),
                sub: RefCell::default(),
            }),
        };
        INSTANCES.with_borrow_mut(|v| {
            v.retain(|w| w.strong_count() > 0);
            v.push(Rc::downgrade(&g.inner));
        });
        g.install_draw();
        g.install_input();
        g.install_keys();
        g.install_actions();
        g.install_listeners();
        g.refresh_crumbs();
        g.update_empty();
        g
    }

    pub fn widget(&self) -> gtk::Widget {
        self.inner.root.clone().upcast()
    }

    fn downgrade(&self) -> Weak<Inner> {
        Rc::downgrade(&self.inner)
    }

    fn with_weak(weak: &Weak<Inner>, f: impl FnOnce(&DepGraph)) {
        if let Some(inner) = weak.upgrade() {
            f(&DepGraph { inner });
        }
    }

    fn ctx(&self) -> &AppCtx {
        &self.inner.ctx
    }

    fn playful(&self) -> bool {
        self.ctx().preferences().with(|p| p.interface.playful)
    }

    fn redraw(&self) {
        self.inner.area.queue_draw();
    }

    // ------------------------------------------------------------------
    // Model upkeep
    // ------------------------------------------------------------------

    /// Rebuilds whatever is out of date: placement, box texts, search
    /// matches, tint. Each has its own flag, so a drag re-places boxes
    /// without re-formatting every value.
    fn refresh(&self) {
        let mut st = self.inner.state.borrow_mut();
        let st = &mut *st;
        let sel = self.ctx().selection();
        let focus = sel.hovered().or_else(|| sel.selected().last().copied());
        let stale_tint = st.highlight_dirty || st.highlight.focus != focus;
        if !(st.placement_dirty || st.info_dirty || st.search_dirty || stale_tint) {
            return;
        }
        let query = st.search.clone();
        let mut texts_changed = false;
        self.ctx().engine().with(|e| {
            let scene = e.scene();
            if st.placement_dirty {
                st.model = GraphModel::of(scene, &st.over);
            }
            if st.info_dirty {
                st.info = node_infos(e, &st.model);
                texts_changed = true;
            }
            if st.search_dirty {
                st.matches = model::search(scene, &query);
            }
            if stale_tint {
                st.highlight = Highlight::of(scene, focus);
            }
        });
        st.placement_dirty = false;
        st.info_dirty = false;
        st.search_dirty = false;
        st.highlight_dirty = false;
        if texts_changed {
            self.inner.texts.clear();
        }
    }

    fn visibility(st: &State) -> Visibility {
        Visibility::at(&st.model, st.cam.zoom)
    }

    // ------------------------------------------------------------------
    // Drawing
    // ------------------------------------------------------------------

    fn install_draw(&self) {
        let weak = self.downgrade();
        self.inner.area.set_draw_func(move |area, cr, w, h| {
            Self::with_weak(&weak, |g| g.draw(area, cr, f64::from(w), f64::from(h)));
        });
    }

    fn draw(&self, area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.refresh();
        {
            let mut st = self.inner.state.borrow_mut();
            st.size = (w, h);
            if let Some(id) = st.pending_goto.take()
                && let Some(&i) = st.model.index.get(&id)
            {
                let r = model::focus_rect(&st.model, i, st.model.items[i].is_capsule());
                st.cam = Camera::framing(&r, (w, h), FRAME_MARGIN, GOTO_MAX_ZOOM);
                st.auto_cam = false;
            }
            // Until the user takes the camera, keep everything framed: on
            // first show, after a resize and as nodes arrive.
            let key = st.model.bounds().map(|b| (b, (w, h)));
            if st.auto_cam && key.is_some() && st.homed != key {
                st.homed = key;
                st.cam = home_camera(&st.model, (w, h));
            }
        }
        let (theme, playful) = self
            .ctx()
            .preferences()
            .with(|p| (p.effective_theme(), p.interface.playful));
        let colors = Palette {
            graph: theme.dep_graph,
            ok: theme.ui.ok,
            danger: theme.ui.danger,
        };
        let font = area.pango_context().font_description().unwrap_or_default();
        let selected: HashSet<NodeId> = self.ctx().selection().selected().into_iter().collect();
        let st = self.inner.state.borrow();
        let flowing = self.flow_active(&st);
        let vis = Self::visibility(&st);
        let wires = model::wires(&st.model, &vis);
        let wire_of = |edge: (NodeId, NodeId)| wires.iter().position(|w| w.edges.contains(&edge));
        let drag_box = match st.drag {
            Drag::Box { start, cur, .. } => Some(Rect::from_corners(start, cur)),
            _ => None,
        };
        let repoint = match st.drag {
            Drag::Cable { edge, end } => {
                let target = model::hit(&st.model, &vis, end)
                    .filter(|&t| model::can_feed(&st.model, st.model.items[t].id, edge.0));
                Some((wire_of(edge), end, target))
            }
            _ => None,
        };
        let frame = Frame {
            model: &st.model,
            vis: &vis,
            wires: &wires,
            info: &st.info,
            cam: st.cam,
            size: (w, h),
            colors,
            font: &font,
            texts: &self.inner.texts,
            selected: &selected,
            highlight: &st.highlight,
            flow: flowing.then_some(st.flow_phase),
            matches: st.matches.as_ref(),
            hover_item: st
                .hover_item
                .and_then(|id| st.model.index.get(&id).copied()),
            hover_wire: st.hover_wire.and_then(wire_of),
            drag_box,
            repoint,
            minimap: st.minimap && !st.model.items.is_empty(),
            empty_capsule_text: if playful {
                "Hollow — drop nodes in from the Scene Tree"
            } else {
                "Empty"
            },
        };
        draw::draw(cr, &frame);
    }

    // ------------------------------------------------------------------
    // Camera
    // ------------------------------------------------------------------

    fn now(&self) -> f64 {
        self.inner
            .area
            .frame_clock()
            .map_or(0.0, |c| c.frame_time() as f64 / 1e6)
    }

    fn camera_moved(&self) {
        self.redraw();
        self.refresh_crumbs();
    }

    /// The user takes the camera: it stops following the content, and a
    /// box or cable drag ends (its screen-to-world scale would change).
    fn take_camera(&self) {
        self.cancel_geometry_drag();
        let mut st = self.inner.state.borrow_mut();
        st.auto_cam = false;
        st.flight = None;
    }

    /// Glides the camera to show `r` (world).
    fn fly_to(&self, r: Rect, max_zoom: f64) {
        let start = self.now();
        let animate = animations();
        self.take_camera();
        {
            let mut st = self.inner.state.borrow_mut();
            let size = st.size;
            if size.0 <= 0.0 {
                return;
            }
            let to = Camera::framing(&r, size, FRAME_MARGIN, max_zoom);
            if animate {
                st.flight = Some(Flight::new(st.cam, to, start));
            } else {
                st.cam = to;
            }
        }
        self.ensure_ticking();
        self.camera_moved();
    }

    /// Frames everything.
    pub fn frame_all(&self) {
        self.refresh();
        let bounds = self.inner.state.borrow().model.bounds();
        if let Some(b) = bounds {
            self.fly_to(b, HOME_MAX_ZOOM);
        }
    }

    /// Frames the selection.
    pub fn frame_selected(&self) {
        self.refresh();
        let sel = self.ctx().selection().selected();
        let r = {
            let st = self.inner.state.borrow();
            Rect::bounds(
                sel.iter()
                    .filter_map(|id| st.model.item(*id))
                    .map(|it| it.rect),
            )
        };
        match r {
            Some(r) => {
                let m = r.w.max(r.h) * 0.25;
                self.fly_to(r.inflate(m), 20.0);
            }
            None => self.frame_all(),
        }
    }

    /// Glides to node `id` (inside capsules too). Capsules are entered.
    /// Before the first draw the target is remembered and framed then.
    pub fn go_to(&self, id: NodeId) {
        if self.inner.state.borrow().size.0 <= 0.0 {
            self.inner.state.borrow_mut().pending_goto = Some(id);
            self.redraw();
            return;
        }
        self.refresh();
        let target = {
            let st = self.inner.state.borrow();
            st.model
                .index
                .get(&id)
                .map(|&i| model::focus_rect(&st.model, i, st.model.items[i].is_capsule()))
        };
        if let Some(r) = target {
            self.fly_to(r, GOTO_MAX_ZOOM);
        }
    }

    fn enter(&self, i: usize) {
        let r = {
            let st = self.inner.state.borrow();
            model::focus_rect(&st.model, i, true)
        };
        self.fly_to(r, 20.0);
    }

    /// Leaves the innermost entered capsule.
    fn exit(&self) -> bool {
        let chain = self.entered();
        match chain.len() {
            0 => false,
            1 => {
                self.frame_all();
                true
            }
            n => {
                self.enter(chain[n - 2]);
                true
            }
        }
    }

    fn entered(&self) -> Vec<usize> {
        self.refresh();
        let st = self.inner.state.borrow();
        let cam = st.flight.map_or(st.cam, |f| f.to);
        let vis = Visibility::at(&st.model, cam.zoom);
        model::entered(&st.model, &vis, &cam, st.size)
    }

    fn ensure_ticking(&self) {
        if self.inner.tick.borrow().is_some() {
            return;
        }
        let weak = self.downgrade();
        let id = self.inner.area.add_tick_callback(move |_, clock| {
            let mut go_on = false;
            Self::with_weak(&weak, |g| go_on = g.on_tick(clock.frame_time()));
            if go_on {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
        *self.inner.tick.borrow_mut() = Some(id);
    }

    /// Whether the hover flow animates: the hovered node is in this graph
    /// and some cable is lit for it.
    fn flow_active(&self, st: &State) -> bool {
        let hovered = self.ctx().selection().hovered();
        animations()
            && hovered.is_some()
            && st.highlight.focus == hovered
            && (!st.highlight.up.is_empty() || !st.highlight.down.is_empty())
    }

    /// One animation frame: flight and cable flow (redrawn at ~20 fps).
    /// Returns whether to keep ticking; idle costs nothing.
    fn on_tick(&self, micros: i64) -> bool {
        let now = micros as f64 / 1e6;
        self.refresh();
        let flowing = self.flow_active(&self.inner.state.borrow());
        let (flying, moved, flow_frame) = {
            let mut st = self.inner.state.borrow_mut();
            let dt = st
                .last_tick
                .map_or(0.0, |t| ((micros - t) as f64 / 1e6).clamp(0.0, 0.1));
            st.last_tick = Some(micros);
            if flowing {
                st.flow_phase = (st.flow_phase + dt) % 1000.0;
            }
            let flow_frame = flowing
                && st
                    .last_flow_draw
                    .is_none_or(|t| micros - t >= FLOW_FRAME_US);
            if flow_frame {
                st.last_flow_draw = Some(micros);
            }
            match st.flight {
                Some(f) => {
                    let (cam, done) = f.at(now);
                    st.cam = cam;
                    if done {
                        st.flight = None;
                    }
                    (!done, true, flow_frame)
                }
                None => (false, false, flow_frame),
            }
        };
        if moved {
            self.camera_moved();
        } else if flow_frame {
            self.redraw();
        }
        let keep = flying || flowing;
        if !keep {
            self.inner.tick.borrow_mut().take();
            let mut st = self.inner.state.borrow_mut();
            st.last_tick = None;
            st.last_flow_draw = None;
        }
        keep
    }

    // ------------------------------------------------------------------
    // Breadcrumb, empty state, toast
    // ------------------------------------------------------------------

    fn refresh_crumbs(&self) {
        let chain = self.entered();
        let ids: Vec<NodeId> = {
            let st = self.inner.state.borrow();
            chain.iter().map(|&i| st.model.items[i].id).collect()
        };
        if self.inner.state.borrow().crumbs == ids && self.inner.crumbs.first_child().is_some() {
            return;
        }
        self.inner.state.borrow_mut().crumbs = ids.clone();
        let bar = &self.inner.crumbs;
        while let Some(c) = bar.first_child() {
            bar.remove(&c);
        }
        let names: Vec<String> = self.ctx().engine().with(|e| {
            ids.iter()
                .map(|&id| tree_model::one_line(&tree_model::display_name(e.scene(), id), 24))
                .collect()
        });
        let button = |label: &str, current: bool| {
            let b = gtk::Button::builder()
                .label(label)
                .css_classes(["flat", "graph-crumb"])
                .build();
            if current {
                b.add_css_class("current");
            }
            b
        };
        let doc = button("Document", ids.is_empty());
        let weak = self.downgrade();
        doc.connect_clicked(move |_| Self::with_weak(&weak, |g| g.frame_all()));
        bar.append(&doc);
        for (k, (id, name)) in ids.iter().zip(&names).enumerate() {
            bar.append(
                &gtk::Label::builder()
                    .label("›")
                    .css_classes(["graph-crumb-sep"])
                    .build(),
            );
            let b = button(name, k + 1 == ids.len());
            let (weak, id) = (self.downgrade(), *id);
            b.connect_clicked(move |_| {
                Self::with_weak(&weak, |g| {
                    let i = g.inner.state.borrow().model.index.get(&id).copied();
                    if let Some(i) = i {
                        g.enter(i);
                    }
                });
            });
            bar.append(&b);
        }
    }

    fn update_empty(&self) {
        let empty = self.ctx().engine().with(|e| e.scene().is_empty());
        let label = &self.inner.empty;
        label.set_visible(empty);
        self.inner.crumbs.set_visible(!empty);
        if empty {
            label.set_label(if self.playful() {
                "An empty canvas, humming quietly.\n\
                 Define something in the Console — say a := 2 — and watch the first box drift in."
            } else {
                "No nodes yet.\nNodes you add in the Console or the Scene Tree appear here."
            });
        }
    }

    fn toast(&self, text: &str) {
        self.inner.toast_label.set_label(text);
        self.inner.toast.set_reveal_child(true);
        if let Some(old) = self.inner.toast_timer.borrow_mut().take() {
            old.remove();
        }
        let weak = self.downgrade();
        let id = glib::timeout_add_local_once(TOAST_TIME, move || {
            Self::with_weak(&weak, |g| {
                g.inner.toast_timer.borrow_mut().take();
                g.inner.toast.set_reveal_child(false);
            });
        });
        *self.inner.toast_timer.borrow_mut() = Some(id);
    }

    // ------------------------------------------------------------------
    // Input
    // ------------------------------------------------------------------

    fn install_input(&self) {
        let area = &self.inner.area;

        let motion = gtk::EventControllerMotion::new();
        let weak = self.downgrade();
        motion.connect_motion(move |_, x, y| Self::with_weak(&weak, |g| g.on_motion((x, y))));
        let weak = self.downgrade();
        motion.connect_leave(move |_| Self::with_weak(&weak, |g| g.on_leave()));
        area.add_controller(motion);

        let drag = gtk::GestureDrag::builder().button(1).build();
        let weak = self.downgrade();
        drag.connect_drag_begin(move |gest, x, y| {
            let mods = gest.current_event_state();
            Self::with_weak(&weak, |g| g.on_press((x, y), mods));
        });
        let weak = self.downgrade();
        drag.connect_drag_update(move |gest, dx, dy| {
            if let Some((x, y)) = gest.start_point() {
                Self::with_weak(&weak, |g| g.on_drag((x + dx, y + dy)));
            }
        });
        let weak = self.downgrade();
        drag.connect_drag_end(move |gest, dx, dy| {
            if let Some((x, y)) = gest.start_point() {
                Self::with_weak(&weak, |g| g.on_release((x + dx, y + dy)));
            }
        });
        area.add_controller(drag);

        let pan = gtk::GestureDrag::builder().button(2).build();
        let weak = self.downgrade();
        pan.connect_drag_begin(move |_, x, y| {
            Self::with_weak(&weak, |g| {
                g.take_camera();
                g.inner.state.borrow_mut().drag = Drag::Pan { last: (x, y) };
            });
        });
        let weak = self.downgrade();
        pan.connect_drag_update(move |gest, dx, dy| {
            if let Some((x, y)) = gest.start_point() {
                Self::with_weak(&weak, |g| g.on_drag((x + dx, y + dy)));
            }
        });
        let weak = self.downgrade();
        pan.connect_drag_end(move |_, _, _| {
            Self::with_weak(&weak, |g| g.inner.state.borrow_mut().drag = Drag::None);
        });
        area.add_controller(pan);

        let click = gtk::GestureClick::builder().button(1).build();
        let weak = self.downgrade();
        click.connect_pressed(move |_, n, x, y| {
            if n == 2 {
                Self::with_weak(&weak, |g| g.on_double_click((x, y)));
            }
        });
        area.add_controller(click);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = self.downgrade();
        scroll.connect_scroll(move |c, dx, dy| {
            let mods = c.current_event_state();
            let wheel = c.unit() == gdk::ScrollUnit::Wheel;
            let mut handled = false;
            Self::with_weak(&weak, |g| handled = g.on_scroll(dx, dy, wheel, mods));
            if handled {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        area.add_controller(scroll);

        let pinch = gtk::GestureZoom::new();
        let weak = self.downgrade();
        pinch.connect_begin(move |_, _| {
            Self::with_weak(&weak, |g| {
                g.take_camera();
                let mut st = g.inner.state.borrow_mut();
                st.pinch_start = st.cam.zoom;
            });
        });
        let weak = self.downgrade();
        pinch.connect_scale_changed(move |gest, scale| {
            let center = gest.bounding_box_center();
            Self::with_weak(&weak, |g| {
                {
                    let mut st = g.inner.state.borrow_mut();
                    let size = st.size;
                    let at = center.unwrap_or((size.0 / 2.0, size.1 / 2.0));
                    let target = st.pinch_start * scale;
                    let factor = target / st.cam.zoom;
                    st.cam.zoom_about(factor, at, size);
                }
                g.camera_moved();
            });
        });
        area.add_controller(pinch);
    }

    fn target_at(&self, p: (f64, f64)) -> Target {
        self.refresh();
        let st = self.inner.state.borrow();
        if st.minimap && !st.model.items.is_empty() && draw::minimap_panel(st.size).contains(p) {
            return Target::Minimap;
        }
        let vis = Self::visibility(&st);
        let w = st.cam.to_world(p, st.size);
        if let Some(i) = model::hit(&st.model, &vis, w) {
            return Target::Item(st.model.items[i].id);
        }
        let wires = model::wires(&st.model, &vis);
        match model::hit_wire(&st.model, &wires, w, WIRE_TOLERANCE / st.cam.zoom) {
            Some(i) => Target::Wire(wires[i].edges.clone()),
            None => Target::Empty,
        }
    }

    fn on_motion(&self, p: (f64, f64)) {
        self.inner.state.borrow_mut().pointer = Some(p);
        if !matches!(self.inner.state.borrow().drag, Drag::None) {
            return;
        }
        let target = self.target_at(p);
        let (item, wire) = match &target {
            Target::Item(id) => (Some(*id), None),
            Target::Wire(edges) => (None, edges.first().copied()),
            _ => (None, None),
        };
        let changed = {
            let mut st = self.inner.state.borrow_mut();
            let changed = st.hover_item != item || st.hover_wire != wire;
            st.hover_item = item;
            st.hover_wire = wire;
            changed
        };
        let id = item;
        self.inner.area.set_cursor_from_name(Some(match target {
            Target::Item(_) => "pointer",
            Target::Wire(_) => "grab",
            _ => "default",
        }));
        if self.inner.state.borrow().published_hover != id {
            self.inner.state.borrow_mut().published_hover = id;
            self.ctx().selection().set_hovered(id);
        } else if changed {
            self.redraw();
        }
    }

    fn on_leave(&self) {
        let published = {
            let mut st = self.inner.state.borrow_mut();
            st.pointer = None;
            st.hover_item = None;
            st.hover_wire = None;
            st.published_hover.take()
        };
        if published.is_some() && self.ctx().selection().hovered() == published {
            self.ctx().selection().set_hovered(None);
        }
        self.redraw();
    }

    fn on_press(&self, p: (f64, f64), mods: gdk::ModifierType) {
        self.inner.area.grab_focus();
        let target = self.target_at(p);
        if target == Target::Minimap {
            self.minimap_jump(p);
            self.inner.state.borrow_mut().drag = Drag::Minimap;
            return;
        }
        self.inner.state.borrow_mut().drag = Drag::Pending {
            start: p,
            target,
            mods,
        };
    }

    fn on_drag(&self, p: (f64, f64)) {
        let drag = std::mem::take(&mut self.inner.state.borrow_mut().drag);
        let next = match drag {
            Drag::Pending {
                start,
                target,
                mods,
            } => {
                if (p.0 - start.0).hypot(p.1 - start.1) < DRAG_SLOP {
                    Drag::Pending {
                        start,
                        target,
                        mods,
                    }
                } else {
                    let d = self.begin_drag(start, target, mods, p);
                    if matches!(d, Drag::Move { .. }) {
                        // Apply the first step right away.
                        self.inner.state.borrow_mut().drag = d;
                        return self.on_drag(p);
                    }
                    d
                }
            }
            Drag::Move { start, items } => {
                let positions: Vec<(NodeId, (f64, f64))> = items
                    .iter()
                    .map(|&(id, (x, y), k)| {
                        (id, (x + (p.0 - start.0) * k, y + (p.1 - start.1) * k))
                    })
                    .collect();
                {
                    let mut st = self.inner.state.borrow_mut();
                    st.over.positions.extend(positions);
                    st.placement_dirty = true;
                }
                self.redraw();
                Drag::Move { start, items }
            }
            Drag::Box {
                start, additive, ..
            } => {
                self.redraw();
                Drag::Box {
                    start,
                    cur: p,
                    additive,
                }
            }
            Drag::Cable { edge, .. } => {
                let end = {
                    let st = self.inner.state.borrow();
                    st.cam.to_world(p, st.size)
                };
                self.redraw();
                Drag::Cable { edge, end }
            }
            Drag::Pan { last } => {
                self.inner
                    .state
                    .borrow_mut()
                    .cam
                    .pan(p.0 - last.0, p.1 - last.1);
                self.camera_moved();
                Drag::Pan { last: p }
            }
            Drag::Minimap => {
                self.minimap_jump(p);
                Drag::Minimap
            }
            Drag::None => Drag::None,
        };
        let mut st = self.inner.state.borrow_mut();
        if matches!(st.drag, Drag::None) {
            st.drag = next;
        }
    }

    fn begin_drag(
        &self,
        start: (f64, f64),
        target: Target,
        mods: gdk::ModifierType,
        p: (f64, f64),
    ) -> Drag {
        match target {
            Target::Item(id) => {
                self.refresh();
                let sel = self.ctx().selection();
                if !sel.is_selected(id) {
                    self.select(vec![id]);
                }
                let ids = sel.selected();
                let locked: HashSet<NodeId> = self.ctx().engine().with(|e| {
                    ids.iter()
                        .copied()
                        .filter(|&n| e.scene().get(n).is_some_and(|n| n.locked))
                        .collect()
                });
                let mut st = self.inner.state.borrow_mut();
                let zoom = st.cam.zoom;
                let roots = model::drag_roots(&st.model, &ids);
                let items: Vec<(NodeId, (f64, f64), f64)> = roots
                    .into_iter()
                    .filter(|&r| !locked.contains(&st.model.items[r].id))
                    .map(|r| {
                        let frame = st.model.frame_of(r);
                        let it = &st.model.items[r];
                        (it.id, it.local, 1.0 / (zoom * frame.scale))
                    })
                    .collect();
                if items.is_empty() {
                    drop(st);
                    if !locked.is_empty() {
                        self.toast("Locked nodes stay where they are");
                    }
                    return Drag::None;
                }
                st.over.fits = st.model.fits.clone();
                // Arranging boxes by hand: the camera stops re-framing.
                st.auto_cam = false;
                // Pin the siblings where they are: once one box has a
                // stored position the automatic layout would otherwise
                // reflow the others under the pointer. They are stored with
                // the move, so the capsule keeps the arrangement the user saw.
                let all_locked: HashSet<NodeId> = self.ctx().engine().with(|e| {
                    e.scene()
                        .iter()
                        .filter(|n| n.locked)
                        .map(|n| n.id)
                        .collect()
                });
                let pinned = model::pin_siblings(
                    &st.model,
                    &items.iter().map(|x| x.0).collect::<Vec<_>>(),
                    &all_locked,
                );
                st.over.positions.extend(pinned);
                Drag::Move { start, items }
            }
            Target::Wire(edges) => match edges.as_slice() {
                [edge] => {
                    let end = {
                        let st = self.inner.state.borrow();
                        st.cam.to_world(p, st.size)
                    };
                    self.redraw();
                    Drag::Cable { edge: *edge, end }
                }
                _ => {
                    self.toast(&format!(
                        "This cable bundles {} references — zoom in to pick one",
                        edges.len()
                    ));
                    Drag::None
                }
            },
            Target::Empty => Drag::Box {
                start,
                cur: p,
                additive: mods
                    .intersects(gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::CONTROL_MASK),
            },
            Target::Minimap => Drag::Minimap,
        }
    }

    fn on_release(&self, p: (f64, f64)) {
        let drag = std::mem::take(&mut self.inner.state.borrow_mut().drag);
        match drag {
            Drag::Pending { target, mods, .. } => self.click(target, mods),
            Drag::Move { .. } => self.commit_move(),
            Drag::Box {
                start, additive, ..
            } => {
                let picked = {
                    let st = self.inner.state.borrow();
                    let vis = Self::visibility(&st);
                    let a = st.cam.to_world(start, st.size);
                    let b = st.cam.to_world(p, st.size);
                    model::in_box(&st.model, &vis, &Rect::from_corners(a, b))
                };
                let mut ids = if additive {
                    self.ctx().selection().selected()
                } else {
                    Vec::new()
                };
                ids.extend(picked);
                self.select(ids);
                self.redraw();
            }
            Drag::Cable { edge, end } => self.drop_cable(edge, end),
            Drag::Pan { .. } | Drag::Minimap | Drag::None => {}
        }
    }

    fn click(&self, target: Target, mods: gdk::ModifierType) {
        let toggle =
            mods.intersects(gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::CONTROL_MASK);
        let sel = self.ctx().selection();
        match target {
            Target::Item(id) => {
                if toggle {
                    let mut ids = sel.selected();
                    if let Some(k) = ids.iter().position(|&x| x == id) {
                        ids.remove(k);
                    } else {
                        ids.push(id);
                    }
                    self.select(ids);
                } else {
                    self.select(vec![id]);
                }
            }
            Target::Wire(edges) => {
                // Selecting a cable selects the reading node(s).
                let mut deps: Vec<NodeId> = edges.iter().map(|e| e.0).collect();
                deps.dedup();
                self.select(deps);
            }
            Target::Empty if !toggle => self.select(Vec::new()),
            Target::Empty | Target::Minimap => {}
        }
    }

    fn select(&self, ids: Vec<NodeId>) {
        self.ctx().selection().set_selected(ids);
        self.redraw();
    }

    fn commit_move(&self) {
        let moves: Vec<(NodeId, (f64, f64))> = {
            let mut st = self.inner.state.borrow_mut();
            st.over.fits.clear();
            st.placement_dirty = true;
            std::mem::take(&mut st.over.positions).into_iter().collect()
        };
        if moves.is_empty() {
            self.redraw();
            return;
        }
        let label = if moves.len() == 1 {
            "Move node"
        } else {
            "Move nodes"
        };
        let r = self
            .ctx()
            .engine()
            .edit(|e| model::store_positions(e.scene_mut(), &moves, label));
        if let Err(e) = r {
            self.toast(&e.to_string());
        }
        self.redraw();
    }

    fn cancel_drag(&self) -> bool {
        let drag = std::mem::take(&mut self.inner.state.borrow_mut().drag);
        let active = !matches!(drag, Drag::None | Drag::Pending { .. });
        if matches!(drag, Drag::Move { .. }) {
            let mut st = self.inner.state.borrow_mut();
            st.over = Overrides::default();
            st.placement_dirty = true;
        }
        self.redraw();
        active
    }

    /// Ends a box or cable drag (zooming would change its scale under the
    /// pointer); other drags go on.
    fn cancel_geometry_drag(&self) {
        let geometric = matches!(
            self.inner.state.borrow().drag,
            Drag::Move { .. } | Drag::Cable { .. }
        );
        if geometric {
            self.cancel_drag();
        }
    }

    fn drop_cable(&self, (dep, input): (NodeId, NodeId), end: (f64, f64)) {
        let target = {
            let st = self.inner.state.borrow();
            let vis = Self::visibility(&st);
            model::hit(&st.model, &vis, end).map(|t| st.model.items[t].id)
        };
        self.redraw();
        let Some(to) = target else {
            return;
        };
        if to == input {
            return;
        }
        let feeds = {
            let st = self.inner.state.borrow();
            model::can_feed(&st.model, to, dep)
        };
        if !feeds {
            let playful = self.playful();
            self.toast(match (to == dep, playful) {
                (true, true) => "A box can't feed itself — that's how loops start",
                (true, false) => "A node can't read itself",
                (false, true) => "A capsule and its contents can't feed each other",
                (false, false) => "A node can't read its own capsule or its contents",
            });
            return;
        }
        let r = self
            .ctx()
            .engine()
            .edit(|e| e.scene_mut().repoint_edge(dep, input, to));
        match r {
            Err(viscas_scene::SceneError::AmbiguousTarget { names, .. }) => {
                self.ask_name(dep, input, to, &names, end);
            }
            r => self.report_repoint(r, dep, to),
        }
    }

    /// The target defines several names: a small popover at the drop
    /// point lets the user pick the one to read.
    fn ask_name(&self, dep: NodeId, input: NodeId, to: NodeId, names: &[String], end: (f64, f64)) {
        let at = {
            let st = self.inner.state.borrow();
            st.cam.to_screen(end, st.size)
        };
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list.append(
            &gtk::Label::builder()
                .label("Read which name?")
                .css_classes(["dim-label"])
                .build(),
        );
        let popover = gtk::Popover::builder()
            .child(&list)
            .has_arrow(true)
            .pointing_to(&gdk::Rectangle::new(at.0 as i32, at.1 as i32, 1, 1))
            .build();
        for name in names {
            let b = gtk::Button::builder()
                .label(name.as_str())
                .css_classes(["flat"])
                .build();
            let (weak, name, pop) = (self.downgrade(), name.clone(), popover.downgrade());
            b.connect_clicked(move |_| {
                if let Some(p) = pop.upgrade() {
                    p.popdown();
                }
                Self::with_weak(&weak, |g| {
                    let r = g
                        .ctx()
                        .engine()
                        .edit(|e| e.scene_mut().repoint_edge_as(dep, input, to, &name));
                    g.report_repoint(r, dep, to);
                });
            });
            list.append(&b);
        }
        popover.set_parent(&self.inner.area);
        popover.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        popover.popup();
    }

    fn report_repoint(&self, r: Result<usize, viscas_scene::SceneError>, dep: NodeId, to: NodeId) {
        let playful = self.playful();
        let name = |id| {
            self.ctx()
                .engine()
                .with(|e| tree_model::display_name(e.scene(), id))
        };
        match r {
            Ok(0) => self.toast("Nothing to re-point there"),
            Ok(_) => self.toast(&format!("{} now reads {}", name(dep), name(to))),
            Err(viscas_scene::SceneError::NameCapture { name: n, .. }) => self.toast(&if playful {
                format!(
                    "Can't plug in there: `{n}` is already a local name inside {}",
                    name(dep)
                )
            } else {
                format!("`{n}` would be captured by a local name in {}", name(dep))
            }),
            Err(viscas_scene::SceneError::NotDefining(_)) => self.toast(if playful {
                "That box has no output to plug into — it defines no name"
            } else {
                "The target defines no name"
            }),
            Err(e) => self.toast(&e.to_string()),
        }
    }

    fn on_double_click(&self, p: (f64, f64)) {
        match self.target_at(p) {
            Target::Item(id) => self.go_to(id),
            Target::Empty => {
                self.exit();
            }
            _ => {}
        }
    }

    fn on_scroll(&self, dx: f64, dy: f64, wheel: bool, mods: gdk::ModifierType) -> bool {
        self.take_camera();
        {
            let mut st = self.inner.state.borrow_mut();
            let size = st.size;
            let at = st.pointer.unwrap_or((size.0 / 2.0, size.1 / 2.0));
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            if wheel && !mods.contains(gdk::ModifierType::SHIFT_MASK) || ctrl {
                let steps = if wheel { dy } else { dy / 10.0 };
                st.cam
                    .zoom_about(WHEEL_ZOOM.powf(-steps.clamp(-5.0, 5.0)), at, size);
            } else if wheel {
                // Shift+wheel pans sideways.
                st.cam.pan(-dy * 40.0, -dx * 40.0);
            } else {
                st.cam.pan(-dx, -dy);
            }
        }
        self.camera_moved();
        true
    }

    fn minimap_jump(&self, p: (f64, f64)) {
        {
            let mut st = self.inner.state.borrow_mut();
            let panel = draw::minimap_panel(st.size);
            let world = draw::minimap_world(&st.model, &st.cam, st.size);
            let (s, (ox, oy)) = draw::minimap_map(&world, &panel);
            st.flight = None;
            st.auto_cam = false;
            st.cam.cx = (p.0 - ox) / s;
            st.cam.cy = (p.1 - oy) / s;
        }
        self.camera_moved();
    }

    // ------------------------------------------------------------------
    // Keys and actions
    // ------------------------------------------------------------------

    fn install_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        let weak = self.downgrade();
        keys.connect_key_pressed(move |_, key, keycode, state| {
            let mut handled = false;
            Self::with_weak(&weak, |g| {
                let bound = keymap::live::action_for(Context::DependencyGraph, key, keycode, state);
                if let Some(action) = bound.as_deref().and_then(|id| id.strip_prefix("graph.")) {
                    handled = g.run(action);
                }
            });
            if handled {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.inner.area.add_controller(keys);
        keymap::live::mark(&self.inner.root, Context::DependencyGraph);
    }

    /// Runs a `graph.*` action; returns whether it did something.
    fn run(&self, action: &str) -> bool {
        match action {
            "frame-selected" => self.frame_selected(),
            "frame-all" => self.frame_all(),
            "enter-exit" => return self.enter_or_exit(),
            "escape" => return self.escape(),
            "delete" => {
                if self.ctx().selection().selected().is_empty() {
                    return false;
                }
                if let Err(e) = crate::editors::scene_tree::ops::delete_selected(self.ctx()) {
                    self.toast(&e.to_string());
                }
            }
            "toggle-minimap" => {
                let on = {
                    let mut st = self.inner.state.borrow_mut();
                    st.minimap = !st.minimap;
                    st.minimap
                };
                if let Some(a) = self
                    .inner
                    .actions
                    .lookup_action("toggle-minimap")
                    .and_downcast::<gio::SimpleAction>()
                {
                    a.set_state(&on.to_variant());
                }
                self.redraw();
            }
            "relayout" => self.relayout(),
            _ => return false,
        }
        true
    }

    fn enter_or_exit(&self) -> bool {
        let primary = self.ctx().selection().selected().last().copied();
        let chain = self.entered();
        let target = {
            let st = self.inner.state.borrow();
            primary
                .and_then(|id| st.model.index.get(&id).copied())
                .filter(|&i| {
                    st.model.items[i].is_capsule() && !st.model.items[i].children.is_empty()
                })
                .filter(|i| chain.last() != Some(i))
        };
        match target {
            Some(i) => {
                self.enter(i);
                true
            }
            None => self.exit(),
        }
    }

    fn escape(&self) -> bool {
        if self.cancel_drag() {
            return true;
        }
        if !self.ctx().selection().selected().is_empty() {
            self.select(Vec::new());
            return true;
        }
        self.exit()
    }

    /// Forgets stored positions inside the entered capsule (everything at
    /// the top level).
    pub fn relayout(&self) {
        let frame = {
            let chain = self.entered();
            let st = self.inner.state.borrow();
            chain.last().map(|&i| st.model.items[i].id)
        };
        let r = self.ctx().engine().edit(|e| {
            // Only this capsule's own boxes: nested capsules keep theirs.
            let ids = e.scene().children(frame).to_vec();
            model::clear_positions(e.scene_mut(), &ids)
        });
        match r {
            Ok(0) => self.toast(if self.playful() {
                "Already tidy — nothing was moved by hand"
            } else {
                "Nothing to re-layout"
            }),
            Ok(_) => {}
            Err(e) => self.toast(&e.to_string()),
        }
    }

    fn install_actions(&self) {
        let group = &self.inner.actions;
        for name in ["frame-all", "frame-selected", "relayout", "enter-exit"] {
            let action = gio::SimpleAction::new(name, None);
            let weak = self.downgrade();
            let n = name.to_owned();
            action.connect_activate(move |_, _| {
                Self::with_weak(&weak, |g| {
                    g.run(&n);
                });
            });
            group.add_action(&action);
        }
        let minimap = gio::SimpleAction::new_stateful("toggle-minimap", None, &true.to_variant());
        let weak = self.downgrade();
        minimap.connect_activate(move |_, _| {
            Self::with_weak(&weak, |g| {
                g.run("toggle-minimap");
            });
        });
        group.add_action(&minimap);
        self.inner.root.insert_action_group("graph", Some(group));
    }

    /// Header widgets: View menu, re-layout button and the search field.
    /// Built once and moved to whichever header asks.
    pub fn header_widgets(&self) -> Vec<gtk::Widget> {
        let cached = self.inner.header.borrow().clone();
        if !cached.is_empty() {
            for w in &cached {
                if let Some(parent) = w.parent() {
                    match parent.downcast::<gtk::Box>() {
                        Ok(b) => b.remove(w),
                        Err(_) => w.unparent(),
                    }
                }
            }
            return cached;
        }
        let menu = gio::Menu::new();
        let item = |label: &str, action: &str, key: &str| {
            let it = gio::MenuItem::new(Some(label), Some(&format!("graph.{action}")));
            it.set_attribute_value(
                keymap::live::KEYMAP_ID,
                Some(&format!("graph.{key}").to_variant()),
            );
            it
        };
        menu.append_item(&item("Frame All", "frame-all", "frame-all"));
        menu.append_item(&item("Frame Selected", "frame-selected", "frame-selected"));
        menu.append_item(&item("Enter / Exit Capsule", "enter-exit", "enter-exit"));
        let more = gio::Menu::new();
        more.append_item(&item("Minimap", "toggle-minimap", "toggle-minimap"));
        more.append_item(&item("Re-layout Capsule", "relayout", "relayout"));
        menu.append_section(None, &more);
        let hints = gio::Menu::new();
        hints.append(Some("Wheel zooms · middle-drag pans"), Some("graph.none"));
        hints.append(
            Some("Drag a cable onto a box to re-point it"),
            Some("graph.none"),
        );
        menu.append_section(None, &hints);
        keymap::live::refresh_menu_accels(&menu);
        let view = gtk::MenuButton::builder()
            .label("View")
            .menu_model(&menu)
            .always_show_arrow(false)
            .css_classes(["header-menu", "flat"])
            .build();
        view.insert_action_group("graph", Some(&self.inner.actions));

        let relayout = gtk::Button::builder()
            .icon_name(crate::editors::pick_icon(&[
                "view-sort-ascending-symbolic",
                "view-refresh-symbolic",
            ]))
            .tooltip_text("Re-layout the capsule you are in")
            .action_name("graph.relayout")
            .css_classes(["area-tool"])
            .build();
        relayout.insert_action_group("graph", Some(&self.inner.actions));
        let minimap = gtk::ToggleButton::builder()
            .icon_name(crate::editors::pick_icon(&[
                "mark-location-symbolic",
                "find-location-symbolic",
                "view-grid-symbolic",
            ]))
            .tooltip_text("Minimap")
            .action_name("graph.toggle-minimap")
            .css_classes(["area-tool"])
            .build();
        minimap.insert_action_group("graph", Some(&self.inner.actions));

        let search = gtk::SearchEntry::builder()
            .placeholder_text("Find nodes…")
            .width_chars(14)
            .css_classes(["graph-search"])
            .build();
        let weak = self.downgrade();
        search.connect_search_changed(move |e| {
            let text = e.text().to_string();
            Self::with_weak(&weak, |g| g.set_search(&text));
        });
        let weak = self.downgrade();
        search.connect_stop_search(move |e| {
            e.set_text("");
            Self::with_weak(&weak, |g| {
                g.inner.area.grab_focus();
            });
        });
        *self.inner.search_entry.borrow_mut() = Some(search.clone());
        let widgets: Vec<gtk::Widget> = vec![
            view.upcast(),
            relayout.upcast(),
            minimap.upcast(),
            search.upcast(),
        ];
        *self.inner.header.borrow_mut() = widgets.clone();
        widgets
    }

    pub fn set_search(&self, text: &str) {
        let matches = self.ctx().engine().with(|e| model::search(e.scene(), text));
        {
            let mut st = self.inner.state.borrow_mut();
            st.search = text.to_owned();
            st.matches = matches;
        }
        self.redraw();
    }

    // ------------------------------------------------------------------
    // Listeners
    // ------------------------------------------------------------------

    fn install_listeners(&self) {
        let weak = self.downgrade();
        let sub = self.ctx().engine().subscribe(move |ev| {
            Self::with_weak(&weak, |g| g.on_doc_event(ev));
        });
        *self.inner.sub.borrow_mut() = Some(sub);
        let sel = self.ctx().selection();
        sel.connect_selection_for(self.downgrade(), |inner, _| {
            let g = DepGraph { inner };
            g.inner.state.borrow_mut().highlight_dirty = true;
            g.redraw();
        });
        sel.connect_hover_for(self.downgrade(), |inner, s| {
            let g = DepGraph { inner };
            g.inner.state.borrow_mut().highlight_dirty = true;
            if s.hovered().is_some() {
                g.ensure_ticking();
            }
            g.redraw();
        });
        self.ctx()
            .preferences()
            .connect_changed_for(self.downgrade(), |inner, _| {
                let g = DepGraph { inner };
                g.inner.state.borrow_mut().info_dirty = true;
                g.inner.texts.clear();
                g.update_empty();
                g.redraw();
            });
    }

    fn on_doc_event(&self, ev: &DocEvent) {
        match ev {
            DocEvent::Scene(events) => {
                let d = Dirt::of(events);
                if d == Dirt::default() {
                    return;
                }
                {
                    let mut st = self.inner.state.borrow_mut();
                    st.placement_dirty |= d.placement;
                    st.info_dirty |= d.info;
                    st.search_dirty |= d.search;
                    st.highlight_dirty |= d.tint;
                }
                if d.placement {
                    self.update_empty();
                    self.refresh_crumbs();
                }
                self.redraw();
            }
            DocEvent::Replaced => {
                {
                    let mut st = self.inner.state.borrow_mut();
                    st.auto_cam = true;
                    st.homed = None;
                    st.placement_dirty = true;
                    st.info_dirty = true;
                    st.search_dirty = true;
                    st.highlight_dirty = true;
                    st.flight = None;
                    st.drag = Drag::None;
                    st.over = Overrides::default();
                }
                self.update_empty();
                self.redraw();
            }
            DocEvent::Colors | DocEvent::Settings(_) => {
                self.inner.state.borrow_mut().info_dirty = true;
                self.redraw();
            }
            DocEvent::CommitEdits => {
                if matches!(self.inner.state.borrow().drag, Drag::Move { .. }) {
                    self.inner.state.borrow_mut().drag = Drag::None;
                    self.commit_move();
                }
            }
            DocEvent::HistoryNavigating => {
                self.cancel_drag();
            }
            _ => {}
        }
    }
}

/// Whether the desktop wants animations (fly-to glides, cable flow).
fn animations() -> bool {
    gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

/// Which caches a batch of scene events invalidates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Dirt {
    /// Box placement (tree, edges, stored positions, capsule shape).
    placement: bool,
    /// Box texts (names, values, status, colors).
    info: bool,
    /// Search matches (names and expressions).
    search: bool,
    /// Upstream / downstream tint (edges).
    tint: bool,
}

impl Dirt {
    fn of(events: &[SceneEvent]) -> Dirt {
        let mut d = Dirt::default();
        for e in events {
            match e {
                SceneEvent::NodeAdded(_)
                | SceneEvent::NodeRemoved(_)
                | SceneEvent::Moved { .. } => {
                    d = Dirt {
                        placement: true,
                        info: true,
                        search: true,
                        tint: true,
                    };
                }
                SceneEvent::GraphChanged { .. } => {
                    // Edges order the layout; diagnostics show as dots.
                    d.placement = true;
                    d.info = true;
                    d.tint = true;
                }
                SceneEvent::Changed { what, .. } => match what {
                    Change::Props => d.placement = true,
                    Change::Name | Change::Kind => {
                        d.placement = true;
                        d.info = true;
                        d.search = true;
                    }
                    Change::Status | Change::Style => d.info = true,
                    Change::Visible | Change::Locked => {}
                },
                SceneEvent::SelectionChanged | SceneEvent::HistoryChanged => {}
            }
        }
        d
    }
}

/// The camera showing everything (or the origin when empty).
fn home_camera(model: &GraphModel, size: (f64, f64)) -> Camera {
    match model.bounds() {
        Some(b) => Camera::framing(&b, size, FRAME_MARGIN, HOME_MAX_ZOOM),
        None => Camera::default(),
    }
}

fn ui_color(c: viscas_scene::Color) -> Color {
    Color {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

/// Box texts for every placed node.
fn node_infos(e: &viscas_engine::Engine, m: &GraphModel) -> HashMap<NodeId, NodeInfo> {
    let scene = e.scene();
    let approx_mode = e.settings().approx;
    let mut out = HashMap::with_capacity(m.items.len());
    for it in &m.items {
        let Some(node) = scene.get(it.id) else {
            continue;
        };
        let tag = node.kind.tag();
        let text = tree_model::row_text_in(scene, node, None);
        let dot = tree_model::has_status(tag).then(|| tree_model::status_dot(scene, it.id));
        let detail = match (&dot, &node.kind) {
            (Some(tree_model::Dot::Error(msg)), _) => Some(tree_model::one_line(msg, 60)),
            (_, NodeKind::Function { params, body }) => Some(tree_model::one_line(
                &format!("({}) = {body}", params.join(", ")),
                60,
            )),
            (_, kind) if crate::editors::expressions::logic::shows_value(kind) => e
                .value(it.id)
                .map(|v| value_preview(&v.exact, &v.approx, approx_mode)),
            _ => text.detail.clone().or_else(|| {
                tree_model::main_source(&node.kind)
                    .map(|s| tree_model::one_line(s, 60))
                    .filter(|s| !s.is_empty() && *s != text.title)
            }),
        };
        let color = e
            .node_color(it.id)
            .filter(|_| tag != KindTag::Folder)
            .map_or(Color::hex(0x8a8a8a), ui_color);
        out.insert(
            it.id,
            NodeInfo {
                title: text.title,
                detail,
                glyph: tree_model::kind_glyph(tag),
                color,
                dot,
                contents: scene.descendants(it.id).len(),
            },
        );
    }
    out
}

/// `= exact  ≈ decimal` (the decimal only when it says more), or just
/// `≈ decimal` in approximate mode.
pub fn value_preview(exact: &str, approx: &str, approx_mode: bool) -> String {
    let a = approx.trim_start_matches('≈');
    if approx_mode && !a.is_empty() {
        return format!("≈ {}", tree_model::one_line(a, 40));
    }
    let mut s = format!("= {}", tree_model::one_line(exact, 32));
    if crate::editors::console::render::shows_approx(exact, approx) {
        s.push_str(&format!("  ≈ {}", tree_model::one_line(a, 16)));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_preview_shows_exact_and_decimal() {
        assert_eq!(value_preview("1/3", "0.333333", false), "= 1/3  ≈ 0.333333");
        assert_eq!(value_preview("4", "4", false), "= 4");
        assert_eq!(value_preview("1/3", "0.333333", true), "≈ 0.333333");
        let long = "x".repeat(100);
        assert!(value_preview(&long, "", false).chars().count() < 40);
    }

    #[test]
    fn scene_events_invalidate_only_what_they_touch() {
        let id = NodeId(1);
        let moved = Dirt::of(&[SceneEvent::Changed {
            id,
            what: Change::Props,
        }]);
        assert_eq!(
            moved,
            Dirt {
                placement: true,
                ..Dirt::default()
            },
            "a stored position only re-places boxes"
        );
        let status = Dirt::of(&[SceneEvent::Changed {
            id,
            what: Change::Status,
        }]);
        assert!(status.info && !status.placement && !status.search && !status.tint);
        assert_eq!(
            Dirt::of(&[SceneEvent::SelectionChanged, SceneEvent::HistoryChanged]),
            Dirt::default()
        );
        let added = Dirt::of(&[SceneEvent::NodeAdded(id)]);
        assert!(added.placement && added.info && added.search && added.tint);
    }

    #[test]
    fn home_camera_frames_the_graph() {
        let mut s = viscas_scene::Scene::new();
        s.add(None, viscas_scene::NodeContent::variable("a", "1"))
            .unwrap();
        let m = GraphModel::of(&s, &Overrides::default());
        let cam = home_camera(&m, (800.0, 600.0));
        let r = cam.rect_to_screen(&m.bounds().unwrap(), (800.0, 600.0));
        assert!(Rect::new(0.0, 0.0, 800.0, 600.0).contains_rect(&r));
        assert_eq!(cam.zoom, HOME_MAX_ZOOM, "a single box is not blown up");
        assert_eq!(
            home_camera(&GraphModel::default(), (8.0, 8.0)),
            Camera::default()
        );
    }
}
