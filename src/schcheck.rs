//! Drawing-quality check for generated schematics: overlapping text, wires through symbols or
//! pin leads, wires of different nets running on top of each other, and colliding symbols.
//! Every example must come out with zero findings.

use crate::draw::Pt;
use crate::font::{text_width, Anchor};
use crate::model::Design;
use crate::schematic::{label_rect, power_text, Schematic, REF_SIZE, VAL_SIZE};
use crate::symbols::{G, NUM_SIZE};

type Rect = (f64, f64, f64, f64);

fn hit(a: &Rect, b: &Rect) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

fn grow(r: Rect, e: f64) -> Rect {
    (r.0 - e, r.1 - e, r.2 + e, r.3 + e)
}

/// Box of a horizontal string with its baseline anchor at `at` (y grows downward).
pub fn text_box(s: &str, at: Pt, size: f64, anchor: Anchor) -> Rect {
    let w = text_width(s, size);
    let x0 = match anchor {
        Anchor::Start => at.0,
        Anchor::Middle => at.0 - w / 2.0,
        Anchor::End => at.0 - w,
    };
    let desc = if s.chars().any(|c| "gjpqy,;µμ".contains(c)) { 0.33 * size } else { 0.0 };
    (x0, at.1 - size, x0 + w, at.1 + desc)
}

fn seg_rect(a: (f64, f64), b: (f64, f64), e: f64) -> Rect {
    (a.0.min(b.0) - e, a.1.min(b.1) - e, a.0.max(b.0) + e, a.1.max(b.1) + e)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Owner {
    Sym(usize),
    Power(usize),
    Label(usize),
}

struct Text {
    what: String,
    r: Rect,
    owner: Owner,
    /// text drawn inside its own symbol (pin names) or on its own pin (pin numbers)
    inner: bool,
}

struct Lead {
    sym: usize,
    pin: usize,
    net: Option<usize>,
    tip: (f64, f64),
    inner: (f64, f64),
}

struct Seg {
    net: usize,
    a: (f64, f64),
    b: (f64, f64),
    /// label stub (owner label index) or wire
    label: Option<usize>,
}

/// All drawing problems found, one line each.
pub fn check(d: &Design, s: &Schematic) -> Vec<String> {
    findings(d, s).into_iter().map(|f| f.0).collect()
}

/// Drawing problems with the parts involved in each (used to move parts and try again).
pub fn findings(d: &Design, s: &Schematic) -> Vec<(String, Vec<usize>)> {
    // parts an element belongs to
    let own = |o: Owner| -> Vec<usize> {
        match o {
            Owner::Sym(i) => vec![s.syms[i].part],
            Owner::Power(k) => vec![s.powers[k].part],
            // a label stands for its whole net: moving any part on the net may make room for a wire
            Owner::Label(k) => {
                let mut v: Vec<usize> = d.nets[s.labels[k].net].pins.iter().map(|x| x.0).collect();
                v.dedup();
                v
            }
        }
    };
    let mut texts: Vec<Text> = Vec::new();
    let mut leads: Vec<Lead> = Vec::new();
    let mut bodies: Vec<(Rect, usize)> = Vec::new();
    for (i, ps) in s.syms.iter().enumerate() {
        let part = &d.parts[ps.part];
        bodies.push((ps.sym.bbox, i));
        for gr in &ps.sym.body {
            if let G::Text { s: t, at, size, anchor } = gr {
                texts.push(Text { what: format!("{} pin name {}", part.refdes, t), r: text_box(t, *at, *size, *anchor), owner: Owner::Sym(i), inner: true });
            }
        }
        for pin in &ps.sym.pins {
            let v = pin.dir.v();
            let tip = (pin.at.0 as f64, pin.at.1 as f64);
            let inner = (tip.0 - v.0 as f64 * pin.len, tip.1 - v.1 as f64 * pin.len);
            leads.push(Lead { sym: i, pin: pin.pin, net: d.pin_net[ps.part][pin.pin], tip, inner });
            if pin.show_number && !pin.number.is_empty() {
                let mid = ((tip.0 + inner.0) / 2.0, (tip.1 + inner.1) / 2.0);
                let r = if pin.dir.horizontal() {
                    text_box(&pin.number, (mid.0, mid.1 - 0.12), NUM_SIZE, Anchor::Middle)
                } else {
                    text_box(&pin.number, (mid.0 + 0.15, mid.1 + NUM_SIZE / 2.0), NUM_SIZE, Anchor::Start)
                };
                texts.push(Text { what: format!("{} pin number {}", part.refdes, pin.number), r, owner: Owner::Sym(i), inner: true });
            }
        }
        let (ra, rn) = ps.ref_at;
        texts.push(Text { what: format!("{} reference", part.refdes), r: text_box(&part.refdes, ra, REF_SIZE, rn), owner: Owner::Sym(i), inner: false });
        let (va, vn) = ps.val_at;
        let val = part.label_value();
        if !val.is_empty() {
            texts.push(Text { what: format!("{} value {}", part.refdes, val), r: text_box(&val, va, VAL_SIZE, vn), owner: Owner::Sym(i), inner: false });
        }
    }
    // power symbols: glyph box and name
    let mut glyphs: Vec<(Rect, usize)> = Vec::new();
    for (k, p) in s.powers.iter().enumerate() {
        let at = (p.at.0 as f64, p.at.1 as f64);
        let v = p.dir.v();
        let reach = if p.ground { 1.24 } else { 0.8 };
        let half = if p.ground { 0.55 } else { 0.5 };
        let e = (at.0 + v.0 as f64 * reach, at.1 + v.1 as f64 * reach);
        let (px, py) = (v.1.abs() as f64 * half, v.0.abs() as f64 * half);
        // the stub starts at the pin tip; leave the first 0.1 unit out so it does not count as touching its own pin
        let s0 = (at.0 + v.0 as f64 * 0.1, at.1 + v.1 as f64 * 0.1);
        glyphs.push(((s0.0.min(e.0) - px, s0.1.min(e.1) - py, s0.0.max(e.0) + px, s0.1.max(e.1) + py), k));
        if let Some((name, t, size, anchor)) = power_text(d, p) {
            texts.push(Text { what: format!("power name {}", name), r: text_box(&name, t, size, anchor), owner: Owner::Power(k), inner: false });
        }
    }
    let mut segs: Vec<Seg> =
        s.wires.iter().map(|w| Seg { net: w.net, a: (w.a.0 as f64, w.a.1 as f64), b: (w.b.0 as f64, w.b.1 as f64), label: None }).collect();
    for (k, l) in s.labels.iter().enumerate() {
        texts.push(Text { what: format!("label {}", d.nets[l.net].name), r: label_rect(d, l), owner: Owner::Label(k), inner: false });
        let v = l.dir.v();
        let at = (l.at.0 as f64, l.at.1 as f64);
        segs.push(Seg { net: l.net, a: at, b: (at.0 + v.0 as f64 * l.stub, at.1 + v.1 as f64 * l.stub), label: Some(k) });
    }
    let mut out: Vec<(String, Vec<usize>)> = Vec::new();
    let eps = 0.02;
    // 1. text on text
    for i in 0..texts.len() {
        for j in i + 1..texts.len() {
            if hit(&grow(texts[i].r, -eps), &grow(texts[j].r, -eps)) {
                out.push((
                    format!("text overlap: {} / {}", texts[i].what, texts[j].what),
                    own(texts[i].owner).into_iter().chain(own(texts[j].owner)).collect(),
                ));
            }
        }
    }
    // 2. text on symbol bodies, leads, power glyphs and wires
    for t in &texts {
        let r = grow(t.r, -eps);
        for (b, i) in &bodies {
            if t.inner && t.owner == Owner::Sym(*i) {
                continue;
            }
            if hit(&r, &grow(*b, -0.05)) {
                out.push((
                    format!("text on symbol: {} / {}", t.what, d.parts[s.syms[*i].part].refdes),
                    own(t.owner).into_iter().chain([s.syms[*i].part]).collect(),
                ));
            }
        }
        for l in &leads {
            if t.inner && t.owner == Owner::Sym(l.sym) {
                continue;
            }
            if let Owner::Label(k) = t.owner {
                // a label flag sits at the tip of the pin it names
                if (s.labels[k].at.0 as f64, s.labels[k].at.1 as f64) == l.tip {
                    continue;
                }
            }
            if hit(&r, &seg_rect(l.tip, l.inner, 0.0)) {
                out.push((
                    format!("text on pin: {} / {}", t.what, d.pin_label(s.syms[l.sym].part, l.pin)),
                    own(t.owner).into_iter().chain([s.syms[l.sym].part]).collect(),
                ));
            }
        }
        for (g, k) in &glyphs {
            if t.owner == Owner::Power(*k) {
                continue;
            }
            if hit(&r, g) {
                out.push((
                    format!("text on power symbol: {} / {}", t.what, d.nets[s.powers[*k].net].name),
                    own(t.owner).into_iter().chain(own(Owner::Power(*k))).collect(),
                ));
            }
        }
        for sg in &segs {
            if let (Owner::Label(k), Some(k2)) = (t.owner, sg.label) {
                if k == k2 {
                    continue;
                }
            }
            if hit(&r, &seg_rect(sg.a, sg.b, 0.0)) {
                out.push((
                    format!("text on wire: {} / net {}", t.what, d.nets[sg.net].name),
                    own(t.owner).into_iter().chain(d.nets[sg.net].pins.iter().map(|x| x.0)).collect(),
                ));
            }
        }
    }
    // 3. wires through symbols, pins, power symbols and other nets' wires
    for sg in &segs {
        let r = seg_rect(sg.a, sg.b, 0.0);
        for (b, i) in &bodies {
            if hit(&r, &grow(*b, -0.05)) {
                out.push((format!("wire through symbol: net {} / {}", d.nets[sg.net].name, d.parts[s.syms[*i].part].refdes), vec![s.syms[*i].part]));
            }
        }
        for l in &leads {
            let lr = seg_rect(l.tip, l.inner, 0.0);
            let touches = r.0 <= lr.2 + 1e-9 && lr.0 <= r.2 + 1e-9 && r.1 <= lr.3 + 1e-9 && lr.1 <= r.3 + 1e-9;
            if !touches {
                continue;
            }
            // allowed: a wire of the pin's own net meets the lead only at its tip
            let ends_at_tip = l.net == Some(sg.net);
            let only_tip = {
                // the overlap is just the tip point
                let ix = (r.0.max(lr.0), r.2.min(lr.2));
                let iy = (r.1.max(lr.1), r.3.min(lr.3));
                (ix.1 - ix.0).abs() < 1e-9 && (iy.1 - iy.0).abs() < 1e-9 && (ix.0 - l.tip.0).abs() < 1e-9 && (iy.0 - l.tip.1).abs() < 1e-9
            };
            if ends_at_tip && only_tip {
                continue;
            }
            out.push((format!("wire over pin: net {} / {}", d.nets[sg.net].name, d.pin_label(s.syms[l.sym].part, l.pin)), vec![s.syms[l.sym].part]));
        }
        for (g, k) in &glyphs {
            if hit(&r, g) {
                out.push((format!("wire through power symbol: net {} / {}", d.nets[sg.net].name, d.nets[s.powers[*k].net].name), own(Owner::Power(*k))));
            }
        }
    }
    for i in 0..segs.len() {
        for j in i + 1..segs.len() {
            let (a, b) = (&segs[i], &segs[j]);
            if a.net == b.net {
                continue;
            }
            let ra = seg_rect(a.a, a.b, 0.0);
            let rb = seg_rect(b.a, b.b, 0.0);
            let ix = ra.2.min(rb.2) - ra.0.max(rb.0);
            let iy = ra.3.min(rb.3) - ra.1.max(rb.1);
            if ix < -1e-9 || iy < -1e-9 {
                continue;
            }
            let collinear = ix > 1e-9 || iy > 1e-9;
            // an end of one wire on the other wire looks like a connection
            let on = |p: (f64, f64), r: &Rect| p.0 >= r.0 - 1e-9 && p.0 <= r.2 + 1e-9 && p.1 >= r.1 - 1e-9 && p.1 <= r.3 + 1e-9;
            let tee = on(a.a, &rb) || on(a.b, &rb) || on(b.a, &ra) || on(b.b, &ra);
            if collinear || tee {
                out.push((format!("wires of different nets touch: {} / {}", d.nets[a.net].name, d.nets[b.net].name), Vec::new()));
            }
        }
    }
    // 4. power symbols on symbols, pins and each other
    for (gi, (g, k)) in glyphs.iter().enumerate() {
        for (b, i) in &bodies {
            if hit(g, &grow(*b, -0.05)) {
                out.push((
                    format!("power symbol on symbol: {} / {}", d.nets[s.powers[*k].net].name, d.parts[s.syms[*i].part].refdes),
                    own(Owner::Power(*k)).into_iter().chain([s.syms[*i].part]).collect(),
                ));
            }
        }
        for l in &leads {
            if l.tip == (s.powers[*k].at.0 as f64, s.powers[*k].at.1 as f64) {
                continue;
            }
            if hit(g, &seg_rect(l.tip, l.inner, 0.0)) {
                out.push((
                    format!("power symbol on pin: {} / {}", d.nets[s.powers[*k].net].name, d.pin_label(s.syms[l.sym].part, l.pin)),
                    own(Owner::Power(*k)).into_iter().chain([s.syms[l.sym].part]).collect(),
                ));
            }
        }
        for (g2, k2) in glyphs.iter().skip(gi + 1) {
            if hit(g, g2) {
                out.push((
                    format!("power symbols overlap: {} / {}", d.nets[s.powers[*k].net].name, d.nets[s.powers[*k2].net].name),
                    own(Owner::Power(*k)).into_iter().chain(own(Owner::Power(*k2))).collect(),
                ));
            }
        }
    }
    // 5. symbols on symbols, and pins of one symbol inside another
    for i in 0..bodies.len() {
        for j in i + 1..bodies.len() {
            if hit(&grow(bodies[i].0, -0.05), &grow(bodies[j].0, -0.05)) {
                out.push((
                    format!("symbols overlap: {} / {}", d.parts[s.syms[i].part].refdes, d.parts[s.syms[j].part].refdes),
                    vec![s.syms[i].part, s.syms[j].part],
                ));
            }
        }
    }
    for l in &leads {
        for (b, i) in &bodies {
            if *i != l.sym && hit(&seg_rect(l.tip, l.inner, 0.0), &grow(*b, -0.05)) {
                out.push((
                    format!("pin inside another symbol: {} / {}", d.pin_label(s.syms[l.sym].part, l.pin), d.parts[s.syms[*i].part].refdes),
                    vec![s.syms[l.sym].part, s.syms[*i].part],
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_example_draws_cleanly() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        let mut names: Vec<_> =
            std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().map(|x| x == "eda").unwrap_or(false)).collect();
        names.sort();
        let mut all = Vec::new();
        for p in names {
            let src = std::fs::read_to_string(&p).unwrap();
            let d = crate::elab::elaborate(&src).unwrap();
            let s = crate::schematic::build(&d);
            for f in super::check(&d, &s) {
                all.push(format!("{}: {}", p.file_name().unwrap().to_string_lossy(), f));
            }
        }
        assert!(all.is_empty(), "{} drawing problems:\n{}", all.len(), all.join("\n"));
    }
}
