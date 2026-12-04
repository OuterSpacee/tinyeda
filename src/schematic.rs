//! Automatic schematic: places symbols by signal flow, routes wires on a grid, uses power symbols
//! for supply nets and net labels where a wire would be long or impossible.

use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, VecDeque};

use crate::draw::{Canvas, Pt, Rgb};
use crate::font::{text_width, Anchor};
use crate::library::{Category, Sym};
use crate::model::Design;
use crate::symbols::{ground_glyph, supply_glyph, symbol_for, Dir, Symbol, G, NUM_SIZE};

pub const UNIT: f64 = 2.54;
pub(crate) const REF_SIZE: f64 = 0.55;
pub(crate) const VAL_SIZE: f64 = 0.48;
pub(crate) const LABEL_SIZE: f64 = 0.48;

#[derive(Clone, Debug)]
pub struct PlacedSym {
    pub part: usize,
    pub rot: u8,
    pub origin: (i32, i32),
    pub pins_right: bool,
    pub sym: Symbol,
    pub ref_at: (Pt, Anchor),
    pub val_at: (Pt, Anchor),
}

#[derive(Clone, Debug)]
pub struct Wire {
    pub a: (i32, i32),
    pub b: (i32, i32),
    pub net: usize,
}

#[derive(Clone, Debug)]
pub struct NetLabel {
    pub at: (i32, i32),
    pub dir: Dir,
    pub net: usize,
    /// length of the wire stub between the pin and the flag, in units
    pub stub: f64,
    /// other acceptable anchor points (used when the first one is crowded)
    pub alts: Vec<Tip>,
}

#[derive(Clone, Debug)]
pub struct PowerSym {
    pub at: (i32, i32),
    pub dir: Dir,
    pub net: usize,
    pub ground: bool,
    /// the part whose pin the symbol sits on
    pub part: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Schematic {
    pub syms: Vec<PlacedSym>,
    pub wires: Vec<Wire>,
    pub labels: Vec<NetLabel>,
    pub powers: Vec<PowerSym>,
    pub junctions: Vec<(i32, i32)>,
    /// nets drawn with labels instead of wires
    pub labeled_nets: Vec<usize>,
}

type Rect = (f64, f64, f64, f64);

fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

struct Placer<'a> {
    d: &'a Design,
    power: Vec<bool>,
    placed: BTreeMap<usize, PlacedSym>,
    rects: Vec<(Rect, usize)>,
    label_pins: BTreeSet<(usize, usize)>,
    /// pins on busy nets that may end up with a label: keep room for it
    reserve: BTreeSet<(usize, usize)>,
    /// support parts and the pin they belong next to
    anchor: Vec<Option<crate::roles::Anchor>>,
    /// positions a part may not take (an earlier attempt drew badly there)
    avoid: &'a BTreeMap<usize, BTreeSet<(i32, i32)>>,
    /// parts drawn as a matrix block (placed and wired together, never grown)
    in_block: BTreeSet<usize>,
}

impl<'a> Placer<'a> {
    fn sym_of(&self, p: usize, pins_right: bool) -> Symbol {
        symbol_for(&self.d.parts[p], pins_right, Some(&self.d.pin_net[p]))
    }

    /// Text anchor positions for reference and value, in units.
    fn texts(&self, p: usize, s: &Symbol) -> ((Pt, Anchor), (Pt, Anchor)) {
        let b = s.bbox;
        let cx = (b.0 + b.2) / 2.0;
        let cy = (b.1 + b.3) / 2.0;
        let part = &self.d.parts[p];
        match part.ty.sym {
            _ if s.two_pin => {
                let horizontal = s.pins.iter().take(2).all(|q| q.dir.horizontal());
                // a third pin (crystal case) leaves the body in the middle: keep texts beside it
                let third = s.pins.get(2).map(|q| q.dir);
                if horizontal && third == Some(Dir::D) {
                    (((cx, b.1 - 0.3), Anchor::Middle), ((cx + 0.3, b.3 + 0.1 + VAL_SIZE), Anchor::Start))
                } else if horizontal && third == Some(Dir::U) {
                    (((cx + 0.3, b.1 - 0.1), Anchor::Start), ((cx, b.3 + 0.3 + VAL_SIZE), Anchor::Middle))
                } else if horizontal {
                    (((cx, b.1 - 0.3), Anchor::Middle), ((cx, b.3 + 0.3 + VAL_SIZE), Anchor::Middle))
                } else {
                    (((b.2 + 0.35, cy - 0.12), Anchor::Start), ((b.2 + 0.35, cy + 0.12 + VAL_SIZE), Anchor::Start))
                }
            }
            Sym::Npn | Sym::Pnp | Sym::Nmos | Sym::Pmos => (((b.2 + 0.3, cy - 0.12), Anchor::Start), ((b.2 + 0.3, cy + 0.12 + VAL_SIZE), Anchor::Start)),
            // above and below the right half of the triangle, clear of the supply pins
            Sym::Opamp => (((cx + 0.8, b.1 - 0.35), Anchor::Start), ((cx + 0.8, b.3 + 0.35 + VAL_SIZE), Anchor::Start)),
            _ => {
                let below = if s.pins.iter().any(|q| q.dir == Dir::D) { 2.9 } else { 0.35 };
                (((b.0, b.1 - 0.35), Anchor::Start), ((b.0, b.3 + below + VAL_SIZE), Anchor::Start))
            }
        }
    }

    /// Occupied area of a placed symbol, as a few rectangles: body, each pin with the room in front
    /// of it (power symbol, label or wire escape), and the texts.
    fn area(&self, p: usize, s: &Symbol, texts: &((Pt, Anchor), (Pt, Anchor))) -> Vec<Rect> {
        // a channel around the body stays free for wires
        let mut out = vec![(s.bbox.0 - 0.9, s.bbox.1 - 0.9, s.bbox.2 + 0.9, s.bbox.3 + 0.9)];
        for pin in &s.pins {
            let (x, y) = (pin.at.0 as f64, pin.at.1 as f64);
            let mut ext = (x, y);
            let mut half = 0.5;
            let v = pin.dir.v();
            if let Some(n) = self.d.pin_net[p][pin.pin] {
                if self.power[n] {
                    half = if pin.dir.horizontal() { 0.8 } else { (text_width(&self.d.nets[n].name, LABEL_SIZE) / 2.0 + 0.15).max(0.8) };
                    let mut len = if self.d.nets[n].ground {
                        1.9
                    } else {
                        1.6 + text_width(&self.d.nets[n].name, LABEL_SIZE) * if pin.dir.horizontal() { 1.0 } else { 0.0 }
                    };
                    // power symbols on neighbouring pins are staggered (see `stagger_powers`)
                    if pin.dir.horizontal()
                        && s.pins.iter().any(|q| {
                            q.dir == pin.dir
                                && q.at.0 == pin.at.0
                                && (q.at.1 - pin.at.1).abs() == 1
                                && self.d.pin_net[p][q.pin].map(|m| self.power[m]).unwrap_or(false)
                        })
                    {
                        len += 2.0 + if self.d.nets[n].ground { 0.0 } else { 0.4 };
                    }
                    ext = (x + v.0 as f64 * len, y + v.1 as f64 * len);
                } else if self.label_pins.contains(&(p, pin.pin)) || self.reserve.contains(&(p, pin.pin)) {
                    let len = label_len(&self.d.nets[n].name);
                    ext = (x + v.0 as f64 * len, y + v.1 as f64 * len);
                    half = 0.6;
                } else {
                    // keep room in front of signal pins for the wire to leave
                    ext = (x + v.0 as f64 * 2.0, y + v.1 as f64 * 2.0);
                    half = 0.6;
                }
            }
            out.push((x.min(ext.0) - half, y.min(ext.1) - half, x.max(ext.0) + half, y.max(ext.1) + half));
        }
        let part = &self.d.parts[p];
        for (i, ((x, y), a)) in [texts.0, texts.1].iter().enumerate() {
            let t = if i == 0 { part.refdes.clone() } else { part.label_value() };
            let size = if i == 0 { REF_SIZE } else { VAL_SIZE };
            let w = text_width(&t, size);
            let x0 = match a {
                Anchor::Start => *x,
                Anchor::Middle => x - w / 2.0,
                Anchor::End => x - w,
            };
            out.push((x0 - 0.1, y - size - 0.1, x0 + w + 0.1, y + 0.25));
        }
        out
    }

    fn avoided(&self, p: usize, origin: (i32, i32)) -> bool {
        self.avoid.get(&p).map(|v| v.contains(&origin)).unwrap_or(false)
    }

    fn free(&self, rs: &[Rect]) -> bool {
        !rs.iter().any(|r| self.rects.iter().any(|(q, _)| overlaps(r, q)))
    }

    /// Try to place; returns false if it collides.
    fn try_place(&mut self, p: usize, rot: u8, origin: (i32, i32), pins_right: bool) -> bool {
        if self.avoided(p, origin) {
            return false;
        }
        let base = self.sym_of(p, pins_right);
        let s = base.place(rot, origin);
        let t = self.texts(p, &s);
        let r = self.area(p, &s, &t);
        if !self.free(&r) {
            return false;
        }
        // keep pin tips of the new part off other parts' wires-in-waiting: tips must not land on another tip
        for pin in &s.pins {
            for other in self.placed.values() {
                if other.sym.pins.iter().any(|q| q.at == pin.at) {
                    return false;
                }
            }
        }
        self.rects.extend(r.into_iter().map(|x| (x, p)));
        self.placed.insert(p, PlacedSym { part: p, rot, origin, pins_right, sym: s, ref_at: t.0, val_at: t.1 });
        true
    }

    fn extent(&self) -> Rect {
        let mut r = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for (q, _) in &self.rects {
            r.0 = r.0.min(q.0);
            r.1 = r.1.min(q.1);
            r.2 = r.2.max(q.2);
            r.3 = r.3.max(q.3);
        }
        if r.0 > r.2 {
            (0.0, 0.0, 0.0, 0.0)
        } else {
            r
        }
    }

    /// Spiral search for a free spot near `target`.
    fn place_near(&mut self, p: usize, rot: u8, target: (i32, i32), pins_right: bool) {
        for ring in 0..80i32 {
            let mut cands = Vec::new();
            for dx in -ring..=ring {
                for dy in -ring..=ring {
                    if dx.abs().max(dy.abs()) != ring {
                        continue;
                    }
                    cands.push((dx.abs() + dy.abs(), dy.abs(), dx, dy));
                }
            }
            cands.sort();
            for (_, _, dx, dy) in cands {
                if self.try_place(p, rot, (target.0 + dx, target.1 + dy), pins_right) {
                    return;
                }
            }
        }
        // give up on tidiness: far below everything
        let e = self.extent();
        let y = e.3.ceil() as i32 + 6;
        let mut x = e.0.floor() as i32;
        while !self.try_place(p, rot, (x, y), pins_right) {
            x += 4;
        }
    }

    fn two_pin_nets(&self, p: usize) -> (usize, usize, Option<usize>, Option<usize>) {
        let part = &self.d.parts[p];
        let (ln, rn) = part.ty.chain.unwrap_or(("1", "2"));
        let li = part.pin_index(ln).unwrap_or(0);
        let ri = part.pin_index(rn).unwrap_or(1);
        (li, ri, self.d.pin_net[p][li], self.d.pin_net[p][ri])
    }

    fn grow(&mut self, start: usize, is_two: &[bool]) {
        let mut queue: VecDeque<((i32, i32), Dir, usize)> = VecDeque::new();
        let push_pins = |pl: &PlacedSym, d: &Design, power: &[bool], q: &mut VecDeque<((i32, i32), Dir, usize)>, skip: Option<usize>| {
            for pin in &pl.sym.pins {
                if Some(pin.pin) == skip {
                    continue;
                }
                if let Some(n) = d.pin_net[pl.part][pin.pin] {
                    if !power[n] {
                        q.push_back((pin.at, pin.dir, n));
                    }
                }
            }
        };
        let pl = self.placed[&start].clone();
        push_pins(&pl, self.d, &self.power, &mut queue, None);
        while let Some((tip, dir, net)) = queue.pop_front() {
            // candidate two-pin parts on this net
            // parts that belong to another, not yet placed symbol wait for it
            let waits = |p: usize| match &self.anchor[p] {
                Some(a) => a.host != start && !is_two[a.host] && !self.placed.contains_key(&a.host),
                None => false,
            };
            let mut cands: Vec<usize> = self.d.nets[net]
                .pins
                .iter()
                .map(|&(p, _)| p)
                .filter(|&p| is_two[p] && !self.placed.contains_key(&p) && !waits(p) && !self.in_block.contains(&p))
                .collect();
            cands.sort();
            cands.dedup();
            // shunts (other side on a power net) first, then series parts
            let mut shunts = Vec::new();
            let mut series = Vec::new();
            for p in cands {
                let (_, _, ln, rn) = self.two_pin_nets(p);
                let other = if ln == Some(net) { rn } else { ln };
                if ln == Some(net) && rn == Some(net) {
                    continue;
                }
                match other {
                    Some(o) if self.power[o] => shunts.push((p, o)),
                    _ => series.push((p, other)),
                }
            }
            let v = dir.v();
            let center = (tip.0 + v.0 * 4, tip.1 + v.1 * 4);
            for (p, _) in shunts {
                self.best_spot(p, &[0, 1, 2, 3], center, 9, false);
            }
            for (p, other) in series {
                let (li, ri, ln, _) = self.two_pin_nets(p);
                let netpin_left = ln == Some(net);
                self.best_spot(p, &[0, 1, 2, 3], center, 9, false);
                if let (Some(o), Some(pl)) = (other, self.placed.get(&p)) {
                    let far = if netpin_left { ri } else { li };
                    if let Some(fp) = pl.sym.pins.iter().find(|q| q.pin == far) {
                        if !self.power[o] {
                            queue.push_back((fp.at, fp.dir, o));
                        }
                    }
                }
            }
        }
    }

    /// Wiring-aware score of a candidate placement (lower is better).
    fn score(&self, p: usize, s: &Symbol) -> f64 {
        let mut sc = 0.0;
        // support parts stay close to the pin they serve
        if let Some(a) = &self.anchor[p] {
            if let (Some(h), Some(own)) = (self.placed.get(&a.host), s.pins.iter().find(|q| q.pin == a.own_pin)) {
                if let Some(hp) = h.sym.pins.iter().find(|q| q.pin == a.host_pin) {
                    let dist = ((own.at.0 - hp.at.0).abs() + (own.at.1 - hp.at.1).abs()) as f64;
                    sc += dist * if a.role.strong() { 0.6 } else { 0.3 };
                }
            }
        }
        for pin in &s.pins {
            let n = match self.d.pin_net[p][pin.pin] {
                Some(n) => n,
                None => continue,
            };
            if self.label_pins.contains(&(p, pin.pin)) {
                continue;
            }
            if self.power[n] {
                let natural = if self.d.nets[n].ground { Dir::D } else { Dir::U };
                if pin.dir != natural {
                    let two = self.d.parts[p].pins.len() <= 3 && s.two_pin;
                    sc += match (pin.dir == natural.opposite(), two) {
                        (true, true) => 14.0,
                        (false, true) => 10.0,
                        (true, false) => 6.0,
                        (false, false) => 3.0,
                    };
                }
                continue;
            }
            let v = pin.dir.v();
            let esc = (pin.at.0 + v.0, pin.at.1 + v.1);
            let mut best = f64::MAX;
            for other in self.placed.values() {
                for q in &other.sym.pins {
                    if self.d.pin_net[other.part][q.pin] != Some(n) || self.label_pins.contains(&(other.part, q.pin)) {
                        continue;
                    }
                    let qv = q.dir.v();
                    let qe = (q.at.0 + qv.0, q.at.1 + qv.1);
                    let mut dist = ((esc.0 - qe.0).abs() + (esc.1 - qe.1).abs()) as f64;
                    if pin.at.0 != q.at.0 && pin.at.1 != q.at.1 {
                        dist += 2.0;
                    }
                    // pins should face each other
                    let (tx, ty) = (q.at.0 - pin.at.0, q.at.1 - pin.at.1);
                    if v.0 * tx + v.1 * ty < 0 {
                        dist += 4.0;
                    }
                    if qv.0 * -tx + qv.1 * -ty < 0 {
                        dist += 4.0;
                    }
                    best = best.min(dist);
                }
            }
            if best < f64::MAX {
                sc += best;
            }
        }
        sc
    }

    /// Place the supply capacitors of a just-placed part next to the pins they serve.
    fn place_support(&mut self, host: usize) {
        let mut caps: Vec<(crate::roles::Role, usize)> = self
            .anchor
            .iter()
            .flatten()
            .filter(|a| {
                a.host == host && matches!(a.role, crate::roles::Role::Decoupling | crate::roles::Role::RegulatorCap) && !self.placed.contains_key(&a.part)
            })
            .map(|a| (a.role, a.part))
            .collect();
        caps.sort();
        for (_, k) in caps {
            let a = self.anchor[k].clone().unwrap();
            let tip = match self.placed[&host].sym.pins.iter().find(|q| q.pin == a.host_pin) {
                Some(q) => q.at,
                None => continue,
            };
            let rot = self.upright(k);
            self.best_spot(k, &[rot], tip, 8, false);
        }
        // a crystal goes in front of its pins, drawn level, with each load capacitor hanging from
        // the crystal pin it loads
        let crystals: Vec<crate::roles::Anchor> = self
            .anchor
            .iter()
            .flatten()
            .filter(|a| a.host == host && a.role == crate::roles::Role::Crystal && !self.placed.contains_key(&a.part))
            .cloned()
            .collect();
        for a in crystals {
            let hp = match self.placed[&host].sym.pins.iter().find(|q| q.pin == a.host_pin) {
                Some(q) => q.clone(),
                None => continue,
            };
            let v = hp.dir.v();
            let center = (hp.at.0 + v.0 * 6, hp.at.1 + v.1 * 6 + if hp.dir.horizontal() { 3 } else { 0 });
            let rot = if hp.dir.horizontal() { 0 } else { 1 };
            self.best_spot(a.part, &[rot, (rot + 2) % 4], center, 6, false);
            let y = match self.placed.get(&a.part) {
                Some(y) => y.clone(),
                None => continue,
            };
            for k in 0..self.anchor.len() {
                let la = match &self.anchor[k] {
                    Some(la) if la.role == crate::roles::Role::CrystalLoad && !self.placed.contains_key(&k) => la.clone(),
                    _ => continue,
                };
                let net = self.d.pin_net[k][la.own_pin];
                let tip = match y.sym.pins.iter().find(|q| self.d.pin_net[a.part][q.pin] == net && net.is_some()) {
                    Some(q) => q.at,
                    None => continue,
                };
                let rot = self.upright(k);
                // straight below the crystal pin, one unit of wire between them
                let below = (tip.0, tip.1 + 3);
                if !self.try_place(k, rot, below, false) {
                    self.best_spot(k, &[rot], below, 5, false);
                }
            }
        }
    }

    /// Rotation that draws a two-pin part vertically with its higher-voltage side up.
    fn upright(&self, p: usize) -> u8 {
        let (_, _, ln, rn) = self.two_pin_nets(p);
        let left_up = match (ln, rn) {
            (Some(a), Some(b)) => !(self.d.nets[a].ground && !self.d.nets[b].ground),
            (None, Some(_)) => false,
            _ => true,
        };
        if left_up {
            3
        } else {
            1
        }
    }

    /// Choose the best free rotation and position within `radius` of `center`.
    fn best_spot(&mut self, p: usize, rots: &[u8], center: (i32, i32), radius: i32, pins_right: bool) {
        let mut best: Option<(i64, u8, i32, i32)> = None;
        for &rot in rots {
            let base = self.sym_of(p, pins_right);
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    let origin = (center.0 + dx, center.1 + dy);
                    if self.avoided(p, origin) {
                        continue;
                    }
                    let s = base.place(rot, origin);
                    let t = self.texts(p, &s);
                    let r = self.area(p, &s, &t);
                    if !self.free(&r) {
                        continue;
                    }
                    if s.pins.iter().any(|pin| self.placed.values().any(|o| o.sym.pins.iter().any(|q| q.at == pin.at))) {
                        continue;
                    }
                    let sc = self.score(p, &s) + 0.25 * (dx.abs() + dy.abs()) as f64;
                    let key = ((sc * 100.0).round() as i64, rot, dy, dx);
                    if best.map(|b| key < b).unwrap_or(true) {
                        best = Some(key);
                    }
                }
            }
        }
        match best {
            Some((_, rot, dy, dx)) => {
                let ok = self.try_place(p, rot, (center.0 + dx, center.1 + dy), pins_right);
                debug_assert!(ok);
            }
            None => self.place_near(p, rots[0], center, pins_right),
        }
    }
}

/// Lay out and route a schematic for the design. The drawing is checked (`schcheck`); parts
/// involved in a problem are moved and the layout is tried again, keeping the best attempt.
pub fn build(d: &Design) -> Schematic {
    let mut avoid: BTreeMap<usize, BTreeSet<(i32, i32)>> = BTreeMap::new();
    let mut best: Option<(usize, Schematic)> = None;
    for _ in 0..24 {
        let s = build_with(d, &avoid);
        let found = crate::schcheck::findings(d, &s);
        if best.as_ref().map(|b| found.len() < b.0).unwrap_or(true) {
            best = Some((found.len(), s.clone()));
        }
        if found.is_empty() {
            break;
        }
        // move the smaller parts involved: two-pin parts first, else every part named
        let mut movers: BTreeSet<usize> = BTreeSet::new();
        for (_, parts) in &found {
            let small: Vec<usize> = parts.iter().cloned().filter(|&p| symbol_for(&d.parts[p], true, None).two_pin).collect();
            movers.extend(if small.is_empty() { parts.clone() } else { small });
        }
        let mut changed = false;
        for ps in &s.syms {
            if movers.contains(&ps.part) {
                changed |= avoid.entry(ps.part).or_default().insert(ps.origin);
            }
        }
        if !changed {
            break;
        }
    }
    best.map(|b| b.1).unwrap_or_default()
}

fn build_with(d: &Design, avoid: &BTreeMap<usize, BTreeSet<(i32, i32)>>) -> Schematic {
    let power: Vec<bool> = (0..d.nets.len()).map(|n| d.is_power_net(n)).collect();
    let label_pins = label_pins(d, &power);
    let parts: Vec<usize> = (0..d.parts.len()).filter(|&p| d.parts[p].ty.cat != Category::Mechanical).collect();
    let is_two: Vec<bool> = (0..d.parts.len()).map(|p| symbol_for(&d.parts[p], true, None).two_pin).collect();
    let mains: Vec<usize> = parts.iter().cloned().filter(|&p| !is_two[p]).collect();
    let mut reserve = BTreeSet::new();
    for (n, net) in d.nets.iter().enumerate() {
        if !power[n] && net.pins.iter().filter(|&&(q, _)| is_two[q]).count() >= 4 {
            reserve.extend(net.pins.iter().cloned());
        }
    }
    let anchor = crate::roles::anchors(d);
    let mut pl = Placer {
        d,
        power: power.clone(),
        placed: BTreeMap::new(),
        rects: Vec::new(),
        label_pins: label_pins.clone(),
        reserve,
        anchor,
        avoid,
        in_block: BTreeSet::new(),
    };
    let matrix = find_matrix(d, &is_two, &power);
    if let Some(m) = &matrix {
        pl.in_block = m.cells.values().cloned().collect();
    }

    // super-nets: signal nets joined through series two-pin parts
    let mut sn: Vec<usize> = (0..d.nets.len()).collect();
    fn find(sn: &mut [usize], x: usize) -> usize {
        let mut x = x;
        while sn[x] != x {
            sn[x] = sn[sn[x]];
            x = sn[x];
        }
        x
    }
    for &p in &parts {
        if !is_two[p] {
            continue;
        }
        let nets: Vec<usize> = d.pin_net[p].iter().flatten().cloned().filter(|&n| !power[n]).collect();
        if nets.len() == 2 {
            let (a, b) = (find(&mut sn, nets[0]), find(&mut sn, nets[1]));
            if a != b {
                sn[a.max(b)] = a.min(b);
            }
        }
    }
    let main_nets: Vec<BTreeSet<usize>> =
        d.parts.iter().enumerate().map(|(p, _)| d.pin_net[p].iter().flatten().cloned().filter(|&n| !power[n]).map(|n| find(&mut sn, n)).collect()).collect();
    // order mains: power-only connectors, then BFS by signal adjacency starting at connectors
    let power_only = |p: usize| main_nets[p].is_empty();
    // power-only connectors (supply inputs) start the drawing on the left
    let mut order: Vec<usize> = mains.iter().cloned().filter(|&m| power_only(m) && d.parts[m].ty.cat == Category::Connector).collect();
    let mut seeds: Vec<usize> = mains.iter().cloned().filter(|&m| !order.contains(&m)).collect();
    // the drawing starts at an input connector; every later group starts at its biggest part
    // a connector drawn only with labels (a header full of I/O) can go anywhere: it does not lead
    let labeled_only = |m: usize| (0..d.parts[m].pins.len()).all(|k| label_pins.contains(&(m, k)) || d.pin_net[m][k].map(|n| power[n]).unwrap_or(true));
    seeds.sort_by_key(|&m| {
        let c = d.parts[m].ty.cat;
        (if c == Category::Connector && !labeled_only(m) { 0 } else { 1 }, std::cmp::Reverse(d.parts[m].pins.len()), m)
    });
    if seeds.len() > 1 {
        let rest = seeds.split_off(1);
        let mut rest = rest;
        rest.sort_by_key(|&m| (d.parts[m].ty.cat == Category::Connector, std::cmp::Reverse(d.parts[m].pins.len()), m));
        seeds.extend(rest);
    }
    for s in seeds {
        if order.contains(&s) {
            continue;
        }
        let mut q = VecDeque::from([s]);
        order.push(s);
        while let Some(m) = q.pop_front() {
            for &o in &mains {
                if !order.contains(&o) && !main_nets[m].is_disjoint(&main_nets[o]) {
                    order.push(o);
                    q.push_back(o);
                }
            }
        }
    }
    // a regulator follows the part that feeds it (usually the input connector)
    let regulators: Vec<usize> = order
        .iter()
        .cloned()
        .filter(|&m| power_only(m) && d.parts[m].ty.cat == Category::Ic && d.parts[m].pins.iter().any(|x| x.kind == crate::library::PinKind::PwrOut))
        .collect();
    for r in regulators {
        let inputs: Vec<usize> = (0..d.parts[r].pins.len())
            .filter(|&k| d.parts[r].pins[k].kind == crate::library::PinKind::PwrIn)
            .filter_map(|k| d.pin_net[r][k])
            .filter(|&n| !d.nets[n].ground)
            .collect();
        let feeder = order
            .iter()
            .cloned()
            .filter(|&m| m != r && d.pin_net[m].iter().flatten().any(|n| inputs.contains(n)))
            .min_by_key(|&m| (d.parts[m].ty.cat != Category::Connector, order.iter().position(|&x| x == m)));
        if let Some(f) = feeder {
            order.retain(|&x| x != r);
            let at = order.iter().position(|&x| x == f).unwrap() + 1;
            order.insert(at, r);
        }
    }

    let mut row_y = 0;
    let mut row_start_x = 0.0;
    for (i, &m) in order.iter().enumerate() {
        let part = &d.parts[m];
        let is_conn = part.ty.cat == Category::Connector;
        let pins_right = !is_conn || i == 0 || power_only(m) || pl.placed.is_empty();
        let s0 = symbol_for(part, pins_right, Some(&d.pin_net[m]));
        if pl.placed.is_empty() {
            if !pl.try_place(m, 0, (0, row_y), pins_right) {
                pl.place_near(m, 0, (0, row_y), pins_right);
            }
        } else {
            // align with an already placed pin on a shared signal net
            let mut target_y = row_y;
            'find: for pin in &s0.pins {
                if let Some(n) = d.pin_net[m][pin.pin] {
                    if power[n] {
                        continue;
                    }
                    for other in pl.placed.values() {
                        for q in &other.sym.pins {
                            if d.pin_net[other.part][q.pin] == Some(n) {
                                target_y = q.at.1 - pin.at.1;
                                break 'find;
                            }
                        }
                    }
                }
            }
            let e = pl.extent();
            if e.2 - row_start_x > 70.0 {
                row_y = e.3.ceil() as i32 + 8;
                row_start_x = e.0;
                target_y = row_y;
            }
            let left = -s0.bbox.0 + 3.0;
            let x = if (e.2 - row_start_x) > 70.0 { e.0 as i32 } else { (e.2 + left).ceil() as i32 + 2 };
            pl.best_spot(m, &[0], (x + 4, target_y), 8, pins_right);
        }
        pl.place_support(m);
        pl.grow(m, &is_two);
    }
    let pre = match &matrix {
        Some(mx) => layout_matrix(&mut pl, mx),
        None => Pre::default(),
    };
    // remaining two-pin parts: decoupling caps, sources, isolated chains
    let rest: Vec<usize> = parts.iter().cloned().filter(|p| !pl.placed.contains_key(p)).collect();
    for p in rest {
        if pl.placed.contains_key(&p) {
            continue;
        }
        let (_, _, ln, rn) = pl.two_pin_nets(p);
        // vertical orientation: higher-voltage side up
        let rot = pl.upright(p);
        // next to a placed pin on the same non-ground net: an IC pin first, then any other
        let mut target = None;
        for pass in 0..2 {
            for n in [ln, rn].iter().flatten() {
                if d.nets[*n].ground {
                    continue;
                }
                for &(q, k) in &d.nets[*n].pins {
                    if let Some(ps) = pl.placed.get(&q) {
                        if pass == 0 && (is_two[q] || d.parts[q].ty.cat == Category::Connector) {
                            continue;
                        }
                        if let Some(sp) = ps.sym.pins.iter().find(|x| x.pin == k) {
                            target = Some(sp.at);
                            break;
                        }
                    }
                }
                if target.is_some() {
                    break;
                }
            }
            if target.is_some() {
                break;
            }
        }
        let t = target.unwrap_or_else(|| {
            let e = pl.extent();
            if pl.placed.is_empty() {
                (0, 0)
            } else {
                (e.2.ceil() as i32 + 4, ((e.1 + e.3) / 2.0) as i32)
            }
        });
        let signal_side = [ln, rn].iter().flatten().any(|&n| !power[n]);
        if signal_side {
            // an isolated chain: seed it and grow from it
            pl.best_spot(p, &[0, 1, 2, 3], t, 8, false);
            pl.grow(p, &is_two);
        } else {
            pl.best_spot(p, &[rot], t, 12, false);
        }
    }

    let syms: Vec<PlacedSym> = pl.placed.into_values().collect();
    route(d, &power, syms, &label_pins, &pre)
}

/// Two-terminal parts that form a row x column matrix (LED matrices, key matrices): every part
/// joins one row net to one column net.
struct Matrix {
    rows: Vec<usize>,
    cols: Vec<usize>,
    /// (row index, column index) -> part
    cells: BTreeMap<(usize, usize), usize>,
}

fn find_matrix(d: &Design, is_two: &[bool], power: &[bool]) -> Option<Matrix> {
    let mut groups: BTreeMap<&str, Vec<(usize, usize, usize)>> = BTreeMap::new();
    for (p, &two) in is_two.iter().enumerate() {
        if !two || d.parts[p].pins.len() != 2 {
            continue;
        }
        let (ln, rn) = d.parts[p].ty.chain.unwrap_or(("1", "2"));
        let (li, ri) = (d.parts[p].pin_index(ln).unwrap_or(0), d.parts[p].pin_index(rn).unwrap_or(1));
        if let (Some(a), Some(b)) = (d.pin_net[p][li], d.pin_net[p][ri]) {
            if !power[a] && !power[b] && a != b {
                groups.entry(d.parts[p].ty.name).or_default().push((p, a, b));
            }
        }
    }
    let mut best: Option<Matrix> = None;
    for (_, v) in groups {
        let mut rows: Vec<usize> = v.iter().map(|x| x.1).collect();
        let mut cols: Vec<usize> = v.iter().map(|x| x.2).collect();
        rows.sort_by_key(|&n| d.nets[n].name.clone());
        rows.dedup();
        cols.sort_by_key(|&n| d.nets[n].name.clone());
        cols.dedup();
        if v.len() < 4 || rows.len() < 2 || cols.len() < 2 || rows.iter().any(|r| cols.contains(r)) {
            continue;
        }
        let mut cells = BTreeMap::new();
        let mut ok = true;
        for &(p, a, b) in &v {
            let key = (rows.iter().position(|&x| x == a).unwrap(), cols.iter().position(|&x| x == b).unwrap());
            ok &= cells.insert(key, p).is_none();
        }
        // a real matrix: most cells are filled
        if ok && cells.len() * 2 >= rows.len() * cols.len() && best.as_ref().map(|m| cells.len() > m.cells.len()).unwrap_or(true) {
            best = Some(Matrix { rows, cols, cells });
        }
    }
    best
}

/// Wires and labels drawn by the layout itself (a matrix block), and the pins they already serve.
#[derive(Default)]
struct Pre {
    wires: Vec<Wire>,
    labels: Vec<NetLabel>,
    pins: BTreeSet<(usize, usize)>,
}

/// Draw a matrix as a grid to the right of everything: row nets run as horizontal lines, column
/// nets as vertical lines, each part hangs between its row line and its column line.
fn layout_matrix(pl: &mut Placer, mx: &Matrix) -> Pre {
    let d = pl.d;
    let e = pl.extent();
    let label_w = mx.rows.iter().map(|&n| label_len(&d.nets[n].name)).fold(0.0, f64::max);
    let bx = if pl.placed.is_empty() { 0 } else { (e.2 + 3.0 + label_w).ceil() as i32 };
    let by = if pl.placed.is_empty() { 0 } else { e.1.floor() as i32 + 1 };
    let (cp, rp) = (7, 5);
    let col_x = |j: usize| bx + cp * j as i32 + 6;
    let row_y = |i: usize| by + rp * i as i32;
    let bottom = row_y(mx.rows.len() - 1) + 5;
    let mut pre = Pre::default();
    for (&(i, j), &p) in &mx.cells {
        let origin = (col_x(j) - 3, row_y(i) + 3);
        let s = pl.sym_of(p, false).place(0, origin);
        let t = pl.texts(p, &s);
        for pin in &s.pins {
            pre.pins.insert((p, pin.pin));
        }
        let (li, ri, _, _) = pl.two_pin_nets(p);
        let (rn, cn) = (mx.rows[i], mx.cols[j]);
        let a = s.pins.iter().find(|q| q.pin == li).map(|q| q.at).unwrap_or((origin.0 - 2, origin.1));
        let k = s.pins.iter().find(|q| q.pin == ri).map(|q| q.at).unwrap_or((origin.0 + 2, origin.1));
        pre.wires.push(Wire { a: (a.0, row_y(i)), b: a, net: rn });
        pre.wires.push(Wire { a: k, b: (col_x(j), k.1), net: cn });
        pl.placed.insert(p, PlacedSym { part: p, rot: 0, origin, pins_right: false, sym: s, ref_at: t.0, val_at: t.1 });
    }
    for (i, &rn) in mx.rows.iter().enumerate() {
        let last = mx.cells.keys().filter(|c| c.0 == i).map(|c| col_x(c.1) - 5).max().unwrap_or(bx);
        pre.wires.push(Wire { a: (bx, row_y(i)), b: (last, row_y(i)), net: rn });
        pre.labels.push(NetLabel { at: (bx, row_y(i)), dir: Dir::L, net: rn, stub: 0.6, alts: Vec::new() });
    }
    for (j, &cn) in mx.cols.iter().enumerate() {
        let first = mx.cells.keys().filter(|c| c.1 == j).map(|c| row_y(c.0) + 3).min().unwrap_or(by);
        pre.wires.push(Wire { a: (col_x(j), first), b: (col_x(j), bottom), net: cn });
        pre.labels.push(NetLabel { at: (col_x(j), bottom), dir: Dir::D, net: cn, stub: 0.6, alts: Vec::new() });
    }
    // the whole block is taken
    let x1 = col_x(mx.cols.len() - 1) as f64 + 1.0;
    let lab = mx.cols.iter().map(|&n| label_len(&d.nets[n].name)).fold(0.0, f64::max);
    pl.rects.push(((bx as f64 - label_w - 1.0, by as f64 - 1.0, x1, bottom as f64 + lab + 1.0), usize::MAX));
    pre
}

// ------------------------------------------------------------------ routing

#[derive(Clone, Copy)]
struct Cell {
    block: bool,
    soft: u8,
    h: i32,
    v: i32,
    tip_net: i32,
    tip_dir: Option<Dir>,
}

struct Grid {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    c: Vec<Cell>,
}

impl Grid {
    fn idx(&self, p: (i32, i32)) -> Option<usize> {
        let (x, y) = (p.0 - self.x0, p.1 - self.y0);
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            None
        } else {
            Some((y * self.w + x) as usize)
        }
    }
}

fn step(p: (i32, i32), d: Dir) -> (i32, i32) {
    let v = d.v();
    (p.0 + v.0, p.1 + v.1)
}

const DIRS: [Dir; 4] = [Dir::R, Dir::L, Dir::D, Dir::U];

/// Pins drawn with a net label instead of a wire: signal pins of big connectors (4+ pins), and the
/// lone remaining pin of such a net.
fn label_pins(d: &Design, power: &[bool]) -> BTreeSet<(usize, usize)> {
    let mut out = BTreeSet::new();
    for (n, net) in d.nets.iter().enumerate() {
        if power[n] {
            continue;
        }
        let conn: Vec<(usize, usize)> = net
            .pins
            .iter()
            .cloned()
            .filter(|&(p, _)| {
                let part = &d.parts[p];
                matches!(part.ty.name, "Header" | "Terminal") && part.pins.len() >= 4
            })
            .collect();
        if conn.is_empty() {
            continue;
        }
        let rest: Vec<(usize, usize)> = net.pins.iter().cloned().filter(|x| !conn.contains(x)).collect();
        out.extend(conn);
        if rest.len() == 1 {
            out.insert(rest[0]);
        }
    }
    out
}

fn label_len(name: &str) -> f64 {
    text_width(name, LABEL_SIZE) + 1.2
}

fn route(d: &Design, power: &[bool], syms: Vec<PlacedSym>, label_pins: &BTreeSet<(usize, usize)>, pre: &Pre) -> Schematic {
    let mut sch = Schematic { syms, ..Default::default() };
    // power symbols
    for s in &sch.syms {
        for pin in &s.sym.pins {
            if let Some(n) = d.pin_net[s.part][pin.pin] {
                if power[n] {
                    sch.powers.push(PowerSym { at: pin.at, dir: pin.dir, net: n, ground: d.nets[n].ground, part: s.part });
                }
            }
        }
    }
    let stubs = stagger_powers(&mut sch.powers);
    // grid bounds
    let mut b = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for s in &sch.syms {
        b.0 = b.0.min(s.sym.bbox.0.floor() as i32);
        b.1 = b.1.min(s.sym.bbox.1.floor() as i32);
        b.2 = b.2.max(s.sym.bbox.2.ceil() as i32);
        b.3 = b.3.max(s.sym.bbox.3.ceil() as i32);
        for p in &s.sym.pins {
            b.0 = b.0.min(p.at.0);
            b.1 = b.1.min(p.at.1);
            b.2 = b.2.max(p.at.0);
            b.3 = b.3.max(p.at.1);
        }
    }
    if b.0 > b.2 {
        return sch;
    }
    let m = 6;
    let mut g = Grid { x0: b.0 - m, y0: b.1 - m, w: b.2 - b.0 + 2 * m + 1, h: b.3 - b.1 + 2 * m + 1, c: Vec::new() };
    g.c = vec![Cell { block: false, soft: 0, h: -1, v: -1, tip_net: -1, tip_dir: None }; (g.w * g.h) as usize];
    for s in &sch.syms {
        let bb = s.sym.bbox;
        for y in (bb.1 - 0.01).ceil() as i32..=(bb.3 + 0.01).floor() as i32 {
            for x in (bb.0 - 0.01).ceil() as i32..=(bb.2 + 0.01).floor() as i32 {
                if let Some(i) = g.idx((x, y)) {
                    g.c[i].block = true;
                }
            }
        }
        // keep wires a little away from text
        for ((tx, ty), a) in [s.ref_at, s.val_at] {
            let t = if (tx, ty) == s.ref_at.0 { d.parts[s.part].refdes.clone() } else { d.parts[s.part].label_value() };
            let w = text_width(&t, REF_SIZE);
            let x0 = match a {
                Anchor::Start => tx,
                Anchor::Middle => tx - w / 2.0,
                Anchor::End => tx - w,
            };
            for y in (ty - REF_SIZE).floor() as i32..=ty.ceil() as i32 {
                for x in x0.floor() as i32..=(x0 + w).ceil() as i32 {
                    if let Some(i) = g.idx((x, y)) {
                        // a wire through the text would cross it: block grid points inside the text,
                        // and make the ones around it expensive
                        let (fx, fy) = (x as f64, y as f64);
                        if fx > x0 - 0.15 && fx < x0 + w + 0.15 && fy > ty - REF_SIZE - 0.15 && fy < ty + 0.2 {
                            g.c[i].block = true;
                        } else {
                            g.c[i].soft = g.c[i].soft.saturating_add(3);
                        }
                    }
                }
            }
        }
    }
    for pw in &sch.powers {
        for k in 0..=2 {
            let v = pw.dir.v();
            if let Some(i) = g.idx((pw.at.0 + v.0 * k, pw.at.1 + v.1 * k)) {
                g.c[i].block = true;
            }
        }
    }
    for w in &stubs {
        for x in w.a.0..=w.b.0 {
            for y in w.a.1..=w.b.1 {
                if let Some(i) = g.idx((x, y)) {
                    g.c[i].block = true;
                }
            }
        }
    }
    // wires drawn by the layout: other nets may cross them but not run along or end on them
    let pre_nets: BTreeSet<usize> = pre.labels.iter().map(|l| l.net).collect();
    let mut pre_edges: Vec<NetEdge> = Vec::new();
    for w in &pre.wires {
        let (a, b) = (w.a.min(w.b), w.a.max(w.b));
        let horiz = a.1 == b.1;
        let mut p = a;
        while p != b {
            let q = if horiz { (p.0 + 1, p.1) } else { (p.0, p.1 + 1) };
            pre_edges.push((p, q, w.net));
            p = q;
        }
        let mut p = a;
        loop {
            if let Some(i) = g.idx(p) {
                if horiz {
                    g.c[i].h = w.net as i32;
                } else {
                    g.c[i].v = w.net as i32;
                }
            }
            if p == b {
                break;
            }
            p = if horiz { (p.0 + 1, p.1) } else { (p.0, p.1 + 1) };
        }
        // ends (pin tips and line ends) take no other wire
        for e in [a, b] {
            if let Some(i) = g.idx(e) {
                g.c[i].block = true;
            }
        }
    }
    for l in &pre.labels {
        let v = l.dir.v();
        let len = label_len(&d.nets[l.net].name).ceil() as i32;
        for k in 0..=len {
            if let Some(i) = g.idx((l.at.0 + v.0 * k, l.at.1 + v.1 * k)) {
                g.c[i].block = true;
            }
        }
    }
    // pin tips of signal nets
    let mut forced: Vec<NetLabel> = Vec::new();
    // label areas are obstacles for wires
    let mut net_pins: BTreeMap<usize, Vec<Tip>> = BTreeMap::new();
    for s in &sch.syms {
        for pin in &s.sym.pins {
            if let Some(n) = d.pin_net[s.part][pin.pin] {
                if pre.pins.contains(&(s.part, pin.pin)) {
                    continue;
                }
                if !power[n] {
                    if label_pins.contains(&(s.part, pin.pin)) {
                        if let Some(i) = g.idx(pin.at) {
                            g.c[i].block = true;
                        }
                        forced.push(NetLabel { at: pin.at, dir: pin.dir, net: n, stub: 0.6, alts: Vec::new() });
                        continue;
                    }
                    if let Some(i) = g.idx(pin.at) {
                        g.c[i].tip_net = n as i32;
                        g.c[i].tip_dir = Some(pin.dir);
                        g.c[i].block = false;
                    }
                    net_pins.entry(n).or_default().push((pin.at, pin.dir));
                }
            } else if let Some(i) = g.idx(pin.at) {
                g.c[i].block = true;
            }
        }
    }
    // wide nets with many pins read better as labels than as long wires
    let wide: Vec<usize> = net_pins
        .iter()
        .filter(|(_, pins)| {
            if pins.len() < 4 {
                return false;
            }
            let (x0, x1) = (pins.iter().map(|p| p.0 .0).min().unwrap(), pins.iter().map(|p| p.0 .0).max().unwrap());
            let (y0, y1) = (pins.iter().map(|p| p.0 .1).min().unwrap(), pins.iter().map(|p| p.0 .1).max().unwrap());
            (x1 - x0) + (y1 - y0) > 24
        })
        .map(|(n, _)| *n)
        .collect();
    // such nets are split into clusters of nearby pins: each cluster is wired and flagged
    let mut groups: Vec<(usize, Vec<Tip>)> = Vec::new();
    let mut flag_nets: BTreeSet<usize> = BTreeSet::new();
    for n in wide {
        let pins = net_pins.remove(&n).unwrap_or_default();
        flag_nets.insert(n);
        let mut root: Vec<usize> = (0..pins.len()).collect();
        fn top(r: &mut [usize], x: usize) -> usize {
            let mut x = x;
            while r[x] != x {
                x = r[x];
            }
            x
        }
        for i in 0..pins.len() {
            for j in i + 1..pins.len() {
                let (a, b) = (pins[i].0, pins[j].0);
                if (a.0 - b.0).abs() + (a.1 - b.1).abs() <= 6 {
                    let (ra, rb) = (top(&mut root, i), top(&mut root, j));
                    if ra != rb {
                        root[ra.max(rb)] = ra.min(rb);
                    }
                }
            }
        }
        let mut clusters: BTreeMap<usize, Vec<Tip>> = BTreeMap::new();
        for (i, pin) in pins.iter().enumerate() {
            let r = top(&mut root, i);
            clusters.entry(r).or_default().push(*pin);
        }
        for (_, cl) in clusters {
            if cl.len() >= 2 {
                groups.push((n, cl));
                continue;
            }
            let (at, dir) = cl[0];
            if let Some(i) = g.idx(at) {
                g.c[i].tip_net = -1;
                g.c[i].tip_dir = None;
                g.c[i].block = true;
            }
            forced.push(NetLabel { at, dir, net: n, stub: 0.6, alts: Vec::new() });
        }
    }
    for (n, v) in &net_pins {
        if v.len() >= 2 {
            groups.push((*n, v.clone()));
        }
    }
    for l in &forced {
        let v = l.dir.v();
        let len = label_len(&d.nets[l.net].name).ceil() as i32;
        for k in 1..=len {
            if let Some(i) = g.idx((l.at.0 + v.0 * k, l.at.1 + v.1 * k)) {
                g.c[i].block = true;
            }
        }
    }
    let forced_nets: BTreeSet<usize> = forced.iter().map(|l| l.net).collect();
    // route nets, small and local first
    let mut order: Vec<(i32, usize)> = groups
        .iter()
        .enumerate()
        .map(|(gi, (_, v))| {
            let xs: Vec<i32> = v.iter().map(|p| p.0 .0).collect();
            let ys: Vec<i32> = v.iter().map(|p| p.0 .1).collect();
            let spread = xs.iter().max().unwrap() - xs.iter().min().unwrap() + ys.iter().max().unwrap() - ys.iter().min().unwrap();
            (spread + 4 * v.len() as i32, gi)
        })
        .collect();
    order.sort();
    let mut edges: BTreeSet<NetEdge> = pre_edges.into_iter().collect();
    for (_, gi) in order {
        let (n, pins) = groups[gi].clone();
        let (es, failed) = route_net(&mut g, n, &pins);
        let wired_tree = !es.is_empty();
        for e in &es {
            edges.insert((e.0, e.1, n));
        }
        if !failed.is_empty() || ((forced_nets.contains(&n) || flag_nets.contains(&n) || pre_nets.contains(&n)) && wired_tree) {
            if !sch.labeled_nets.contains(&n) {
                sch.labeled_nets.push(n);
            }
            for (at, dir) in &failed {
                sch.labels.push(NetLabel { at: *at, dir: *dir, net: n, stub: 0.6, alts: Vec::new() });
            }
            if !wired_tree {
                sch.labels.push(NetLabel { at: pins[0].0, dir: pins[0].1, net: n, stub: 0.6, alts: Vec::new() });
            } else {
                // flag the wired part of the net somewhere along its wires
                let mut spots: Vec<Tip> = Vec::new();
                for &(a, b) in &es {
                    if pins.iter().any(|p| p.0 == a || p.0 == b) {
                        continue;
                    }
                    let c = g.c[g.idx(a).unwrap()];
                    if (c.h >= 0 && c.h != n as i32) || (c.v >= 0 && c.v != n as i32) {
                        continue;
                    }
                    if a.1 == b.1 {
                        spots.push((a, Dir::U));
                        spots.push((a, Dir::D));
                    } else {
                        spots.push((a, Dir::L));
                        spots.push((a, Dir::R));
                    }
                }
                let spot = if spots.is_empty() { (pins[0].0, pins[0].1) } else { spots.remove(0) };
                sch.labels.push(NetLabel { at: spot.0, dir: spot.1, net: n, stub: 0.6, alts: spots });
            }
        }
    }
    // single-pin signal nets get a label so the name is visible
    for (n, pins) in &net_pins {
        if pins.len() == 1 && !forced_nets.contains(n) {
            sch.labels.push(NetLabel { at: pins[0].0, dir: pins[0].1, net: *n, stub: 0.6, alts: Vec::new() });
        }
    }
    for l in &forced {
        if !sch.labeled_nets.contains(&l.net) {
            sch.labeled_nets.push(l.net);
        }
    }
    sch.labels.extend(forced);
    for l in &pre.labels {
        if !sch.labeled_nets.contains(&l.net) {
            sch.labeled_nets.push(l.net);
        }
    }
    sch.labels.extend(pre.labels.iter().cloned());
    sch.labels.sort_by_key(|l| (l.at, l.net));
    sch.labels.dedup_by_key(|l| (l.at, l.net));
    // merge unit edges into segments and find junctions
    let mut deg: HashMap<((i32, i32), usize), u32> = HashMap::new();
    for &(a, b, n) in &edges {
        *deg.entry((a, n)).or_insert(0) += 1;
        *deg.entry((b, n)).or_insert(0) += 1;
    }
    for (n, pins) in &net_pins {
        for (at, _) in pins {
            if let Some(v) = deg.get_mut(&(*at, *n)) {
                *v += 1;
            }
        }
    }
    let mut juncs: Vec<(i32, i32)> = deg.iter().filter(|(_, &c)| c >= 3).map(|((p, _), _)| *p).collect();
    juncs.sort();
    juncs.dedup();
    sch.junctions = juncs;
    let mut used: BTreeSet<NetEdge> = BTreeSet::new();
    for &(a, b, n) in &edges {
        if used.contains(&(a, b, n)) {
            continue;
        }
        // extend in both directions while collinear and the joint has degree 2
        let horizontal = a.1 == b.1;
        let (mut s, mut e) = (a, b);
        used.insert((a, b, n));
        loop {
            let nxt = if horizontal { (e.0 + 1, e.1) } else { (e.0, e.1 + 1) };
            let key = (e.min(nxt), e.max(nxt), n);
            if deg.get(&(e, n)) == Some(&2) && edges.contains(&key) && !used.contains(&key) {
                used.insert(key);
                e = nxt;
            } else {
                break;
            }
        }
        loop {
            let prv = if horizontal { (s.0 - 1, s.1) } else { (s.0, s.1 - 1) };
            let key = (s.min(prv), s.max(prv), n);
            if deg.get(&(s, n)) == Some(&2) && edges.contains(&key) && !used.contains(&key) {
                used.insert(key);
                s = prv;
            } else {
                break;
            }
        }
        sch.wires.push(Wire { a: s, b: e, net: n });
    }
    sch.wires.extend(stubs);
    spread_labels(d, &mut sch);
    sch
}

/// Power symbols on neighbouring horizontal pins would touch: every second one moves two units out
/// on a short wire. Returns those wires.
fn stagger_powers(powers: &mut [PowerSym]) -> Vec<Wire> {
    let mut stubs = Vec::new();
    for i in 0..powers.len() {
        let p = powers[i].clone();
        if !p.dir.horizontal() {
            continue;
        }
        if powers[..i].iter().any(|q| q.dir == p.dir && q.at.0 == p.at.0 && (q.at.1 - p.at.1).abs() == 1) {
            let v = p.dir.v();
            let at2 = (p.at.0 + v.0 * 2, p.at.1 + v.1 * 2);
            stubs.push(Wire { a: p.at.min(at2), b: p.at.max(at2), net: p.net });
            powers[i].at = at2;
        }
    }
    stubs
}

/// Route one net as a tree; returns unit edges or None if any connection fails or is too long.
type Cell2 = (i32, i32);
/// A pin tip on the grid and the direction a wire leaves it.
type Tip = (Cell2, Dir);
type NetEdge = (Cell2, Cell2, usize);

fn route_net(g: &mut Grid, net: usize, pins: &[Tip]) -> (Vec<(Cell2, Cell2)>, Vec<Tip>) {
    let n = net as i32;
    let mut tree: BTreeSet<(i32, i32)> = BTreeSet::new();
    let mut tree_pins: Vec<((i32, i32), Dir)> = vec![pins[0]];
    tree.insert(pins[0].0);
    let mut edges = Vec::new();
    let mut failed = Vec::new();
    let mut remaining: Vec<((i32, i32), Dir)> = pins[1..].to_vec();
    while !remaining.is_empty() {
        // nearest remaining pin to the tree
        remaining.sort_by_key(|(p, _)| {
            let dmin = tree.iter().map(|t| (t.0 - p.0).abs() + (t.1 - p.1).abs()).min().unwrap_or(0);
            (dmin, *p)
        });
        let (src, sdir) = remaining.remove(0);
        let manh = tree.iter().map(|t| (t.0 - src.0).abs() + (t.1 - src.1).abs()).min().unwrap_or(0);
        let path = match astar(g, n, src, sdir, &tree, &tree_pins) {
            Some(p) if (p.len() as i32 - 1) <= 2 * manh + 14 => p,
            _ => {
                failed.push((src, sdir));
                continue;
            }
        };
        for w in path.windows(2) {
            let (a, b) = (w[0], w[1]);
            edges.push((a.min(b), a.max(b)));
            let horiz = a.1 == b.1;
            for p in [a, b] {
                let i = g.idx(p).unwrap();
                if horiz {
                    g.c[i].h = n;
                } else {
                    g.c[i].v = n;
                }
            }
        }
        for p in &path {
            tree.insert(*p);
        }
        tree_pins.push((src, sdir));
    }
    (edges, failed)
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct St {
    f: std::cmp::Reverse<i32>,
    g: std::cmp::Reverse<i32>,
    p: (i32, i32),
    d: u8,
}

fn dir_idx(d: Dir) -> u8 {
    match d {
        Dir::R => 0,
        Dir::L => 1,
        Dir::D => 2,
        Dir::U => 3,
    }
}

fn astar(g: &Grid, n: i32, src: (i32, i32), sdir: Dir, tree: &BTreeSet<(i32, i32)>, tree_pins: &[((i32, i32), Dir)]) -> Option<Vec<(i32, i32)>> {
    let tips: HashMap<(i32, i32), Dir> = tree_pins.iter().cloned().collect();
    let hfun = |p: (i32, i32)| -> i32 { tree.iter().map(|t| (t.0 - p.0).abs() + (t.1 - p.1).abs()).min().unwrap_or(0) };
    let size = (g.w * g.h) as usize * 4;
    let mut best = vec![i32::MAX; size];
    let mut prev: Vec<u32> = vec![u32::MAX; size];
    let mut heap = BinaryHeap::new();
    // first step must leave the pin outward
    let first = step(src, sdir);
    let fi = g.idx(first)?;
    let key = |p: (i32, i32), d: u8, g: &Grid| -> usize { g.idx(p).unwrap() * 4 + d as usize };
    if !passable(g, n, fi, sdir, tree.contains(&first)) {
        return None;
    }
    let si = key(src, dir_idx(sdir), g);
    let k0 = key(first, dir_idx(sdir), g);
    best[k0] = 1;
    prev[k0] = si as u32;
    heap.push(St { f: std::cmp::Reverse(1 + hfun(first)), g: std::cmp::Reverse(1), p: first, d: dir_idx(sdir) });
    let mut expanded = 0;
    while let Some(St { g: std::cmp::Reverse(cost), p, d, .. }) = heap.pop() {
        let k = key(p, d, g);
        if cost > best[k] {
            continue;
        }
        expanded += 1;
        if expanded > 200_000 {
            return None;
        }
        let cur_dir = DIRS[d as usize];
        if tree.contains(&p) {
            // arrival rules: own pin tips must be entered from outside
            let ok = match tips.get(&p) {
                Some(td) => cur_dir != *td,
                None => true,
            };
            if ok {
                // rebuild path
                let mut path = vec![p];
                let mut kk = k;
                while prev[kk] != u32::MAX {
                    let pk = prev[kk] as usize;
                    let cell = pk / 4;
                    let pp = (g.x0 + (cell as i32 % g.w), g.y0 + (cell as i32 / g.w));
                    path.push(pp);
                    if pp == src {
                        break;
                    }
                    kk = pk;
                }
                path.reverse();
                return Some(path);
            }
            continue;
        }
        let here = g.c[g.idx(p).unwrap()];
        let crossing = (here.h >= 0 && here.h != n) || (here.v >= 0 && here.v != n);
        for nd in DIRS {
            if nd == cur_dir.opposite() {
                continue;
            }
            if crossing && nd != cur_dir {
                continue;
            }
            let q = step(p, nd);
            let qi = match g.idx(q) {
                Some(i) => i,
                None => continue,
            };
            let target = tree.contains(&q);
            if !passable(g, n, qi, nd, target) {
                continue;
            }
            let c = g.c[qi];
            let mut cost2 = cost + 2 + c.soft as i32;
            if nd != cur_dir {
                cost2 += 6;
            }
            if (c.h >= 0 && c.h != n) || (c.v >= 0 && c.v != n) {
                cost2 += 16;
            }
            let kq = key(q, dir_idx(nd), g);
            if cost2 < best[kq] {
                best[kq] = cost2;
                prev[kq] = k as u32;
                heap.push(St { f: std::cmp::Reverse(cost2 + 2 * hfun(q)), g: std::cmp::Reverse(cost2), p: q, d: dir_idx(nd) });
            }
        }
    }
    None
}

fn passable(g: &Grid, n: i32, i: usize, mv: Dir, target: bool) -> bool {
    let c = g.c[i];
    if c.tip_net >= 0 && c.tip_net != n {
        return false;
    }
    if c.tip_net == n && !target {
        return false;
    }
    if c.block && c.tip_net != n {
        return false;
    }
    let other_h = c.h >= 0 && c.h != n;
    let other_v = c.v >= 0 && c.v != n;
    if other_h && other_v {
        return false;
    }
    if (mv.horizontal() && other_h) || (!mv.horizontal() && other_v) {
        return false;
    }
    if target {
        // joining our tree on a crossing cell would look like a connection to the other net
        if other_h || other_v {
            return false;
        }
    }
    true
}

// ------------------------------------------------------------------ drawing

const C_BODY: Rgb = Rgb(0x8a, 0x1c, 0x1c);
const C_FILL: Rgb = Rgb(0xff, 0xf7, 0xdc);
const C_WIRE: Rgb = Rgb(0x16, 0x7a, 0x3a);
const C_PIN: Rgb = Rgb(0x8a, 0x1c, 0x1c);
const C_TEXT: Rgb = Rgb(0x1f, 0x2d, 0x3d);
const C_VAL: Rgb = Rgb(0x4a, 0x55, 0x68);
const C_NUM: Rgb = Rgb(0x8a, 0x8f, 0x99);
const C_PWR: Rgb = Rgb(0xb4, 0x23, 0x18);
const C_LABEL: Rgb = Rgb(0x1d, 0x4e, 0xd8);

fn u(p: Pt) -> Pt {
    (p.0 * UNIT, p.1 * UNIT)
}
fn ui(p: (i32, i32)) -> Pt {
    (p.0 as f64 * UNIT, p.1 as f64 * UNIT)
}

/// Bounding box of everything drawn, in units.
fn extent(d: &Design, s: &Schematic) -> Rect {
    let mut r = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let mut add = |x: f64, y: f64| {
        r.0 = r.0.min(x);
        r.1 = r.1.min(y);
        r.2 = r.2.max(x);
        r.3 = r.3.max(y);
    };
    for ps in &s.syms {
        add(ps.sym.bbox.0, ps.sym.bbox.1);
        add(ps.sym.bbox.2, ps.sym.bbox.3);
        for p in &ps.sym.pins {
            add(p.at.0 as f64, p.at.1 as f64);
        }
        for (i, ((x, y), a)) in [ps.ref_at, ps.val_at].iter().enumerate() {
            let t = if i == 0 { d.parts[ps.part].refdes.clone() } else { d.parts[ps.part].label_value() };
            let w = text_width(&t, REF_SIZE);
            let x0 = match a {
                Anchor::Start => *x,
                Anchor::Middle => x - w / 2.0,
                Anchor::End => x - w,
            };
            add(x0, y - REF_SIZE);
            add(x0 + w, *y);
        }
    }
    for p in &s.powers {
        let v = p.dir.v();
        let e = (p.at.0 as f64 + v.0 as f64 * 1.5, p.at.1 as f64 + v.1 as f64 * 1.5);
        add(e.0, e.1);
        if !p.ground {
            let w = text_width(&d.nets[p.net].name, LABEL_SIZE);
            add(e.0 + v.0 as f64 * w, e.1 + v.1 as f64 * w);
            add(e.0 + w / 2.0, e.1 - 0.6);
            add(e.0 - w / 2.0, e.1 + 0.6);
        }
    }
    for l in &s.labels {
        let w = text_width(&d.nets[l.net].name, LABEL_SIZE) + 0.6 + l.stub;
        let v = l.dir.v();
        add(l.at.0 as f64 + v.0 as f64 * w, l.at.1 as f64 + v.1 as f64 * w);
        add(l.at.0 as f64 + 0.5, l.at.1 as f64 + 0.5);
        add(l.at.0 as f64 - 0.5, l.at.1 as f64 - 0.5);
    }
    for w in &s.wires {
        add(w.a.0 as f64, w.a.1 as f64);
        add(w.b.0 as f64, w.b.1 as f64);
    }
    r
}

pub fn render(d: &Design, s: &Schematic) -> Canvas {
    let e = extent(d, s);
    let margin = 2.0;
    let title_h = if d.title.is_empty() { 0.0 } else { 2.0 };
    let (x0, y0) = ((e.0 - margin) * UNIT, (e.1 - margin - title_h) * UNIT);
    let (w, h) = ((e.2 - e.0 + 2.0 * margin) * UNIT, (e.3 - e.1 + 2.0 * margin + title_h) * UNIT);
    let mut c = Canvas::new(x0, y0, w, h, Some(Rgb(255, 255, 255)));
    let body_w = 0.26;
    let pin_w = 0.22;
    {
        let fills = c.layer("fills", 1.0);
        for ps in &s.syms {
            if ps.sym.filled_box {
                let b = ps.sym.bbox;
                fills.rect(b.0 * UNIT, b.1 * UNIT, (b.2 - b.0) * UNIT, (b.3 - b.1) * UNIT, C_FILL);
            }
        }
    }
    {
        let wl = c.layer("wires", 1.0);
        for w in &s.wires {
            wl.line(ui(w.a), ui(w.b), 0.24, C_WIRE);
        }
        for j in &s.junctions {
            wl.circle(ui(*j), 0.5, true, 0.0, C_WIRE);
        }
    }
    {
        let sl = c.layer("symbols", 1.0);
        for ps in &s.syms {
            let part = &d.parts[ps.part];
            for gr in &ps.sym.body {
                match gr {
                    G::Poly { pts, closed, fill } => {
                        let mut p: Vec<Pt> = pts.iter().map(|&q| u(q)).collect();
                        if *fill {
                            sl.fill(vec![p.clone()], C_BODY);
                        }
                        if *closed {
                            p.push(p[0]);
                        }
                        sl.poly(p, body_w, C_BODY);
                    }
                    G::Circle { c: ctr, r, fill } => sl.circle(u(*ctr), r * UNIT, *fill, body_w, C_BODY),
                    G::Text { s: t, at, size, anchor } => sl.text(t, u(*at), size * UNIT, *anchor, C_TEXT),
                }
            }
            for pin in &ps.sym.pins {
                let v = pin.dir.v();
                let tip = (pin.at.0 as f64, pin.at.1 as f64);
                let inner = (tip.0 - v.0 as f64 * pin.len, tip.1 - v.1 as f64 * pin.len);
                sl.line(u(tip), u(inner), pin_w, C_PIN);
                if pin.show_number && !pin.number.is_empty() {
                    let mid = ((tip.0 + inner.0) / 2.0, (tip.1 + inner.1) / 2.0);
                    if pin.dir.horizontal() {
                        sl.text(&pin.number, u((mid.0, mid.1 - 0.12)), NUM_SIZE * UNIT, Anchor::Middle, C_NUM);
                    } else {
                        sl.text(&pin.number, u((mid.0 + 0.15, mid.1 + NUM_SIZE / 2.0)), NUM_SIZE * UNIT, Anchor::Start, C_NUM);
                    }
                }
            }
            let (ra, rn) = ps.ref_at;
            sl.text(&part.refdes, u(ra), REF_SIZE * UNIT, rn, C_TEXT);
            let (va, vn) = ps.val_at;
            sl.text(&part.label_value(), u(va), VAL_SIZE * UNIT, vn, C_VAL);
        }
    }
    {
        let pl = c.layer("power", 1.0);
        for p in &s.powers {
            let at = (p.at.0 as f64, p.at.1 as f64);
            let lines = if p.ground { ground_glyph(at, p.dir) } else { supply_glyph(at, p.dir).0 };
            for line in lines {
                pl.poly(line.iter().map(|&q| u(q)).collect(), 0.26, C_PWR);
            }
            if let Some((name, t, size, anchor)) = power_text(d, p) {
                pl.text(&name, u(t), size * UNIT, anchor, C_PWR);
            }
        }
    }
    {
        let ll = c.layer("labels", 1.0);
        for l in &s.labels {
            let name = &d.nets[l.net].name;
            let at = (l.at.0 as f64, l.at.1 as f64);
            let v = (l.dir.v().0 as f64, l.dir.v().1 as f64);
            let stub = (at.0 + v.0 * l.stub, at.1 + v.1 * l.stub);
            ll.line(u(at), u(stub), 0.24, C_WIRE);
            let tw = text_width(name, LABEL_SIZE);
            let hh = LABEL_SIZE * 0.85;
            // flag outline: pointed end at the stub
            let len = tw + 0.6;
            let (px, py) = (-v.1, v.0);
            let a = stub;
            let b = (a.0 + v.0 * 0.4 + px * hh, a.1 + v.1 * 0.4 + py * hh);
            let c2 = (a.0 + v.0 * (0.4 + len) + px * hh, a.1 + v.1 * (0.4 + len) + py * hh);
            let d2 = (a.0 + v.0 * (0.4 + len) - px * hh, a.1 + v.1 * (0.4 + len) - py * hh);
            let e2 = (a.0 + v.0 * 0.4 - px * hh, a.1 + v.1 * 0.4 - py * hh);
            ll.poly(vec![u(a), u(b), u(c2), u(d2), u(e2), u(a)], 0.18, C_LABEL);
            let mid = (a.0 + v.0 * (0.4 + len / 2.0), a.1 + v.1 * (0.4 + len / 2.0));
            if l.dir.horizontal() {
                ll.text(name, u((mid.0, mid.1 + LABEL_SIZE / 2.0)), LABEL_SIZE * UNIT, Anchor::Middle, C_LABEL);
            } else {
                ll.text_v(name, u((mid.0 + LABEL_SIZE / 2.0, mid.1)), LABEL_SIZE * UNIT, Anchor::Middle, C_LABEL);
            }
        }
    }
    if !d.title.is_empty() {
        let tl = c.layer("title", 1.0);
        tl.text(&d.title, (x0 + 1.0 * UNIT, y0 + 1.6 * UNIT), 0.8 * UNIT, Anchor::Start, C_TEXT);
    }
    c
}

/// Name written next to a power symbol: text, baseline anchor point, size, anchor (units).
pub(crate) fn power_text(d: &Design, p: &PowerSym) -> Option<(String, Pt, f64, Anchor)> {
    let at = (p.at.0 as f64, p.at.1 as f64);
    let name = d.nets[p.net].name.clone();
    if p.ground {
        if name == "GND" {
            return None;
        }
        let v = p.dir.v();
        let t = (at.0 + v.0 as f64 * 1.9, at.1 + v.1 as f64 * 1.9 + if v.1 != 0 { 0.4 * v.1 as f64 } else { 0.2 });
        return Some((name, t, LABEL_SIZE * 0.8, Anchor::Middle));
    }
    let (_, tpos) = supply_glyph(at, p.dir);
    Some(match p.dir {
        Dir::U => (name, (tpos.0, tpos.1 - 0.05), LABEL_SIZE, Anchor::Middle),
        Dir::D => (name, (tpos.0, tpos.1 + LABEL_SIZE + 0.05), LABEL_SIZE, Anchor::Middle),
        Dir::R => (name, (tpos.0 + 0.05, tpos.1 + LABEL_SIZE / 2.0), LABEL_SIZE, Anchor::Start),
        Dir::L => (name, (tpos.0 - 0.05, tpos.1 + LABEL_SIZE / 2.0), LABEL_SIZE, Anchor::End),
    })
}

/// Text summary of the schematic for agents: wired vs labeled nets.
pub fn summary(d: &Design, s: &Schematic) -> String {
    let labeled: Vec<String> = s.labeled_nets.iter().map(|&n| d.nets[n].name.clone()).collect();
    let problems = crate::schcheck::check(d, s);
    let mut out = format!(
        "schematic: {} symbols, {} wire segments, {} junctions, {} power symbols, {} nets drawn with labels{}; drawing check: {} problems\n",
        s.syms.len(),
        s.wires.len(),
        s.junctions.len(),
        s.powers.len(),
        labeled.len(),
        if labeled.is_empty() { String::new() } else { format!(" ({})", labeled.join(" ")) },
        problems.len()
    );
    for p in problems {
        out.push_str(&format!("  {}\n", p));
    }
    out
}

pub(crate) fn label_rect(d: &Design, l: &NetLabel) -> Rect {
    let v = (l.dir.v().0 as f64, l.dir.v().1 as f64);
    let a = (l.at.0 as f64 + v.0 * (l.stub + 0.2), l.at.1 as f64 + v.1 * (l.stub + 0.2));
    let len = text_width(&d.nets[l.net].name, LABEL_SIZE) + 1.0;
    let b = (a.0 + v.0 * len, a.1 + v.1 * len);
    let hh = LABEL_SIZE * 0.85;
    (
        a.0.min(b.0) - if v.0 == 0.0 { hh } else { 0.0 },
        a.1.min(b.1) - if v.1 == 0.0 { hh } else { 0.0 },
        a.0.max(b.0) + if v.0 == 0.0 { hh } else { 0.0 },
        a.1.max(b.1) + if v.1 == 0.0 { hh } else { 0.0 },
    )
}

/// Lengthen label stubs so flags do not cover symbols, texts or other labels.
fn spread_labels(d: &Design, sch: &mut Schematic) {
    let mut obstacles: Vec<Rect> = Vec::new();
    for ps in &sch.syms {
        let b = ps.sym.bbox;
        obstacles.push((b.0 - 0.1, b.1 - 0.1, b.2 + 0.1, b.3 + 0.1));
        // pin leads, tip included
        for pin in &ps.sym.pins {
            let v = pin.dir.v();
            let tip = (pin.at.0 as f64, pin.at.1 as f64);
            let inner = (tip.0 - v.0 as f64 * pin.len, tip.1 - v.1 as f64 * pin.len);
            obstacles.push((tip.0.min(inner.0) - 0.08, tip.1.min(inner.1) - 0.08, tip.0.max(inner.0) + 0.08, tip.1.max(inner.1) + 0.08));
        }
        for (i, ((x, y), a)) in [ps.ref_at, ps.val_at].iter().enumerate() {
            let t = if i == 0 { d.parts[ps.part].refdes.clone() } else { d.parts[ps.part].label_value() };
            let size = if i == 0 { REF_SIZE } else { VAL_SIZE };
            let w = text_width(&t, size);
            let x0 = match a {
                Anchor::Start => *x,
                Anchor::Middle => x - w / 2.0,
                Anchor::End => x - w,
            };
            obstacles.push((x0, y - size, x0 + w, *y));
        }
    }
    for p in &sch.powers {
        let (x, y) = (p.at.0 as f64, p.at.1 as f64);
        let v = p.dir.v();
        let tw = if p.ground { 0.0 } else { text_width(&d.nets[p.net].name, LABEL_SIZE) };
        let r = if v.0 == 0 {
            let hw = (tw / 2.0).max(0.9);
            let y2 = y + v.1 as f64 * 2.4;
            (x - hw, y.min(y2), x + hw, y.max(y2))
        } else {
            let x2 = x + v.0 as f64 * (2.0 + tw);
            (x.min(x2), y - 0.9, x.max(x2), y + 0.9)
        };
        obstacles.push(r);
    }
    let wires: Vec<(Rect, usize)> = sch
        .wires
        .iter()
        .map(|w| {
            let (a, b) = ((w.a.0 as f64, w.a.1 as f64), (w.b.0 as f64, w.b.1 as f64));
            ((a.0.min(b.0) - 0.1, a.1.min(b.1) - 0.1, a.0.max(b.0) + 0.1, a.1.max(b.1) + 0.1), w.net)
        })
        .collect();
    let mut placed: Vec<Rect> = Vec::new();
    for i in 0..sch.labels.len() {
        let mut opts: Vec<Tip> = vec![(sch.labels[i].at, sch.labels[i].dir)];
        opts.extend(sch.labels[i].alts.iter().cloned());
        let mut best = (sch.labels[i].at, sch.labels[i].dir, sch.labels[i].stub);
        'search: for k in 0..8 {
            for &(at, dir) in &opts {
                let mut l = sch.labels[i].clone();
                l.at = at;
                l.dir = dir;
                l.stub = 0.6 + k as f64;
                let r = label_rect(d, &l);
                let v = l.dir.v();
                let (ax, ay) = (l.at.0 as f64 + v.0 as f64 * 0.3, l.at.1 as f64 + v.1 as f64 * 0.3);
                let (bx, by) = (l.at.0 as f64 + v.0 as f64 * (l.stub + 0.2), l.at.1 as f64 + v.1 as f64 * (l.stub + 0.2));
                let stub_r = (ax.min(bx) - 0.05, ay.min(by) - 0.05, ax.max(bx) + 0.05, ay.max(by) + 0.05);
                let hits_wire = wires
                    .iter()
                    .any(|(w, net)| (*net != l.net || at != sch.labels[i].at || k > 0) && (overlaps(&r, w) || (*net != l.net && overlaps(&stub_r, w))));
                let hits = obstacles.iter().chain(placed.iter()).any(|o| overlaps(&r, o) || (k > 0 && overlaps(&stub_r, o)));
                if !hits && !hits_wire {
                    best = (at, dir, l.stub);
                    break 'search;
                }
            }
        }
        sch.labels[i].at = best.0;
        sch.labels[i].dir = best.1;
        sch.labels[i].stub = best.2;
        placed.push(label_rect(d, &sch.labels[i]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elab::elaborate;

    #[test]
    fn every_signal_pin_is_wired_or_labeled() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        let mut names: Vec<_> =
            std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().map(|x| x == "eda").unwrap_or(false)).collect();
        names.sort();
        for p in names {
            check_drawn(&std::fs::read_to_string(&p).unwrap());
        }
    }

    fn check_drawn(src: &str) {
        let d = elaborate(src).unwrap();
        let s = build(&d);
        let drawn = d.parts.iter().filter(|p| p.ty.cat != Category::Mechanical).count();
        assert_eq!(s.syms.len(), drawn);
        let power: Vec<bool> = (0..d.nets.len()).map(|n| d.is_power_net(n)).collect();
        for ps in &s.syms {
            for pin in &ps.sym.pins {
                if let Some(n) = d.pin_net[ps.part][pin.pin] {
                    if power[n] {
                        // the symbol sits on the tip, or on a short wire from it
                        let stub = s.wires.iter().any(|w| w.net == n && (w.a == pin.at || w.b == pin.at));
                        assert!(s.powers.iter().any(|p| p.at == pin.at) || stub, "{} has no power symbol", d.pin_label(ps.part, pin.pin));
                    } else {
                        let wired = s.wires.iter().any(|w| w.net == n && (w.a == pin.at || w.b == pin.at));
                        let labeled = s.labels.iter().any(|l| l.at == pin.at);
                        assert!(wired || labeled, "{} not drawn", d.pin_label(ps.part, pin.pin));
                    }
                }
            }
        }
        // no two symbols overlap
        for (i, a) in s.syms.iter().enumerate() {
            for b in s.syms.iter().skip(i + 1) {
                assert!(!overlaps(&a.sym.bbox, &b.sym.bbox), "{} overlaps {}", d.parts[a.part].refdes, d.parts[b.part].refdes);
            }
        }
    }

    #[test]
    fn deterministic() {
        let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/555-blinker.eda")).unwrap();
        let d = elaborate(&src).unwrap();
        let a = crate::draw::to_svg(&render(&d, &build(&d)), 4.0, "");
        let b = crate::draw::to_svg(&render(&d, &build(&d)), 4.0, "");
        assert_eq!(a, b);
    }
}
