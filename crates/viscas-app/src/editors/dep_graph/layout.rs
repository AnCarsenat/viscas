//! Automatic layered layout of one capsule's contents (GTK-free, unit
//! tested), Sugiyama style:
//!
//! 1. Cycles are broken by dropping DFS back edges (in index order, so the
//!    result is deterministic).
//! 2. Topological layers by longest path: inputs on the left, dependents
//!    to the right of everything they read.
//! 3. Edges spanning several layers get dummy waypoints, then a few
//!    barycenter sweeps (down and up) reorder each layer; the ordering with
//!    the fewest crossings wins.
//! 4. Columns are as wide as their widest box; within a column boxes go
//!    near the mean height of their neighbours without overlapping.
//!
//! Isolated boxes (no edges inside the capsule) are packed in a grid under
//! the layered part instead of piling up in the first column.

use std::collections::HashSet;

/// Horizontal gap between columns and vertical gap between boxes.
pub const COLUMN_GAP: f64 = 72.0;
pub const ROW_GAP: f64 = 24.0;
const SWEEPS: usize = 12;

/// Layers of `n` nodes for edges `(from, to)` (`from` is read by `to`):
/// sources in layer 0, every other node one past its deepest input.
pub fn layers(n: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let dag = acyclic(n, edges);
    let mut indeg = vec![0usize; n];
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(a, b) in &dag {
        out[a].push(b);
        indeg[b] += 1;
    }
    let mut layer = vec![0usize; n];
    // Kahn in index order: deterministic.
    let mut ready: Vec<usize> = (0..n).filter(|&v| indeg[v] == 0).rev().collect();
    while let Some(v) = ready.pop() {
        for &w in &out[v] {
            layer[w] = layer[w].max(layer[v] + 1);
            indeg[w] -= 1;
            if indeg[w] == 0 {
                ready.push(w);
            }
        }
    }
    layer
}

/// `edges` without self loops, duplicates and DFS back edges.
fn acyclic(n: usize, edges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut seen_edge = HashSet::new();
    for &(a, b) in edges {
        if a != b && a < n && b < n && seen_edge.insert((a, b)) {
            out[a].push(b);
        }
    }
    // 0 = unvisited, 1 = on stack, 2 = done.
    let mut state = vec![0u8; n];
    let mut kept = Vec::new();
    for root in 0..n {
        if state[root] != 0 {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(root, 0)];
        state[root] = 1;
        while let Some(top) = stack.last_mut() {
            let v = top.0;
            if top.1 < out[v].len() {
                let w = out[v][top.1];
                top.1 += 1;
                match state[w] {
                    0 => {
                        kept.push((v, w));
                        state[w] = 1;
                        stack.push((w, 0));
                    }
                    2 => kept.push((v, w)),
                    _ => {} // back edge: dropped
                }
            } else {
                state[v] = 2;
                stack.pop();
            }
        }
    }
    kept.sort_unstable();
    kept
}

/// A layered graph with dummy waypoints: `order[l]` lists the vertices of
/// layer `l` left to right (top to bottom on the canvas); vertices `>= n`
/// are dummies. `segments` join vertices of adjacent layers.
#[derive(Clone, Debug, PartialEq)]
pub struct Layered {
    pub n: usize,
    pub layer: Vec<usize>,
    pub order: Vec<Vec<usize>>,
    pub segments: Vec<(usize, usize)>,
}

impl Layered {
    pub fn new(n: usize, edges: &[(usize, usize)]) -> Layered {
        let mut layer = layers(n, edges);
        let mut segments = Vec::new();
        for (a, b) in acyclic(n, edges) {
            let (la, lb) = (layer[a], layer[b]);
            let mut prev = a;
            for l in la + 1..lb {
                let d = layer.len();
                layer.push(l);
                segments.push((prev, d));
                prev = d;
            }
            segments.push((prev, b));
        }
        let depth = layer.iter().copied().max().map_or(0, |m| m + 1);
        let mut order = vec![Vec::new(); depth];
        for (v, &l) in layer.iter().enumerate() {
            order[l].push(v);
        }
        Layered {
            n,
            layer,
            order,
            segments,
        }
    }

    /// Position of every vertex within its layer.
    fn positions(&self) -> Vec<usize> {
        let mut pos = vec![0; self.layer.len()];
        for list in &self.order {
            for (i, &v) in list.iter().enumerate() {
                pos[v] = i;
            }
        }
        pos
    }

    /// Number of crossing segment pairs between adjacent layers.
    pub fn crossings(&self) -> usize {
        let pos = self.positions();
        let mut by_layer: Vec<Vec<(usize, usize)>> = vec![Vec::new(); self.order.len()];
        for &(a, b) in &self.segments {
            by_layer[self.layer[a]].push((pos[a], pos[b]));
        }
        by_layer
            .iter()
            .map(|segs| {
                let mut c = 0;
                for (i, &(a1, b1)) in segs.iter().enumerate() {
                    for &(a2, b2) in &segs[i + 1..] {
                        if (a1 < a2 && b1 > b2) || (a1 > a2 && b1 < b2) {
                            c += 1;
                        }
                    }
                }
                c
            })
            .sum()
    }

    /// Barycenter sweeps; keeps the best ordering seen.
    pub fn reduce_crossings(&mut self) {
        let mut ins: Vec<Vec<usize>> = vec![Vec::new(); self.layer.len()];
        let mut outs: Vec<Vec<usize>> = vec![Vec::new(); self.layer.len()];
        for &(a, b) in &self.segments {
            outs[a].push(b);
            ins[b].push(a);
        }
        let mut best = self.order.clone();
        let mut best_c = self.crossings();
        for sweep in 0..SWEEPS {
            if best_c == 0 {
                break;
            }
            let down = sweep % 2 == 0;
            let layers: Vec<usize> = if down {
                (1..self.order.len()).collect()
            } else {
                (0..self.order.len().saturating_sub(1)).rev().collect()
            };
            for l in layers {
                let pos = self.positions();
                let neighbours = if down { &ins } else { &outs };
                let mut keyed: Vec<(f64, usize, usize)> = self.order[l]
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| {
                        let ns = &neighbours[v];
                        let bary = if ns.is_empty() {
                            i as f64
                        } else {
                            ns.iter().map(|&u| pos[u] as f64).sum::<f64>() / ns.len() as f64
                        };
                        (bary, i, v)
                    })
                    .collect();
                keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                self.order[l] = keyed.into_iter().map(|(_, _, v)| v).collect();
            }
            let c = self.crossings();
            if c < best_c {
                best_c = c;
                best = self.order.clone();
            }
        }
        self.order = best;
    }
}

/// Top-left positions for boxes of `sizes` (width, height) given edges
/// `(from, to)`, starting at the origin.
pub fn layout(sizes: &[(f64, f64)], edges: &[(usize, usize)]) -> Vec<(f64, f64)> {
    let n = sizes.len();
    let mut out = vec![(0.0, 0.0); n];
    if n == 0 {
        return out;
    }
    let mut linked = vec![false; n];
    for &(a, b) in edges {
        if a != b && a < n && b < n {
            linked[a] = true;
            linked[b] = true;
        }
    }
    let members: Vec<usize> = (0..n).filter(|&v| linked[v]).collect();
    let loners: Vec<usize> = (0..n).filter(|&v| !linked[v]).collect();

    // Layered part over the linked boxes only.
    let index: Vec<Option<usize>> = {
        let mut idx = vec![None; n];
        for (i, &v) in members.iter().enumerate() {
            idx[v] = Some(i);
        }
        idx
    };
    let sub_edges: Vec<(usize, usize)> = edges
        .iter()
        .filter_map(|&(a, b)| Some((index.get(a).copied()??, index.get(b).copied()??)))
        .collect();
    let mut g = Layered::new(members.len(), &sub_edges);
    g.reduce_crossings();
    let size_of = |v: usize| -> (f64, f64) {
        if v < members.len() {
            sizes[members[v]]
        } else {
            (0.0, 0.0)
        }
    };
    let mut x = 0.0;
    let mut ys: Vec<f64> = vec![0.0; g.layer.len()];
    let mut ins: Vec<Vec<usize>> = vec![Vec::new(); g.layer.len()];
    for &(a, b) in &g.segments {
        ins[b].push(a);
    }
    let mut bottom: f64 = 0.0;
    let mut xs: Vec<f64> = vec![0.0; g.layer.len()];
    for list in &g.order {
        let width = list
            .iter()
            .map(|&v| size_of(v).0)
            .fold(0.0, f64::max)
            .max(1.0);
        // Desired centers from the inputs (already placed, previous layers).
        let mut cursor = f64::NEG_INFINITY;
        let mut placed: Vec<(usize, f64)> = Vec::new();
        for (i, &v) in list.iter().enumerate() {
            let h = size_of(v).1;
            let wanted = if ins[v].is_empty() {
                i as f64 * (h + ROW_GAP)
            } else {
                let c = ins[v]
                    .iter()
                    .map(|&u| ys[u] + size_of(u).1 / 2.0)
                    .sum::<f64>()
                    / ins[v].len() as f64;
                c - h / 2.0
            };
            let gap = if v < members.len() {
                ROW_GAP
            } else {
                ROW_GAP / 3.0
            };
            let y = wanted.max(cursor);
            cursor = y + h + gap;
            placed.push((v, y));
        }
        for (v, y) in placed {
            ys[v] = y;
            xs[v] = x;
            bottom = bottom.max(y + size_of(v).1);
        }
        x += width + COLUMN_GAP;
    }
    let top = (0..members.len())
        .map(|v| ys[v])
        .fold(f64::INFINITY, f64::min);
    let top = if top.is_finite() { top } else { 0.0 };
    for (i, &v) in members.iter().enumerate() {
        out[v] = (xs[i], ys[i] - top);
    }
    let layered_w = (x - COLUMN_GAP).max(0.0);
    let layered_h = if members.is_empty() {
        0.0
    } else {
        bottom - top + ROW_GAP * 2.0
    };

    // Grid of isolated boxes below.
    if !loners.is_empty() {
        let cell_w = loners.iter().map(|&v| sizes[v].0).fold(0.0, f64::max) + ROW_GAP;
        let cell_h = loners.iter().map(|&v| sizes[v].1).fold(0.0, f64::max) + ROW_GAP;
        let by_width = (layered_w / cell_w).floor() as usize;
        let square = (loners.len() as f64).sqrt().ceil() as usize;
        let cols = by_width.max(square.max(1)).min(loners.len()).max(1);
        for (k, &v) in loners.iter().enumerate() {
            out[v] = (
                (k % cols) as f64 * cell_w,
                layered_h + (k / cols) as f64 * cell_h,
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::geom::Rect;
    use super::*;

    #[test]
    fn layers_follow_longest_path() {
        // 0 -> 1 -> 2, 0 -> 2, 3 alone.
        let l = layers(4, &[(0, 1), (1, 2), (0, 2)]);
        assert_eq!(l, vec![0, 1, 2, 0]);
    }

    #[test]
    fn cycles_are_broken_deterministically() {
        let edges = [(0, 1), (1, 2), (2, 0), (2, 3)];
        let a = layers(4, &edges);
        let b = layers(4, &edges);
        assert_eq!(a, b);
        assert_eq!(a, vec![0, 1, 2, 3]);
        // Self loops and duplicates are ignored.
        assert_eq!(layers(2, &[(0, 0), (0, 1), (0, 1)]), vec![0, 1]);
    }

    #[test]
    fn long_edges_get_waypoints() {
        let g = Layered::new(3, &[(0, 1), (1, 2), (0, 2)]);
        assert_eq!(g.layer.len(), 4, "one dummy for 0 -> 2");
        assert_eq!(g.segments.len(), 4);
        for &(a, b) in &g.segments {
            assert_eq!(g.layer[a] + 1, g.layer[b]);
        }
    }

    /// Two inputs wired crosswise to two outputs.
    fn crossed() -> (usize, Vec<(usize, usize)>) {
        // Layer 0: 0 1 2; layer 1: 3 4 5, wired in reverse.
        (6, vec![(0, 5), (1, 4), (2, 3), (0, 4)])
    }

    #[test]
    fn crossing_reduction_improves() {
        let (n, edges) = crossed();
        let mut g = Layered::new(n, &edges);
        let before = g.crossings();
        assert!(before > 0);
        g.reduce_crossings();
        let after = g.crossings();
        assert!(after < before, "{before} -> {after}");
        assert_eq!(after, 0);
    }

    #[test]
    fn crossing_reduction_never_worsens() {
        // A denser graph: a small butterfly.
        let edges = [
            (0, 4),
            (0, 7),
            (1, 5),
            (1, 6),
            (2, 4),
            (2, 7),
            (3, 5),
            (3, 6),
            (4, 8),
            (5, 8),
            (6, 9),
            (7, 9),
        ];
        let mut g = Layered::new(10, &edges);
        let before = g.crossings();
        g.reduce_crossings();
        assert!(g.crossings() <= before);
    }

    #[test]
    fn layout_is_deterministic_and_left_to_right() {
        let sizes = vec![(100.0, 40.0); 5];
        let edges = vec![(0, 1), (1, 2), (0, 3)];
        let a = layout(&sizes, &edges);
        assert_eq!(a, layout(&sizes, &edges));
        assert!(a[1].0 > a[0].0 && a[2].0 > a[1].0);
        assert!(a[3].0 > a[0].0);
        // The isolated box sits below the layered part.
        let layered_bottom = [0, 1, 2, 3]
            .iter()
            .map(|&v| a[v].1 + 40.0)
            .fold(0.0, f64::max);
        assert!(a[4].1 >= layered_bottom);
    }

    #[test]
    fn boxes_do_not_overlap() {
        let sizes: Vec<(f64, f64)> = (0..12).map(|i| (80.0 + i as f64 * 7.0, 40.0)).collect();
        let edges: Vec<(usize, usize)> = (1..9).map(|i| (i / 3, i + 1)).collect();
        let pos = layout(&sizes, &edges);
        let rects: Vec<Rect> = pos
            .iter()
            .zip(&sizes)
            .map(|(p, s)| Rect::new(p.0, p.1, s.0, s.1).inflate(-1.0))
            .collect();
        for (i, a) in rects.iter().enumerate() {
            for (j, b) in rects.iter().enumerate().skip(i + 1) {
                assert!(!a.intersects(b), "{i} {j}");
            }
        }
    }

    #[test]
    fn empty_and_single() {
        assert!(layout(&[], &[]).is_empty());
        assert_eq!(layout(&[(10.0, 10.0)], &[]), vec![(0.0, 0.0)]);
    }
}
