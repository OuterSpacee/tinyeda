//! Small 2D geometry kit for copper shapes: capsules (tracks, round pads, vias) and
//! axis-aligned rectangles (rectangular pads). Distances are edge to edge; a negative value
//! means the shapes overlap.

pub type P = (f64, f64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Geo {
    /// segment a-b swept by a disc of radius r (a == b gives a circle)
    Cap { a: P, b: P, r: f64 },
    /// axis-aligned rectangle: centre, half width, half height
    Rect { c: P, hw: f64, hh: f64 },
}

impl Geo {
    pub fn circle(c: P, r: f64) -> Geo {
        Geo::Cap { a: c, b: c, r }
    }
    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        match *self {
            Geo::Cap { a, b, r } => (a.0.min(b.0) - r, a.1.min(b.1) - r, a.0.max(b.0) + r, a.1.max(b.1) + r),
            Geo::Rect { c, hw, hh } => (c.0 - hw, c.1 - hh, c.0 + hw, c.1 + hh),
        }
    }
    /// Distance from a point to the shape edge (negative inside).
    pub fn dist_point(&self, p: P) -> f64 {
        match *self {
            Geo::Cap { a, b, r } => point_seg(p, a, b) - r,
            Geo::Rect { c, hw, hh } => {
                let dx = (p.0 - c.0).abs() - hw;
                let dy = (p.1 - c.1).abs() - hh;
                if dx > 0.0 && dy > 0.0 {
                    dx.hypot(dy)
                } else {
                    dx.max(dy)
                }
            }
        }
    }
    pub fn contains(&self, p: P) -> bool {
        self.dist_point(p) <= 0.0
    }
}

pub fn point_seg(p: P, a: P, b: P) -> f64 {
    let d = (b.0 - a.0, b.1 - a.1);
    let l2 = d.0 * d.0 + d.1 * d.1;
    let t = if l2 < 1e-18 { 0.0 } else { (((p.0 - a.0) * d.0 + (p.1 - a.1) * d.1) / l2).clamp(0.0, 1.0) };
    let q = (a.0 + d.0 * t, a.1 + d.1 * t);
    (p.0 - q.0).hypot(p.1 - q.1)
}

fn cross(o: P, a: P, b: P) -> f64 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

pub fn segs_intersect(a: P, b: P, c: P, d: P) -> bool {
    let d1 = cross(c, d, a);
    let d2 = cross(c, d, b);
    let d3 = cross(a, b, c);
    let d4 = cross(a, b, d);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

pub fn seg_seg(a: P, b: P, c: P, d: P) -> f64 {
    if segs_intersect(a, b, c, d) {
        return 0.0;
    }
    point_seg(a, c, d).min(point_seg(b, c, d)).min(point_seg(c, a, b)).min(point_seg(d, a, b))
}

/// Distance between segment a-b and a rectangle (0 when they touch or overlap).
fn seg_rect(a: P, b: P, c: P, hw: f64, hh: f64) -> f64 {
    let r = Geo::Rect { c, hw, hh };
    if r.contains(a) || r.contains(b) {
        return 0.0;
    }
    let corners = [(c.0 - hw, c.1 - hh), (c.0 + hw, c.1 - hh), (c.0 + hw, c.1 + hh), (c.0 - hw, c.1 + hh)];
    let mut m = r.dist_point(a).min(r.dist_point(b));
    for i in 0..4 {
        let (p, q) = (corners[i], corners[(i + 1) % 4]);
        m = m.min(seg_seg(a, b, p, q));
    }
    m
}

/// Edge-to-edge distance between two shapes (negative when overlapping, exact for rect-rect
/// and capsule-capsule; capsule-rect overlap depth is reported as 0 or less).
pub fn dist(x: &Geo, y: &Geo) -> f64 {
    match (*x, *y) {
        (Geo::Cap { a, b, r }, Geo::Cap { a: c, b: d, r: r2 }) => seg_seg(a, b, c, d) - r - r2,
        (Geo::Cap { a, b, r }, Geo::Rect { c, hw, hh }) | (Geo::Rect { c, hw, hh }, Geo::Cap { a, b, r }) => seg_rect(a, b, c, hw, hh) - r,
        (Geo::Rect { c, hw, hh }, Geo::Rect { c: c2, hw: hw2, hh: hh2 }) => {
            let gx = (c.0 - c2.0).abs() - hw - hw2;
            let gy = (c.1 - c2.1).abs() - hh - hh2;
            if gx > 0.0 && gy > 0.0 {
                gx.hypot(gy)
            } else {
                gx.max(gy)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distances() {
        let a = Geo::Cap { a: (0.0, 0.0), b: (10.0, 0.0), r: 0.5 };
        let b = Geo::Cap { a: (0.0, 2.0), b: (10.0, 2.0), r: 0.5 };
        assert!((dist(&a, &b) - 1.0).abs() < 1e-9);
        let r = Geo::Rect { c: (5.0, 5.0), hw: 1.0, hh: 1.0 };
        assert!((dist(&a, &r) - 3.5).abs() < 1e-9);
        let r2 = Geo::Rect { c: (8.0, 8.0), hw: 1.0, hh: 1.0 };
        assert!((dist(&r, &r2) - (1.0f64.hypot(1.0))).abs() < 1e-9);
        let x = Geo::Cap { a: (5.0, -5.0), b: (5.0, 5.0), r: 0.1 };
        assert!(dist(&a, &x) < 0.0);
        assert!(r.contains((5.5, 4.5)));
    }
}
