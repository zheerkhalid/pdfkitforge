//! Plane geometry for redaction: cutting marked areas out of drawings.
//!
//! A drawing (path) that is only partly under a mark is rebuilt without the
//! part under the mark, instead of being kept whole under the box:
//! * filled shapes are flattened to polygons and each polygon is cut into
//!   the pieces that lie outside the mark (the outside of a convex shape is
//!   split into convex regions, one per edge, and the polygon is clipped to
//!   each with Sutherland–Hodgman). Clipping a polygon to a convex region
//!   keeps its winding number at every point of the region, so the pieces
//!   fill exactly the same area outside the mark with either fill rule;
//! * stroked lines are flattened to polylines and the parts that come within
//!   the line width of the mark are cut away (Cyrus–Beck).
//!
//! Everything works in the drawing's own coordinate space; a mark is mapped
//! into it as a convex quadrilateral.

pub type P = (f32, f32);

/// A convex polygon as half-planes `nx·x + ny·y + c <= 0` (inside), with
/// unit normals pointing out.
#[derive(Clone, Debug)]
pub struct Convex {
    pub edges: Vec<(f32, f32, f32)>,
    pub pts: Vec<P>,
}

fn cross(o: P, a: P, b: P) -> f32 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

/// Removes repeated points and a closing point equal to the first.
fn dedup(pts: &[P], eps: f32) -> Vec<P> {
    let mut out: Vec<P> = Vec::with_capacity(pts.len());
    for &p in pts {
        if out.last().map(|q: &P| (q.0 - p.0).abs() <= eps && (q.1 - p.1).abs() <= eps) != Some(true) {
            out.push(p);
        }
    }
    while out.len() > 1 {
        let (f, l) = (out[0], out[out.len() - 1]);
        if (f.0 - l.0).abs() <= eps && (f.1 - l.1).abs() <= eps {
            out.pop();
        } else {
            break;
        }
    }
    out
}

pub fn area(poly: &[P]) -> f32 {
    let n = poly.len();
    if n < 3 {
        return 0.0;
    }
    let mut a = 0.0f64;
    for i in 0..n {
        let (p, q) = (poly[i], poly[(i + 1) % n]);
        a += p.0 as f64 * q.1 as f64 - q.0 as f64 * p.1 as f64;
    }
    (a / 2.0) as f32
}

pub fn bbox(pts: &[P]) -> Option<[f32; 4]> {
    let mut it = pts.iter();
    let f = it.next()?;
    let mut b = [f.0, f.1, f.0, f.1];
    for p in it {
        b[0] = b[0].min(p.0);
        b[1] = b[1].min(p.1);
        b[2] = b[2].max(p.0);
        b[3] = b[3].max(p.1);
    }
    Some(b)
}

pub fn boxes_meet(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

impl Convex {
    /// A convex polygon from its corners (either orientation). `None` when
    /// the points are not convex or have no area.
    pub fn from_points(pts: &[P]) -> Option<Convex> {
        let scale = bbox(pts).map(|b| (b[2] - b[0]).abs().max((b[3] - b[1]).abs())).unwrap_or(0.0);
        let mut pts = dedup(pts, scale * 1e-6);
        // Drop collinear points.
        let mut i = 0;
        while pts.len() >= 3 && i < pts.len() {
            let n = pts.len();
            let (a, b, c) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            if cross(a, b, c).abs() <= scale * scale * 1e-7 {
                pts.remove(i);
            } else {
                i += 1;
            }
        }
        if pts.len() < 3 || area(&pts).abs() <= scale * scale * 1e-6 {
            return None;
        }
        if area(&pts) < 0.0 {
            pts.reverse();
        }
        let n = pts.len();
        for i in 0..n {
            if cross(pts[i], pts[(i + 1) % n], pts[(i + 2) % n]) < 0.0 {
                return None;
            }
        }
        let edges = (0..n)
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % n]);
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let len = (dx * dx + dy * dy).sqrt();
                // Counter-clockwise: the outward normal is to the right.
                let (nx, ny) = (dy / len, -dx / len);
                (nx, ny, -(nx * a.0 + ny * a.1))
            })
            .collect();
        Some(Convex { edges, pts })
    }

    /// The same shape with every edge moved out by `e`.
    pub fn grow(&self, e: f32) -> Convex {
        let edges: Vec<(f32, f32, f32)> = self.edges.iter().map(|&(nx, ny, c)| (nx, ny, c - e)).collect();
        // Corners of the grown shape: intersections of neighbouring edges.
        let n = edges.len();
        let pts = (0..n)
            .map(|i| {
                let (a1, b1, c1) = edges[(i + n - 1) % n];
                let (a2, b2, c2) = edges[i];
                let det = a1 * b2 - a2 * b1;
                if det.abs() < 1e-9 {
                    let p = self.pts[i];
                    (p.0 + a2 * e, p.1 + b2 * e)
                } else {
                    ((-c1 * b2 + c2 * b1) / det, (-a1 * c2 + a2 * c1) / det)
                }
            })
            .collect();
        Convex { edges, pts }
    }

    pub fn contains(&self, p: P) -> bool {
        self.edges.iter().all(|&(nx, ny, c)| nx * p.0 + ny * p.1 + c <= 0.0)
    }

    pub fn bbox(&self) -> [f32; 4] {
        bbox(&self.pts).unwrap_or([0.0; 4])
    }

    /// The part of the segment a→b inside the shape, as parameters t0..t1.
    pub fn segment_inside(&self, a: P, b: P) -> Option<(f32, f32)> {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (mut t0, mut t1) = (0.0f32, 1.0f32);
        for &(nx, ny, c) in &self.edges {
            let num = nx * a.0 + ny * a.1 + c; // value at t = 0
            let den = nx * dx + ny * dy; // change per unit t
            if den.abs() < 1e-12 {
                if num > 0.0 {
                    return None;
                }
                continue;
            }
            let t = -num / den;
            if den > 0.0 {
                t1 = t1.min(t);
            } else {
                t0 = t0.max(t);
            }
            if t0 > t1 {
                return None;
            }
        }
        Some((t0, t1))
    }
}

/// Sutherland–Hodgman against one half-plane. `inside`: keep the side where
/// `nx·x + ny·y + c <= 0`; otherwise keep the other side.
fn clip_half(poly: &[P], h: (f32, f32, f32), inside: bool) -> Vec<P> {
    let n = poly.len();
    if n == 0 {
        return Vec::new();
    }
    let f = |p: P| {
        let v = h.0 * p.0 + h.1 * p.1 + h.2;
        if inside {
            v
        } else {
            -v
        }
    };
    let mut out = Vec::with_capacity(n + 4);
    for i in 0..n {
        let (cur, nxt) = (poly[i], poly[(i + 1) % n]);
        let (fc, fn_) = (f(cur), f(nxt));
        if fc <= 0.0 {
            out.push(cur);
        }
        if (fc <= 0.0) != (fn_ <= 0.0) {
            let t = fc / (fc - fn_);
            out.push((cur.0 + (nxt.0 - cur.0) * t, cur.1 + (nxt.1 - cur.1) * t));
        }
    }
    out
}

fn keep(poly: Vec<P>) -> Option<Vec<P>> {
    (poly.len() >= 3 && area(&poly).abs() > 1e-9).then_some(poly)
}

/// The parts of a polygon outside a convex shape: one convex region per
/// edge (outside that edge, inside all earlier ones).
pub fn subtract(poly: &[P], q: &Convex) -> Vec<Vec<P>> {
    let (Some(pb), qb) = (bbox(poly), q.bbox()) else { return Vec::new() };
    if !boxes_meet(pb, qb) {
        return vec![poly.to_vec()];
    }
    let mut out = Vec::new();
    for i in 0..q.edges.len() {
        let mut piece = poly.to_vec();
        for &e in &q.edges[..i] {
            piece = clip_half(&piece, e, true);
            if piece.is_empty() {
                break;
            }
        }
        if piece.is_empty() {
            continue;
        }
        piece = clip_half(&piece, q.edges[i], false);
        if let Some(p) = keep(piece) {
            out.push(p);
        }
    }
    out
}

/// Whether a polygon has any part inside a convex shape.
pub fn touches(poly: &[P], q: &Convex) -> bool {
    let (Some(pb), qb) = (bbox(poly), q.bbox()) else { return false };
    if !boxes_meet(pb, qb) {
        return false;
    }
    let mut piece = poly.to_vec();
    for &e in &q.edges {
        piece = clip_half(&piece, e, true);
        if piece.is_empty() {
            return false;
        }
    }
    piece.len() >= 3
}

/// The part of a polygon inside a convex shape.
pub fn intersect(poly: &[P], q: &Convex) -> Option<Vec<P>> {
    let mut piece = poly.to_vec();
    for &e in &q.edges {
        piece = clip_half(&piece, e, true);
        if piece.is_empty() {
            return None;
        }
    }
    keep(piece)
}

fn lerp(a: P, b: P, t: f32) -> P {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// Cuts a polyline where it passes through `q`; returns the pieces outside
/// and whether anything was cut.
pub fn cut_polyline(pl: &[P], q: &Convex) -> (Vec<Vec<P>>, bool) {
    let Some(pb) = bbox(pl) else { return (Vec::new(), false) };
    if !boxes_meet(pb, q.bbox()) {
        return (vec![pl.to_vec()], false);
    }
    if pl.len() == 1 {
        return if q.contains(pl[0]) { (Vec::new(), true) } else { (vec![pl.to_vec()], false) };
    }
    let mut out = Vec::new();
    let mut cur: Vec<P> = Vec::new();
    let mut cut = false;
    for w in pl.windows(2) {
        let (a, b) = (w[0], w[1]);
        let inside = if a == b { q.contains(a).then_some((0.0, 1.0)) } else { q.segment_inside(a, b) };
        match inside {
            None => {
                if cur.is_empty() {
                    cur.push(a);
                }
                cur.push(b);
            }
            Some((t0, t1)) => {
                cut = true;
                if t0 > 1e-6 {
                    if cur.is_empty() {
                        cur.push(a);
                    }
                    cur.push(lerp(a, b, t0));
                }
                if cur.len() >= 2 {
                    out.push(std::mem::take(&mut cur));
                }
                cur.clear();
                if t1 < 1.0 - 1e-6 {
                    cur.push(lerp(a, b, t1));
                    cur.push(b);
                }
            }
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    (out, cut)
}

/// The parts of a polyline inside `q`, and whether anything was cut off.
pub fn keep_inside(pl: &[P], q: &Convex) -> (Vec<Vec<P>>, bool) {
    let mut out = Vec::new();
    let mut cur: Vec<P> = Vec::new();
    let mut cut = false;
    if pl.len() == 1 {
        return if q.contains(pl[0]) { (vec![pl.to_vec()], false) } else { (Vec::new(), true) };
    }
    for w in pl.windows(2) {
        let (a, b) = (w[0], w[1]);
        let inside = if a == b { q.contains(a).then_some((0.0, 1.0)) } else { q.segment_inside(a, b) };
        match inside {
            None => {
                cut = true;
                if cur.len() >= 2 {
                    out.push(std::mem::take(&mut cur));
                }
                cur.clear();
            }
            Some((t0, t1)) => {
                let (p0, p1) = (lerp(a, b, t0), lerp(a, b, t1));
                if t0 > 1e-6 || cur.is_empty() {
                    if t0 > 1e-6 {
                        cut = true;
                        if cur.len() >= 2 {
                            out.push(std::mem::take(&mut cur));
                        }
                        cur.clear();
                    }
                    cur.push(p0);
                }
                cur.push(p1);
                if t1 < 1.0 - 1e-6 {
                    cut = true;
                    if cur.len() >= 2 {
                        out.push(std::mem::take(&mut cur));
                    }
                    cur.clear();
                }
            }
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    (out, cut)
}

/// Splits a polyline at corners whose miter tip (miter joins, PDF's default
/// miter limit of 10) would reach into `q`; the line then ends there with a
/// cap instead of a pointed corner.
pub fn split_at_miters(pl: &[P], hw: f32, q: &Convex) -> (Vec<Vec<P>>, bool) {
    if pl.len() < 3 || hw <= 0.0 {
        return (vec![pl.to_vec()], false);
    }
    let mut out = Vec::new();
    let mut start = 0;
    let mut split = false;
    for i in 1..pl.len() - 1 {
        if let Some(tip) = miter_tip(pl[i - 1], pl[i], pl[i + 1], hw) {
            if q.contains(tip) {
                out.push(pl[start..=i].to_vec());
                start = i;
                split = true;
            }
        }
    }
    out.push(pl[start..].to_vec());
    (out, split)
}

/// The tip of a miter join at `v` (None when it would be bevelled).
pub fn miter_tip(a: P, v: P, b: P, hw: f32) -> Option<P> {
    let n = |p: P| {
        let l = (p.0 * p.0 + p.1 * p.1).sqrt();
        (l > 1e-9).then(|| (p.0 / l, p.1 / l))
    };
    let d1 = n((v.0 - a.0, v.1 - a.1))?;
    let d2 = n((b.0 - v.0, b.1 - v.1))?;
    // Angle between the two segments at v.
    let cos_phi = -(d1.0 * d2.0 + d1.1 * d2.1);
    let sin_half = ((1.0 - cos_phi) / 2.0).max(0.0).sqrt();
    if sin_half < 0.1 {
        // Beyond the miter limit: drawn bevelled, nothing sticks out.
        return None;
    }
    let dir = n((d1.0 - d2.0, d1.1 - d2.1))?;
    let len = hw / sin_half;
    Some((v.0 + dir.0 * len, v.1 + dir.1 * len))
}

/// Points along a cubic Bézier (excluding the start point).
pub fn flatten_cubic(p0: P, p1: P, p2: P, p3: P, tol: f32, out: &mut Vec<P>) {
    let dd = |a: P, b: P, c: P| ((a.0 - 2.0 * b.0 + c.0).powi(2) + (a.1 - 2.0 * b.1 + c.1).powi(2)).sqrt();
    let m = dd(p0, p1, p2).max(dd(p1, p2, p3));
    let n = ((0.75 * m / tol.max(1e-6)).sqrt().ceil() as usize).clamp(1, 256);
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        out.push((
            a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0,
            a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1,
        ));
    }
}

/// One drawing command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    M(P),
    L(P),
    C(P, P, P),
}

/// A subpath: commands (starting with a move) and whether it is closed.
#[derive(Clone, Debug, PartialEq)]
pub struct Sub {
    pub cmds: Vec<Cmd>,
    pub closed: bool,
}

impl Sub {
    /// All points, control points included (a conservative box).
    pub fn points(&self) -> Vec<P> {
        let mut v = Vec::new();
        for c in &self.cmds {
            match *c {
                Cmd::M(p) | Cmd::L(p) => v.push(p),
                Cmd::C(a, b, p) => v.extend([a, b, p]),
            }
        }
        v
    }

    /// The subpath as a polyline (closing point not repeated).
    pub fn flatten(&self, tol: f32) -> Vec<P> {
        let mut out: Vec<P> = Vec::new();
        for c in &self.cmds {
            match *c {
                Cmd::M(p) | Cmd::L(p) => out.push(p),
                Cmd::C(a, b, p) => {
                    let s = out.last().copied().unwrap_or(a);
                    flatten_cubic(s, a, b, p, tol, &mut out);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(l: f32, b: f32, r: f32, t: f32) -> Vec<P> {
        vec![(l, b), (r, b), (r, t), (l, t)]
    }

    #[test]
    fn subtract_keeps_area_outside_only() {
        let poly = square(0.0, 0.0, 100.0, 10.0);
        let hole = Convex::from_points(&square(40.0, -5.0, 60.0, 20.0)).unwrap();
        let parts = subtract(&poly, &hole);
        let total: f32 = parts.iter().map(|p| area(p).abs()).sum();
        assert!((total - 800.0).abs() < 0.01, "{total}");
        for p in &parts {
            for &(x, _) in p {
                assert!(x <= 40.001 || x >= 59.999, "{x}");
            }
        }
        // A hole in the middle of a big shape: the ring remains.
        let big = square(0.0, 0.0, 100.0, 100.0);
        let mid = Convex::from_points(&square(40.0, 40.0, 60.0, 60.0)).unwrap();
        let total: f32 = subtract(&big, &mid).iter().map(|p| area(p).abs()).sum();
        assert!((total - 9600.0).abs() < 0.05, "{total}");
        // Clockwise input works the same.
        let mut cw = big.clone();
        cw.reverse();
        let total: f32 = subtract(&cw, &mid).iter().map(|p| area(p).abs()).sum();
        assert!((total - 9600.0).abs() < 0.05);
    }

    #[test]
    fn polylines_are_cut_and_kept() {
        let q = Convex::from_points(&square(40.0, -5.0, 60.0, 5.0)).unwrap();
        let (parts, cut) = cut_polyline(&[(0.0, 0.0), (100.0, 0.0)], &q);
        assert!(cut);
        let close = |a: &[Vec<P>], b: &[Vec<P>]| {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.len() == y.len() && x.iter().zip(y).all(|(p, q)| (p.0 - q.0).abs() < 1e-3 && (p.1 - q.1).abs() < 1e-3))
        };
        assert!(close(&parts, &[vec![(0.0, 0.0), (40.0, 0.0)], vec![(60.0, 0.0), (100.0, 0.0)]]), "{parts:?}");
        let (parts, cut) = cut_polyline(&[(0.0, 10.0), (100.0, 10.0)], &q);
        assert!(!cut);
        assert_eq!(parts.len(), 1);
        let (inside, cut) = keep_inside(&[(0.0, 0.0), (100.0, 0.0)], &q);
        assert!(cut);
        assert!(close(&inside, &[vec![(40.0, 0.0), (60.0, 0.0)]]), "{inside:?}");
        // A sharp corner whose miter would poke into the box.
        let q = Convex::from_points(&square(48.0, 12.0, 52.0, 30.0)).unwrap();
        let (parts, split) = split_at_miters(&[(40.0, 0.0), (50.0, 10.0), (60.0, 0.0)], 2.0, &q);
        assert!(split);
        assert_eq!(parts.len(), 2);
    }

    #[test]
    fn convex_checks() {
        assert!(Convex::from_points(&[(0.0, 0.0), (10.0, 0.0), (5.0, 2.0), (10.0, 10.0), (0.0, 10.0)]).is_none());
        assert!(Convex::from_points(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)]).is_none());
        let c = Convex::from_points(&square(0.0, 0.0, 10.0, 10.0)).unwrap().grow(1.0);
        assert!(c.contains((-0.9, 5.0)) && !c.contains((-1.1, 5.0)));
        let b = c.bbox();
        assert!((b[0] + 1.0).abs() < 1e-4 && (b[3] - 11.0).abs() < 1e-4, "{b:?}");
    }
}
