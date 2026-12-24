//! Geometry of the dependency graph canvas (GTK-free, unit tested):
//! rectangles, the pan/zoom camera, fly-to flights and patch-cable curves.

/// Smallest and largest camera zoom (1 % to 2000 %).
pub const MIN_ZOOM: f64 = 0.01;
pub const MAX_ZOOM: f64 = 20.0;

/// Duration of a fly-to glide, in seconds.
pub const FLIGHT_SECS: f64 = 0.25;

/// An axis-aligned rectangle (top-left corner and size).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    /// The rectangle spanned by two corners, in any order.
    pub fn from_corners(a: (f64, f64), b: (f64, f64)) -> Rect {
        Rect::new(
            a.0.min(b.0),
            a.1.min(b.1),
            (a.0 - b.0).abs(),
            (a.1 - b.1).abs(),
        )
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn contains(&self, p: (f64, f64)) -> bool {
        p.0 >= self.x && p.0 <= self.right() && p.1 >= self.y && p.1 <= self.bottom()
    }

    /// Whether `other` lies entirely inside.
    pub fn contains_rect(&self, other: &Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.x <= other.right()
            && other.x <= self.right()
            && self.y <= other.bottom()
            && other.y <= self.bottom()
    }

    /// Smallest rectangle containing both.
    pub fn union(&self, other: &Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }

    /// Grown by `d` on every side.
    pub fn inflate(&self, d: f64) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }

    /// Union of `rects`, if any.
    pub fn bounds(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
        rects.into_iter().reduce(|a, b| a.union(&b))
    }
}

/// The canvas camera: the world point shown at the center of the view and
/// the zoom (screen pixels per world unit).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub cx: f64,
    pub cy: f64,
    pub zoom: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            cx: 0.0,
            cy: 0.0,
            zoom: 1.0,
        }
    }
}

impl Camera {
    pub fn to_screen(self, p: (f64, f64), size: (f64, f64)) -> (f64, f64) {
        (
            (p.0 - self.cx) * self.zoom + size.0 / 2.0,
            (p.1 - self.cy) * self.zoom + size.1 / 2.0,
        )
    }

    pub fn to_world(self, s: (f64, f64), size: (f64, f64)) -> (f64, f64) {
        (
            (s.0 - size.0 / 2.0) / self.zoom + self.cx,
            (s.1 - size.1 / 2.0) / self.zoom + self.cy,
        )
    }

    pub fn rect_to_screen(&self, r: &Rect, size: (f64, f64)) -> Rect {
        let (x, y) = self.to_screen((r.x, r.y), size);
        Rect::new(x, y, r.w * self.zoom, r.h * self.zoom)
    }

    /// The world rectangle on screen.
    pub fn visible(&self, size: (f64, f64)) -> Rect {
        let (x, y) = self.to_world((0.0, 0.0), size);
        Rect::new(x, y, size.0 / self.zoom, size.1 / self.zoom)
    }

    /// Multiplies the zoom by `factor` (clamped) keeping the world point
    /// under the screen point `at` fixed.
    pub fn zoom_about(&mut self, factor: f64, at: (f64, f64), size: (f64, f64)) {
        let before = self.to_world(at, size);
        self.zoom = clamp_zoom(self.zoom * factor);
        let after = self.to_world(at, size);
        self.cx += before.0 - after.0;
        self.cy += before.1 - after.1;
    }

    /// Moves the view by a screen-space delta (content follows the
    /// pointer).
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.cx -= dx / self.zoom;
        self.cy -= dy / self.zoom;
    }

    /// The camera showing `r` as large as fits with `margin` screen pixels
    /// around it, zoom limited to `max_zoom`.
    pub fn framing(r: &Rect, size: (f64, f64), margin: f64, max_zoom: f64) -> Camera {
        let (cx, cy) = r.center();
        let aw = (size.0 - 2.0 * margin).max(1.0);
        let ah = (size.1 - 2.0 * margin).max(1.0);
        let zx = if r.w > 0.0 { aw / r.w } else { MAX_ZOOM };
        let zy = if r.h > 0.0 { ah / r.h } else { MAX_ZOOM };
        Camera {
            cx,
            cy,
            zoom: clamp_zoom(zx.min(zy).min(max_zoom)),
        }
    }
}

pub fn clamp_zoom(z: f64) -> f64 {
    if z.is_finite() {
        z.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    }
}

/// Smooth start and stop (cubic), `t` in `[0, 1]`.
pub fn ease_in_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// A camera glide from `from` to `to`, started at time `start` (seconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    pub from: Camera,
    pub to: Camera,
    pub start: f64,
    pub duration: f64,
}

impl Flight {
    pub fn new(from: Camera, to: Camera, start: f64) -> Flight {
        Flight {
            from,
            to,
            start,
            duration: FLIGHT_SECS,
        }
    }

    /// The camera at time `now` and whether the flight is over. The zoom
    /// moves geometrically and the screen-space path stays straight: the
    /// world center is blended with the same weight the zoom uses, so
    /// zooming in and out at once feels like flying, not sliding.
    pub fn at(&self, now: f64) -> (Camera, bool) {
        let raw = if self.duration > 0.0 {
            (now - self.start) / self.duration
        } else {
            1.0
        };
        if raw >= 1.0 {
            return (self.to, true);
        }
        let e = ease_in_out_cubic(raw);
        let (z0, z1) = (self.from.zoom.ln(), self.to.zoom.ln());
        let zoom = (z0 + (z1 - z0) * e).exp();
        // Weight of the center: how far the zoom has moved in "screen
        // scale", so a pure zoom keeps the center still and a pure pan is
        // linear in `e`.
        let w = if (self.to.zoom - self.from.zoom).abs() > 1e-9 {
            (1.0 / zoom - 1.0 / self.from.zoom) / (1.0 / self.to.zoom - 1.0 / self.from.zoom)
        } else {
            e
        };
        let cam = Camera {
            cx: self.from.cx + (self.to.cx - self.from.cx) * w,
            cy: self.from.cy + (self.to.cy - self.from.cy) * w,
            zoom,
        };
        (cam, false)
    }
}

/// A patch cable: cubic Bézier from an output port to an input port,
/// sagging a little under its own weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cable {
    pub p0: (f64, f64),
    pub p1: (f64, f64),
    pub p2: (f64, f64),
    pub p3: (f64, f64),
}

impl Cable {
    /// The cable from `out` (right side of the input node) to `inp` (left
    /// side of the dependent); `unit` is the world size of one local unit
    /// (cables inside capsules are thinner and sag less).
    pub fn between(out: (f64, f64), inp: (f64, f64), unit: f64) -> Cable {
        let dx = inp.0 - out.0;
        let dist = (dx * dx + (inp.1 - out.1).powi(2)).sqrt();
        // Horizontal handles; a backwards cable makes a modest loop
        // instead of swinging across the canvas.
        let reach = if dx >= 0.0 {
            (dx * 0.5).max(48.0 * unit)
        } else {
            60.0 * unit + dx.abs() * 0.1
        };
        let sag = (dist * 0.12).min(40.0 * unit);
        Cable {
            p0: out,
            p1: (out.0 + reach, out.1 + sag),
            p2: (inp.0 - reach, inp.1 + sag),
            p3: inp,
        }
    }

    /// A cable going right to left: it leaves `out` heading left and
    /// enters `inp` from the right (the two boxes face each other).
    pub fn backward(out: (f64, f64), inp: (f64, f64), unit: f64) -> Cable {
        let dx = out.0 - inp.0;
        let dist = (dx * dx + (inp.1 - out.1).powi(2)).sqrt();
        let reach = (dx.abs() * 0.5).max(24.0 * unit);
        let sag = (dist * 0.12).min(40.0 * unit);
        Cable {
            p0: out,
            p1: (out.0 - reach, out.1 + sag),
            p2: (inp.0 + reach, inp.1 + sag),
            p3: inp,
        }
    }

    pub fn point(&self, t: f64) -> (f64, f64) {
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        (
            a * self.p0.0 + b * self.p1.0 + c * self.p2.0 + d * self.p3.0,
            a * self.p0.1 + b * self.p1.1 + c * self.p2.1 + d * self.p3.1,
        )
    }

    /// Bounding box of the control polygon (contains the curve).
    pub fn bounds(&self) -> Rect {
        let xs = [self.p0.0, self.p1.0, self.p2.0, self.p3.0];
        let ys = [self.p0.1, self.p1.1, self.p2.1, self.p3.1];
        let (x0, x1) = (
            xs.iter().copied().fold(f64::INFINITY, f64::min),
            xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        let (y0, y1) = (
            ys.iter().copied().fold(f64::INFINITY, f64::min),
            ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Distance from `p` to the curve (sampled polyline).
    pub fn distance(&self, p: (f64, f64)) -> f64 {
        const STEPS: usize = 32;
        let mut best = f64::INFINITY;
        let mut prev = self.p0;
        for i in 1..=STEPS {
            let cur = self.point(i as f64 / STEPS as f64);
            best = best.min(segment_distance(p, prev, cur));
            prev = cur;
        }
        best
    }
}

/// Distance from `p` to the segment `a`–`b`.
pub fn segment_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 0.0 {
        (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (qx, qy) = (a.0 + t * vx, a.1 + t * vy);
    ((p.0 - qx).powi(2) + (p.1 - qy).powi(2)).sqrt()
}

/// Spacing of the dot grid in world units for `zoom`: a power of 4 times
/// the base step that keeps dots between `min_px` and `4 * min_px` apart
/// on screen, plus the fade (0..1) of the next finer level.
pub fn grid_step(base: f64, zoom: f64, min_px: f64) -> (f64, f64) {
    let mut step = base;
    while step * zoom < min_px {
        step *= 4.0;
    }
    while step * zoom >= 4.0 * min_px {
        step /= 4.0;
    }
    let px = step * zoom;
    // 1 at 4*min_px (finer level fully visible), 0 at min_px.
    let fade = ((px - min_px) / (3.0 * min_px)).clamp(0.0, 1.0);
    (step, fade)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f64, f64) = (800.0, 600.0);

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    #[test]
    fn screen_world_round_trip() {
        let cam = Camera {
            cx: 10.0,
            cy: -4.0,
            zoom: 2.5,
        };
        let p = (123.0, 45.0);
        assert!(close(cam.to_world(cam.to_screen(p, SIZE), SIZE), p));
        assert!(close(cam.to_screen((10.0, -4.0), SIZE), (400.0, 300.0)));
        let v = cam.visible(SIZE);
        assert!((v.w - 320.0).abs() < 1e-9 && (v.h - 240.0).abs() < 1e-9);
    }

    #[test]
    fn zoom_about_keeps_the_point_under_the_pointer() {
        let mut cam = Camera::default();
        let at = (620.0, 110.0);
        let before = cam.to_world(at, SIZE);
        cam.zoom_about(3.0, at, SIZE);
        assert!((cam.zoom - 3.0).abs() < 1e-12);
        assert!(close(cam.to_world(at, SIZE), before));
        // Clamped at both ends, still anchored.
        cam.zoom_about(1e6, at, SIZE);
        assert_eq!(cam.zoom, MAX_ZOOM);
        assert!(close(cam.to_world(at, SIZE), before));
        cam.zoom_about(1e-9, at, SIZE);
        assert_eq!(cam.zoom, MIN_ZOOM);
        assert!(close(cam.to_world(at, SIZE), before));
    }

    #[test]
    fn pan_moves_content_with_the_pointer() {
        let mut cam = Camera {
            zoom: 2.0,
            ..Camera::default()
        };
        let p = (5.0, 5.0);
        let s = cam.to_screen(p, SIZE);
        cam.pan(30.0, -10.0);
        assert!(close(cam.to_screen(p, SIZE), (s.0 + 30.0, s.1 - 10.0)));
    }

    #[test]
    fn framing_fits_the_rect() {
        let r = Rect::new(100.0, 100.0, 400.0, 100.0);
        let cam = Camera::framing(&r, SIZE, 20.0, MAX_ZOOM);
        let s = cam.rect_to_screen(&r, SIZE);
        assert!((s.w - 760.0).abs() < 1e-6, "width-limited");
        assert!(Rect::new(0.0, 0.0, SIZE.0, SIZE.1).contains_rect(&s));
        assert!(close(cam.to_screen(r.center(), SIZE), (400.0, 300.0)));
        // Tiny targets stop at the zoom cap.
        let small = Rect::new(0.0, 0.0, 1.0, 1.0);
        assert_eq!(Camera::framing(&small, SIZE, 20.0, 1.5).zoom, 1.5);
    }

    #[test]
    fn easing_is_monotonic_and_symmetric() {
        assert_eq!(ease_in_out_cubic(0.0), 0.0);
        assert_eq!(ease_in_out_cubic(1.0), 1.0);
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-12);
        let mut prev = 0.0;
        for i in 1..=100 {
            let t = f64::from(i) / 100.0;
            let e = ease_in_out_cubic(t);
            assert!(e >= prev);
            assert!((e + ease_in_out_cubic(1.0 - t) - 1.0).abs() < 1e-12);
            prev = e;
        }
        // Slow at the ends.
        assert!(ease_in_out_cubic(0.1) < 0.1);
        assert!(ease_in_out_cubic(0.9) > 0.9);
    }

    #[test]
    fn flight_goes_from_start_to_end() {
        let from = Camera::default();
        let to = Camera {
            cx: 500.0,
            cy: -200.0,
            zoom: 4.0,
        };
        let f = Flight::new(from, to, 10.0);
        assert_eq!(f.at(10.0), (from, false));
        assert_eq!(f.at(10.0 + FLIGHT_SECS), (to, true));
        assert_eq!(f.at(99.0), (to, true));
        let (mid, done) = f.at(10.0 + FLIGHT_SECS / 2.0);
        assert!(!done);
        assert!(mid.zoom > 1.0 && mid.zoom < 4.0);
        assert!((mid.zoom - 2.0).abs() < 1e-9, "geometric zoom midpoint");
        let mut prev = f64::NEG_INFINITY;
        for i in 0..=20 {
            let (c, _) = f.at(10.0 + FLIGHT_SECS * f64::from(i) / 20.0);
            assert!(c.cx >= prev - 1e-9, "center moves monotonically");
            prev = c.cx;
        }
        // A pure pan is eased linearly in the center.
        let pan = Flight::new(from, Camera { cx: 100.0, ..from }, 0.0);
        let (c, _) = pan.at(FLIGHT_SECS / 2.0);
        assert!((c.cx - 50.0).abs() < 1e-9);
    }

    #[test]
    fn cable_endpoints_and_hit_distance() {
        let c = Cable::between((0.0, 0.0), (200.0, 50.0), 1.0);
        assert!(close(c.point(0.0), (0.0, 0.0)));
        assert!(close(c.point(1.0), (200.0, 50.0)));
        // Leaves and enters horizontally.
        assert!(c.p1.0 > c.p0.0 && c.p2.0 < c.p3.0);
        // Sags below the straight line.
        let mid = c.point(0.5);
        assert!(mid.1 > 25.0);
        assert!(c.distance(mid) < 1e-6);
        assert!(c.distance((100.0, -80.0)) > 50.0);
        assert!(c.bounds().contains(mid));
        // A backwards cable still leaves to the right.
        let back = Cable::between((100.0, 0.0), (0.0, 0.0), 1.0);
        assert!(back.p1.0 > 100.0 && back.p2.0 < 0.0);
    }

    #[test]
    fn rect_helpers() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 10.0, 10.0);
        assert!(a.intersects(&b));
        assert_eq!(a.union(&b), Rect::new(0.0, 0.0, 15.0, 15.0));
        assert!(!a.contains_rect(&b));
        assert!(a.inflate(5.0).contains_rect(&b.inflate(-1.0)));
        assert_eq!(
            Rect::from_corners((10.0, 2.0), (4.0, 8.0)),
            Rect::new(4.0, 2.0, 6.0, 6.0)
        );
        assert_eq!(Rect::bounds([]), None);
    }

    #[test]
    fn grid_step_keeps_dots_apart() {
        for z in [0.01, 0.07, 0.3, 1.0, 2.7, 19.0] {
            let (step, fade) = grid_step(24.0, z, 12.0);
            let px = step * z;
            assert!((12.0..48.0).contains(&px), "{z}: {px}");
            assert!((0.0..=1.0).contains(&fade));
        }
    }
}
