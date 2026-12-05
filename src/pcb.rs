//! Board pipeline (place, route, pour, DRC) and the board drawing.

use crate::board::{place, pour_net, Board, BOTTOM, TOP};
use crate::diag::Diag;
use crate::draw::{Canvas, Rgb};
use crate::drc::{self, Issue};
use crate::font::{text_strokes, text_width, Anchor};
use crate::footprint::{Shape, Silk};
use crate::geom::P;
use crate::model::Design;
use crate::units::fmt_mm;

pub struct Layout {
    pub board: Board,
    pub drc: Vec<Issue>,
    pub passes: usize,
}

/// Place and route the design, then run DRC. Automatic boards grow when routing fails.
pub fn layout(d: &Design) -> Result<Layout, Vec<Diag>> {
    let auto = d.board.as_ref().map(|b| b.auto).unwrap_or(true);
    let pn = pour_net(d);
    let mut best: Option<(usize, Layout)> = None;
    let tries = if auto { 4 } else { 1 };
    let mut grow = 1.0;
    for _ in 0..tries {
        let mut b = place(d, grow)?;
        let stats = crate::route::route(d, &mut b);
        let issues = drc::check(d, &b);
        let fails = b.unrouted.iter().filter(|u| Some(u.net) != pn).count() * 100 + issues.iter().filter(|i| i.error).count();
        let done = fails == 0;
        if best.as_ref().map(|x| fails < x.0).unwrap_or(true) {
            best = Some((fails, Layout { board: b, drc: issues, passes: stats.passes }));
        }
        if done {
            break;
        }
        grow *= 1.3;
    }
    Ok(best.unwrap().1)
}

pub fn routed_connections(l: &Layout) -> (usize, usize) {
    let total = l.board.connections;
    let open = l.drc.iter().filter(|i| i.code == "E513").count();
    (total.saturating_sub(open), total)
}

pub fn summary(d: &Design, l: &Layout) -> String {
    let b = &l.board;
    let len: f64 = b.tracks.iter().map(|t| (t.a.0 - t.b.0).hypot(t.a.1 - t.b.1)).sum();
    let (ok, total) = routed_connections(l);
    let pour = match pour_net(d) {
        Some(n) if !b.pours.is_empty() => {
            let layers: Vec<&str> = b.pours.iter().map(|p| if p.layer == TOP { "top" } else { "bottom" }).collect();
            format!(", {} pour on {}", d.nets[n].name, layers.join("+"))
        }
        _ => String::new(),
    };
    format!(
        "board {} x {} mm, {} parts, {}/{} connections routed, {} tracks ({} mm), {} vias{}; {}\n",
        fmt_mm(b.w),
        fmt_mm(b.h),
        b.parts.len(),
        ok,
        total,
        b.tracks.len(),
        fmt_mm((len * 10.0).round() / 10.0),
        b.vias.len(),
        pour,
        drc::summary(&l.drc)
    )
}

// ------------------------------------------------------------------ drawing

struct Style {
    bg: Rgb,
    board: Rgb,
    top: Rgb,
    bottom: Rgb,
    /// tracks are drawn a little lighter than pours so they stay readable
    top_track: Rgb,
    bottom_track: Rgb,
    top_op: f64,
    bottom_op: f64,
    pad: Rgb,
    silk: Rgb,
    hole: Rgb,
    edge: Option<Rgb>,
}

const REALISTIC: Style = Style {
    bg: Rgb(0xee, 0xef, 0xf1),
    board: Rgb(0x1e, 0x5c, 0x3a),
    top: Rgb(0x3a, 0x8f, 0x5c),
    bottom: Rgb(0x2b, 0x70, 0x48),
    top_track: Rgb(0x5c, 0xb0, 0x7a),
    bottom_track: Rgb(0x3d, 0x86, 0x5c),
    top_op: 0.78,
    bottom_op: 0.85,
    pad: Rgb(0xd8, 0xa8, 0x45),
    silk: Rgb(0xf4, 0xf4, 0xf0),
    hole: Rgb(0x23, 0x23, 0x23),
    edge: None,
};

const LAYERS: Style = Style {
    bg: Rgb(0xff, 0xff, 0xff),
    board: Rgb(0xf7, 0xf5, 0xee),
    top: Rgb(0xc8, 0x1d, 0x25),
    bottom: Rgb(0x1f, 0x5f, 0xd6),
    top_track: Rgb(0xc8, 0x1d, 0x25),
    bottom_track: Rgb(0x1f, 0x5f, 0xd6),
    top_op: 0.8,
    bottom_op: 0.6,
    pad: Rgb(0xc8, 0x1d, 0x25),
    silk: Rgb(0x55, 0x55, 0x55),
    hole: Rgb(0xff, 0xff, 0xff),
    edge: Some(Rgb(0x20, 0x20, 0x20)),
};

/// Draw the board. `style` is "realistic" (default) or "layers".
pub fn render(d: &Design, l: &Layout, style: &str) -> Canvas {
    let b = &l.board;
    let st = if style == "layers" { &LAYERS } else { &REALISTIC };
    let m = 2.0;
    let (ok, total) = routed_connections(l);
    let head = format!("{} x {} mm  {}/{} routed  {} vias", fmt_mm(b.w), fmt_mm(b.h), ok, total, b.vias.len());
    let full = format!("{}  {}", head, drc::summary(&l.drc));
    // narrow boards get a two-line caption
    let caption: Vec<String> = if text_width(&full, 1.0) <= b.w + m - 0.6 { vec![full] } else { vec![head, drc::summary(&l.drc)] };
    let cap_h = 1.6 * caption.len() as f64;
    let width = (b.w + 2.0 * m).max(caption.iter().map(|t| text_width(t, 1.0)).fold(0.0, f64::max) + m + 1.0);
    let mut c = Canvas::new(-m, -m, width, b.h + 2.0 * m + cap_h, Some(st.bg));
    let outline = b.outline();
    {
        let ly = c.layer("board", 1.0);
        ly.fill(vec![outline.clone()], st.board);
    }
    for (layer, col, tcol, op, name) in [(BOTTOM, st.bottom, st.bottom_track, st.bottom_op, "bottom"), (TOP, st.top, st.top_track, st.top_op, "top")] {
        let ly = c.layer(&format!("copper-{}", name), op);
        for p in b.pours.iter().filter(|p| p.layer == layer) {
            for reg in &p.regions {
                ly.fill(reg.clone(), col);
            }
        }
        for t in b.tracks.iter().filter(|t| t.layer == layer) {
            ly.line(t.a, t.b, t.w, tcol);
        }
        for v in &b.vias {
            ly.circle(v.at, v.d / 2.0, true, 0.0, tcol);
        }
        if style == "layers" {
            for p in b.pads.iter().filter(|p| p.on(layer)) {
                pad_shape(ly, p, col);
            }
        }
    }
    if style != "layers" {
        // exposed pads are not under the mask: draw them solid
        let ly = c.layer("pads", 1.0);
        for p in b.pads.iter().filter(|p| p.on(TOP)) {
            pad_shape(ly, p, st.pad);
        }
    }
    {
        let ly = c.layer("holes", 1.0);
        for v in &b.vias {
            ly.circle(v.at, v.drill / 2.0, true, 0.0, st.hole);
        }
        for p in b.pads.iter().filter(|p| p.th()) {
            ly.circle(p.at, p.drill / 2.0, true, 0.0, st.hole);
        }
        for (h, dia) in &b.holes {
            ly.circle(*h, dia / 2.0, true, 0.0, st.hole);
        }
    }
    {
        let ly = c.layer("silk", 1.0);
        for sh in silk(d, b) {
            match sh {
                SilkShape::Line(pts, w) => ly.poly(pts, w, st.silk),
                SilkShape::Dot(ctr, r) => ly.circle(ctr, r, true, 0.0, st.silk),
            }
        }
    }
    if let Some(e) = st.edge {
        let ly = c.layer("edge", 1.0);
        let mut o = outline.clone();
        o.push(outline[0]);
        ly.poly(o, 0.1, e);
    }
    // unrouted connections as straight orange lines
    {
        let ly = c.layer("ratsnest", 1.0);
        for i in l.drc.iter().filter(|i| i.code == "E513") {
            if let Some(at) = i.at {
                let p = (at.0, b.h - at.1);
                if let Some(q) = nearest_same_net(b, p) {
                    ly.line(p, q, 0.12, Rgb(0xff, 0x8c, 0x00));
                }
            }
        }
    }
    let ly = c.layer("caption", 1.0);
    for (i, t) in caption.iter().enumerate() {
        ly.text(t, (0.0, b.h + m + 0.9 + 1.6 * i as f64), 1.0, Anchor::Start, Rgb(0x44, 0x44, 0x44));
    }
    c
}

/// Silkscreen artwork in board coordinates (outlines, pin-1 dots, reference designators).
pub enum SilkShape {
    /// polyline and stroke width
    Line(Vec<P>, f64),
    /// filled dot: centre and radius
    Dot(P, f64),
}

/// A reference designator on the silkscreen: text of height `size`, baseline anchor at `at`.
/// `rect` is the box the text fills (x0, y0, x1, y1).
#[derive(Clone, Debug)]
pub struct RefLabel {
    pub at: P,
    pub size: f64,
    pub anchor: Anchor,
    pub rect: (f64, f64, f64, f64),
}

type Rect = (f64, f64, f64, f64);

fn overlap(a: &Rect, c: &Rect, gap: f64) -> bool {
    a.0 < c.2 + gap && c.0 < a.2 + gap && a.1 < c.3 + gap && c.1 < a.3 + gap
}

/// True when the segment a-e comes closer than `gap` to the rectangle (exact for the
/// axis-parallel lines footprints are drawn with; other lines are tested by their box).
fn line_near(a: P, e: P, r: &Rect, gap: f64) -> bool {
    overlap(&(a.0.min(e.0), a.1.min(e.1), a.0.max(e.0), a.1.max(e.1)), r, gap)
}

/// Where each placed part's reference designator is printed, in the order of `b.parts`.
/// Inside the body when it fits there; otherwise the first spot around the courtyard that is on
/// the board and clear of pads, holes, other labels and other parts' outlines: centred on a side
/// or lined up with a corner, at the full text height and then at 0.8 mm; then slid along a side,
/// and the same a little further out. Parts are taken in board order; when that leaves one
/// without a spot, the parts with the fewest spots choose first instead. `None` when no spot is
/// clear: the designator is then left off the silkscreen instead of being printed over a pad
/// (the assembly drawing and the pick-and-place file still name the part).
pub fn ref_labels(d: &Design, b: &Board) -> Vec<Option<RefLabel>> {
    const EDGE: f64 = 0.3;
    const GAP: f64 = 0.15;
    // step when sliding along a side, and how much further out the second ring is
    const SLIDE: f64 = 0.25;
    const RING2: f64 = 0.5;
    // openings in the solder mask: silk printed there is clipped by the fab
    let mut openings: Vec<Rect> = b
        .pads
        .iter()
        .map(|p| {
            let (hw, hh) = (p.size.0 / 2.0 + crate::gerber::MASK_MARGIN, p.size.1 / 2.0 + crate::gerber::MASK_MARGIN);
            (p.at.0 - hw, p.at.1 - hh, p.at.0 + hw, p.at.1 + hh)
        })
        .collect();
    for (c, dia) in &b.holes {
        let r = dia / 2.0 + crate::gerber::MASK_MARGIN;
        openings.push((c.0 - r, c.1 - r, c.0 + r, c.1 + r));
    }
    // outline strokes and pin-1 dots, with the part they belong to
    let mut art: Vec<(usize, P, P, f64)> = Vec::new();
    for (i, pp) in b.parts.iter().enumerate() {
        for s in &pp.fp.silk {
            match s {
                Silk::Line(a, e) => art.push((i, pp.tf(*a), pp.tf(*e), 0.075)),
                Silk::Circle(c, r) => art.push((i, pp.tf(*c), pp.tf(*c), *r)),
            }
        }
    }
    // Every spot a part's designator may take, best first, keeping only those that are on the
    // board and clear of pads, holes and outlines (other designators are checked further down).
    let spots: Vec<Vec<RefLabel>> = b
        .parts
        .iter()
        .enumerate()
        .map(|(i, pp)| {
            let name = &d.parts[pp.part].refdes;
            let clear = |r: &Rect, own: bool| -> bool {
                r.0 >= EDGE
                    && r.1 >= EDGE
                    && r.2 <= b.w - EDGE
                    && r.3 <= b.h - EDGE
                    && !openings.iter().any(|o| overlap(r, o, GAP))
                    && !art.iter().any(|(k, a, e, half)| (own || *k != i) && line_near(*a, *e, r, GAP + half))
            };
            let body = pp.body();
            let cy = pp.courtyard();
            let mut near: Vec<RefLabel> = Vec::new();
            let mut further: Vec<RefLabel> = Vec::new();
            let first = if name.chars().count() > 4 { 0.8 } else { 1.0 };
            for size in [first, 0.8] {
                let tw = text_width(name, size);
                let label = |c: (f64, f64, Anchor)| -> RefLabel {
                    let x0 = match c.2 {
                        Anchor::Middle => c.0 - tw / 2.0,
                        Anchor::Start => c.0,
                        Anchor::End => c.0 - tw,
                    };
                    RefLabel { at: (c.0, c.1), size, anchor: c.2, rect: (x0, c.1 - size, x0 + tw, c.1) }
                };
                // inside the body, when the outline leaves room and no pad is in the way
                let (bw, bh) = (body.2 - body.0, body.3 - body.1);
                if tw + 0.6 < bw && bh > size + 0.6 && !has_pads_inside(b, pp.part, body) {
                    let l = label(((body.0 + body.2) / 2.0, (body.1 + body.3) / 2.0 + size / 2.0, Anchor::Middle));
                    // the part's own outline surrounds the text here, so only its inner strokes count
                    let inner = art.iter().any(|(k, a, e, half)| *k == i && line_near(*a, *e, &l.rect, GAP + half));
                    if !inner && clear(&l.rect, false) {
                        near.push(l);
                    }
                }
                // centred on a side of the courtyard, then lined up with its corners
                let mid = (cy.0 + cy.2) / 2.0;
                let midy = (cy.1 + cy.3) / 2.0 + size / 2.0;
                let (up, down) = (cy.1 - 0.2, cy.3 + size + 0.2);
                let ring = [
                    (mid, up, Anchor::Middle),
                    (mid, down, Anchor::Middle),
                    (cy.2 + 0.25, midy, Anchor::Start),
                    (cy.0 - 0.25, midy, Anchor::End),
                    (cy.0, up, Anchor::Start),
                    (cy.2, up, Anchor::End),
                    (cy.0, down, Anchor::Start),
                    (cy.2, down, Anchor::End),
                    (cy.2 + 0.25, cy.1 + size, Anchor::Start),
                    (cy.2 + 0.25, cy.3, Anchor::Start),
                    (cy.0 - 0.25, cy.1 + size, Anchor::End),
                    (cy.0 - 0.25, cy.3, Anchor::End),
                ];
                near.extend(ring.into_iter().map(label).filter(|l| clear(&l.rect, true)));
                // Slid along each side, nearest the middle first, as long as the text stays
                // over (or beside) the courtyard; then the same a little further out.
                let steps = |lo: f64, hi: f64| -> Vec<f64> {
                    let (c, n) = ((lo + hi) / 2.0, ((hi - lo) / 2.0 / SLIDE).floor() as i32);
                    (1..=n).flat_map(|k| [c - k as f64 * SLIDE, c + k as f64 * SLIDE]).collect()
                };
                let xs = steps(cy.0, cy.2);
                let ys = steps(cy.1 + size / 2.0, cy.3 + size / 2.0);
                for away in [0.0, RING2] {
                    let (up, down) = (up - away, down + away);
                    let (right, left) = (cy.2 + 0.25 + away, cy.0 - 0.25 - away);
                    let mut side: Vec<(f64, f64, Anchor)> = Vec::new();
                    if away > 0.0 {
                        side.extend([(mid, up, Anchor::Middle), (mid, down, Anchor::Middle), (right, midy, Anchor::Start), (left, midy, Anchor::End)]);
                    }
                    side.extend(xs.iter().flat_map(|&x| [(x, up, Anchor::Middle), (x, down, Anchor::Middle)]));
                    side.extend(ys.iter().flat_map(|&y| [(right, y, Anchor::Start), (left, y, Anchor::End)]));
                    further.extend(side.into_iter().map(label).filter(|l| clear(&l.rect, true)));
                }
            }
            near.extend(further);
            near
        })
        .collect();
    // each part in turn takes its first spot that no earlier designator is on
    let assign = |order: &[usize]| -> Vec<Option<RefLabel>> {
        let mut placed: Vec<Rect> = Vec::new();
        let mut out: Vec<Option<RefLabel>> = vec![None; b.parts.len()];
        for &i in order {
            if let Some(l) = spots[i].iter().find(|l| !placed.iter().any(|o| overlap(&l.rect, o, GAP))) {
                placed.push(l.rect);
                out[i] = Some(l.clone());
            }
        }
        out
    };
    let mut order: Vec<usize> = (0..b.parts.len()).collect();
    let out = assign(&order);
    let missing = |v: &[Option<RefLabel>]| v.iter().filter(|l| l.is_none()).count();
    if missing(&out) == 0 {
        return out;
    }
    // A part with room to spare may have taken the only spot of a cramped one: let the parts
    // with the fewest spots choose first (ties in board order) and keep that if it leaves fewer off.
    order.sort_by_key(|&i| spots[i].len());
    let cramped = assign(&order);
    if missing(&cramped) < missing(&out) {
        cramped
    } else {
        out
    }
}

pub fn silk(d: &Design, b: &Board) -> Vec<SilkShape> {
    let mut out: Vec<SilkShape> = Vec::new();
    for pp in &b.parts {
        for s in &pp.fp.silk {
            match s {
                Silk::Line(a, e) => out.push(SilkShape::Line(vec![pp.tf(*a), pp.tf(*e)], 0.15)),
                Silk::Circle(ctr, r) => out.push(SilkShape::Dot(pp.tf(*ctr), *r)),
            }
        }
    }
    for (pp, label) in b.parts.iter().zip(ref_labels(d, b)) {
        if let Some(l) = label {
            push_text(&mut out, &d.parts[pp.part].refdes, l.at, l.size, l.anchor);
        }
    }
    out
}

fn push_text(out: &mut Vec<SilkShape>, s: &str, at: P, size: f64, anchor: Anchor) {
    for st in text_strokes(s, at.0, at.1, size, anchor, false) {
        out.push(SilkShape::Line(st, size * 0.13));
    }
}

fn has_pads_inside(b: &Board, part: usize, r: (f64, f64, f64, f64)) -> bool {
    b.pads.iter().any(|p| p.part == part && p.at.0 > r.0 && p.at.0 < r.2 && p.at.1 > r.1 && p.at.1 < r.3)
}

fn nearest_same_net(b: &Board, p: P) -> Option<P> {
    let pad = b.pads.iter().find(|q| (q.at.0 - p.0).abs() < 1e-3 && (q.at.1 - p.1).abs() < 1e-3)?;
    let n = pad.net?;
    b.pads
        .iter()
        .filter(|q| q.net == Some(n) && (q.at.0 - p.0).hypot(q.at.1 - p.1) > 1e-3)
        .map(|q| q.at)
        .min_by(|a, c| (a.0 - p.0).hypot(a.1 - p.1).partial_cmp(&(c.0 - p.0).hypot(c.1 - p.1)).unwrap())
}

fn pad_shape(ly: &mut crate::draw::Layer, p: &crate::board::PadI, col: Rgb) {
    match p.shape {
        Shape::Circle => ly.circle(p.at, p.size.0 / 2.0, true, 0.0, col),
        Shape::Rect => ly.rect(p.at.0 - p.size.0 / 2.0, p.at.1 - p.size.1 / 2.0, p.size.0, p.size.1, col),
    }
}
