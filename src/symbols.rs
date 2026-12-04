//! Schematic symbols in grid units (1 unit = 2.54 mm, y down). Pin tips sit on integer grid points.

use crate::draw::Pt;
use crate::font::{text_width, Anchor};
use crate::library::{PinKind, Sym};
use crate::model::{is_ground_name, Part};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Dir {
    L,
    R,
    U,
    D,
}

impl Dir {
    pub fn v(self) -> (i32, i32) {
        match self {
            Dir::L => (-1, 0),
            Dir::R => (1, 0),
            Dir::U => (0, -1),
            Dir::D => (0, 1),
        }
    }
    /// rotate counter-clockwise (visually, y down) by k quarter turns
    pub fn rot(self, k: u8) -> Dir {
        let mut d = self;
        for _ in 0..(k % 4) {
            d = match d {
                Dir::R => Dir::U,
                Dir::U => Dir::L,
                Dir::L => Dir::D,
                Dir::D => Dir::R,
            };
        }
        d
    }
    pub fn opposite(self) -> Dir {
        self.rot(2)
    }
    pub fn horizontal(self) -> bool {
        matches!(self, Dir::L | Dir::R)
    }
}

#[derive(Clone, Debug)]
pub enum G {
    Poly { pts: Vec<Pt>, closed: bool, fill: bool },
    Circle { c: Pt, r: f64, fill: bool },
    Text { s: String, at: Pt, size: f64, anchor: Anchor },
}

#[derive(Clone, Debug)]
pub struct SymPin {
    pub pin: usize,
    /// tip, where wires attach
    pub at: (i32, i32),
    /// direction pointing away from the body
    pub dir: Dir,
    /// length of the drawn pin line from the tip toward the body
    pub len: f64,
    pub number: String,
    pub show_number: bool,
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub body: Vec<G>,
    pub pins: Vec<SymPin>,
    /// body extents (x0, y0, x1, y1), not including pins
    pub bbox: (f64, f64, f64, f64),
    pub filled_box: bool,
    /// a symbol whose texts are drawn by its builder (boxes) and must not be rotated
    pub two_pin: bool,
}

fn poly(pts: &[Pt]) -> G {
    G::Poly { pts: pts.to_vec(), closed: false, fill: false }
}
fn closed(pts: &[Pt], fill: bool) -> G {
    G::Poly { pts: pts.to_vec(), closed: true, fill }
}

pub const NAME_SIZE: f64 = 0.42; // pin names, in units
pub const NUM_SIZE: f64 = 0.34;

fn rot_pt(p: Pt, k: u8) -> Pt {
    let mut q = p;
    for _ in 0..(k % 4) {
        q = (q.1, -q.0);
    }
    q
}
fn rot_ipt(p: (i32, i32), k: u8) -> (i32, i32) {
    let mut q = p;
    for _ in 0..(k % 4) {
        q = (q.1, -q.0);
    }
    q
}

impl Symbol {
    /// Rotate by k quarter turns (counter-clockwise) and translate to `origin`.
    pub fn place(&self, k: u8, origin: (i32, i32)) -> Symbol {
        let o = (origin.0 as f64, origin.1 as f64);
        let tp = |p: Pt| {
            let r = rot_pt(p, k);
            (r.0 + o.0, r.1 + o.1)
        };
        let body = self
            .body
            .iter()
            .map(|g| match g {
                G::Poly { pts, closed, fill } => G::Poly { pts: pts.iter().map(|&p| tp(p)).collect(), closed: *closed, fill: *fill },
                G::Circle { c, r, fill } => G::Circle { c: tp(*c), r: *r, fill: *fill },
                G::Text { s, at, size, anchor } => G::Text { s: s.clone(), at: tp(*at), size: *size, anchor: *anchor },
            })
            .collect();
        let pins = self
            .pins
            .iter()
            .map(|p| {
                let r = rot_ipt(p.at, k);
                SymPin { at: (r.0 + origin.0, r.1 + origin.1), dir: p.dir.rot(k), ..p.clone() }
            })
            .collect();
        let (a, b) = (tp((self.bbox.0, self.bbox.1)), tp((self.bbox.2, self.bbox.3)));
        Symbol { body, pins, bbox: (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)), filled_box: self.filled_box, two_pin: self.two_pin }
    }
}

/// Build the symbol for a part. `pins_right` places connector pins on the right (true) or left.
pub fn symbol_for(part: &Part, pins_right: bool, nets: Option<&[Option<usize>]>) -> Symbol {
    match part.ty.sym {
        Sym::Resistor
        | Sym::Capacitor
        | Sym::CapPol
        | Sym::Inductor
        | Sym::Diode
        | Sym::Zener
        | Sym::Led
        | Sym::Crystal
        | Sym::Switch
        | Sym::VSource
        | Sym::ISource => two_pin(part),
        Sym::Npn | Sym::Pnp => bjt(part, part.ty.sym == Sym::Pnp),
        Sym::Nmos | Sym::Pmos => mosfet(part, part.ty.sym == Sym::Pmos),
        Sym::Opamp => opamp(part),
        Sym::Connector => connector(part, pins_right),
        Sym::Box | Sym::Hole => ic_box(part, nets),
    }
}

fn pin_named(part: &Part, name: &str) -> usize {
    part.pin_index(name).unwrap_or(0)
}

fn two_pin(part: &Part) -> Symbol {
    let (ln, rn) = part.ty.chain.unwrap_or(("1", "2"));
    let li = pin_named(part, ln);
    let ri = pin_named(part, rn);
    let mut body = Vec::new();

    let (mut y0, mut y1) = (-0.45, 0.45);
    match part.ty.sym {
        Sym::Resistor => {
            let mut pts = vec![(-1.0, 0.0)];
            let n = 6;
            for i in 0..n {
                let x = -1.0 + (i as f64 + 0.5) * 2.0 / n as f64;
                pts.push((x, if i % 2 == 0 { -0.32 } else { 0.32 }));
            }
            pts.push((1.0, 0.0));
            body.push(poly(&pts));
            y0 = -0.4;
            y1 = 0.4;
        }
        Sym::Capacitor => {
            body.push(poly(&[(-0.2, -0.65), (-0.2, 0.65)]));
            body.push(poly(&[(0.2, -0.65), (0.2, 0.65)]));
            body.push(poly(&[(-1.0, 0.0), (-0.2, 0.0)]));
            body.push(poly(&[(0.2, 0.0), (1.0, 0.0)]));
            y0 = -0.7;
            y1 = 0.7;
        }
        Sym::CapPol => {
            body.push(poly(&[(-0.2, -0.65), (-0.2, 0.65)]));
            let arc: Vec<Pt> = (0..=12)
                .map(|i| {
                    let t = -0.9 + 1.8 * i as f64 / 12.0;
                    (0.55 - 0.42 * t.cos(), 0.72 * t.sin())
                })
                .collect();
            body.push(poly(&arc));
            body.push(poly(&[(-1.0, 0.0), (-0.2, 0.0)]));
            body.push(poly(&[(0.13, 0.0), (1.0, 0.0)]));
            body.push(poly(&[(-0.75, -0.62), (-0.45, -0.62)]));
            body.push(poly(&[(-0.6, -0.77), (-0.6, -0.47)]));
            y0 = -0.8;
            y1 = 0.75;
        }
        Sym::Inductor => {
            let mut pts = Vec::new();
            for k in 0..4 {
                let cx = -0.75 + 0.5 * k as f64;
                for i in 0..=8 {
                    let t = std::f64::consts::PI * (1.0 - i as f64 / 8.0);
                    pts.push((cx + 0.25 * t.cos(), -0.3 * t.sin()));
                }
            }
            body.push(poly(&pts));
            y0 = -0.35;
            y1 = 0.1;
        }
        Sym::Diode | Sym::Zener | Sym::Led => {
            body.push(closed(&[(-0.45, -0.5), (-0.45, 0.5), (0.45, 0.0)], true));
            if part.ty.sym == Sym::Zener || part.param("zener").is_some() {
                body.push(poly(&[(0.28, -0.62), (0.45, -0.5), (0.45, 0.5), (0.62, 0.62)]));
            } else {
                body.push(poly(&[(0.45, -0.5), (0.45, 0.5)]));
            }
            body.push(poly(&[(-1.0, 0.0), (-0.45, 0.0)]));
            body.push(poly(&[(0.45, 0.0), (1.0, 0.0)]));
            if part.ty.sym == Sym::Led {
                for dx in [-0.1, 0.3] {
                    let a = (dx, -0.65);
                    let b = (dx + 0.45, -1.1);
                    body.push(poly(&[a, b]));
                    body.push(poly(&[(b.0 - 0.22, b.1 + 0.02), b, (b.0 - 0.02, b.1 + 0.22)]));
                }
                y0 = -1.15;
            } else {
                y0 = -0.55;
            }
            y1 = 0.55;
        }
        Sym::Crystal => {
            body.push(poly(&[(-0.45, -0.5), (-0.45, 0.5)]));
            body.push(poly(&[(0.45, -0.5), (0.45, 0.5)]));
            body.push(closed(&[(-0.25, -0.65), (0.25, -0.65), (0.25, 0.65), (-0.25, 0.65)], false));
            body.push(poly(&[(-1.0, 0.0), (-0.45, 0.0)]));
            body.push(poly(&[(0.45, 0.0), (1.0, 0.0)]));
            y0 = -0.7;
            y1 = 0.7;
        }
        Sym::Switch => {
            body.push(G::Circle { c: (-0.8, 0.0), r: 0.12, fill: false });
            body.push(G::Circle { c: (0.8, 0.0), r: 0.12, fill: false });
            body.push(poly(&[(-0.7, -0.35), (0.75, -0.35)]));
            body.push(poly(&[(0.0, -0.35), (0.0, -0.75)]));
            body.push(poly(&[(-0.3, -0.75), (0.3, -0.75)]));
            body.push(poly(&[(-1.0, 0.0), (-0.92, 0.0)]));
            body.push(poly(&[(0.92, 0.0), (1.0, 0.0)]));
            y0 = -0.8;
            y1 = 0.15;
        }
        Sym::VSource | Sym::ISource => {
            body.push(G::Circle { c: (0.0, 0.0), r: 0.8, fill: false });
            if part.ty.sym == Sym::VSource {
                body.push(poly(&[(-0.55, 0.0), (-0.25, 0.0)]));
                body.push(poly(&[(-0.4, -0.15), (-0.4, 0.15)]));
                body.push(poly(&[(0.25, 0.0), (0.55, 0.0)]));
                if part.param("sin").is_some() {
                    let w: Vec<Pt> = (0..=12).map(|i| (-0.3 + 0.6 * i as f64 / 12.0, -0.35 - 0.15 * (i as f64 / 12.0 * std::f64::consts::TAU).sin())).collect();
                    body.push(poly(&w));
                } else if part.param("pulse").is_some() {
                    body.push(poly(&[(-0.3, -0.25), (-0.15, -0.25), (-0.15, -0.5), (0.15, -0.5), (0.15, -0.25), (0.3, -0.25)]));
                }
            } else {
                body.push(poly(&[(-0.45, 0.0), (0.45, 0.0)]));
                body.push(poly(&[(0.2, -0.2), (0.45, 0.0), (0.2, 0.2)]));
            }
            body.push(poly(&[(-1.0, 0.0), (-0.8, 0.0)]));
            body.push(poly(&[(0.8, 0.0), (1.0, 0.0)]));
            y0 = -0.85;
            y1 = 0.85;
        }
        _ => {}
    }
    let mut pins = vec![
        SymPin { pin: li, at: (-2, 0), dir: Dir::L, len: 1.0, number: String::new(), show_number: false },
        SymPin { pin: ri, at: (2, 0), dir: Dir::R, len: 1.0, number: String::new(), show_number: false },
    ];
    // 4-pad crystal ground pin
    if part.ty.sym == Sym::Crystal {
        if let Some(g) = part.pin_index("GND") {
            if part.pins.len() == 3 {
                body.push(poly(&[(0.0, 0.65), (0.0, 1.0)]));
                pins.push(SymPin { pin: g, at: (0, 2), dir: Dir::D, len: 1.0, number: String::new(), show_number: false });
                y1 = 1.0;
            }
        }
    }
    Symbol { body, pins, bbox: (-1.0, y0, 1.0, y1), filled_box: false, two_pin: true }
}

fn bjt(part: &Part, pnp: bool) -> Symbol {
    let b = pin_named(part, "B");
    let c = pin_named(part, "C");
    let e = pin_named(part, "E");
    let mut body = vec![G::Circle { c: (0.45, 0.0), r: 1.15, fill: false }, poly(&[(-0.1, -0.6), (-0.1, 0.6)]), poly(&[(-1.0, 0.0), (-0.1, 0.0)])];
    // upper and lower legs
    body.push(poly(&[(-0.1, -0.3), (1.0, -0.85), (1.0, -1.0)]));
    body.push(poly(&[(-0.1, 0.3), (1.0, 0.85), (1.0, 1.0)]));
    // arrow on the emitter leg
    let (tip, tail): (Pt, Pt) = if pnp { ((0.05, -0.37), (0.6, -0.65)) } else { ((0.85, 0.78), (0.3, 0.5)) };
    let (dx, dy) = (tip.0 - tail.0, tip.1 - tail.1);
    let l = (dx * dx + dy * dy).sqrt();
    let (ux, uy) = (dx / l, dy / l);
    let base = (tip.0 - ux * 0.3, tip.1 - uy * 0.3);
    body.push(closed(&[tip, (base.0 - uy * 0.14, base.1 + ux * 0.14), (base.0 + uy * 0.14, base.1 - ux * 0.14)], true));
    let (top, bot) = if pnp { (e, c) } else { (c, e) };
    let pins = vec![
        SymPin { pin: b, at: (-2, 0), dir: Dir::L, len: 1.0, number: String::new(), show_number: false },
        SymPin { pin: top, at: (1, -2), dir: Dir::U, len: 1.0, number: String::new(), show_number: false },
        SymPin { pin: bot, at: (1, 2), dir: Dir::D, len: 1.0, number: String::new(), show_number: false },
    ];
    Symbol { body, pins, bbox: (-1.0, -1.15, 1.6, 1.15), filled_box: false, two_pin: false }
}

fn mosfet(part: &Part, pmos: bool) -> Symbol {
    let g = pin_named(part, "G");
    let d = pin_named(part, "D");
    let s = pin_named(part, "S");
    let mut body = vec![
        G::Circle { c: (0.45, 0.0), r: 1.15, fill: false },
        poly(&[(-0.35, -0.6), (-0.35, 0.6)]),
        poly(&[(-1.0, if pmos { -0.55 } else { 0.55 }), (-0.35, if pmos { -0.55 } else { 0.55 })]),
        poly(&[(-1.0, 0.0), (-1.0, if pmos { -0.55 } else { 0.55 })]),
    ];
    for (y0, y1) in [(-0.7, -0.35), (-0.15, 0.15), (0.35, 0.7)] {
        body.push(poly(&[(-0.1, y0), (-0.1, y1)]));
    }
    body.push(poly(&[(-0.1, -0.55), (1.0, -0.55), (1.0, -1.0)]));
    body.push(poly(&[(-0.1, 0.55), (1.0, 0.55), (1.0, 1.0)]));
    let mid_y = if pmos { -0.55 } else { 0.55 };
    body.push(poly(&[(-0.1, 0.0), (1.0, 0.0), (1.0, mid_y)]));
    // arrow on the middle (bulk) line: into the channel for N, out for P
    if pmos {
        body.push(closed(&[(0.55, 0.0), (0.25, -0.15), (0.25, 0.15)], true));
    } else {
        body.push(closed(&[(-0.05, 0.0), (0.25, -0.15), (0.25, 0.15)], true));
    }
    let (top, bot) = if pmos { (s, d) } else { (d, s) };
    let pins = vec![
        SymPin { pin: g, at: (-2, 0), dir: Dir::L, len: 1.0, number: String::new(), show_number: false },
        SymPin { pin: top, at: (1, -2), dir: Dir::U, len: 1.0, number: String::new(), show_number: false },
        SymPin { pin: bot, at: (1, 2), dir: Dir::D, len: 1.0, number: String::new(), show_number: false },
    ];
    Symbol { body, pins, bbox: (-1.0, -1.15, 1.6, 1.15), filled_box: false, two_pin: false }
}

fn opamp(part: &Part) -> Symbol {
    // the triangle's slanted edges meet the supply pins at x = 0, y = -1 and y = 1
    let body = vec![
        closed(&[(-2.0, -2.0), (-2.0, 2.0), (2.0, 0.0)], false),
        poly(&[(-1.75, -1.0), (-1.35, -1.0)]),
        poly(&[(-1.75, 1.0), (-1.35, 1.0)]),
        poly(&[(-1.55, 0.8), (-1.55, 1.2)]),
    ];
    let mk = |name: &str, at: (i32, i32), dir: Dir, len: f64| SymPin { pin: pin_named(part, name), at, dir, len, number: String::new(), show_number: false };
    let pins = vec![
        mk("IN-", (-3, -1), Dir::L, 1.0),
        mk("IN+", (-3, 1), Dir::L, 1.0),
        mk("OUT", (3, 0), Dir::R, 1.0),
        mk("V+", (0, -2), Dir::U, 1.0),
        mk("V-", (0, 2), Dir::D, 1.0),
    ];
    Symbol { body, pins, bbox: (-2.0, -2.0, 2.0, 2.0), filled_box: false, two_pin: false }
}

fn connector(part: &Part, pins_right: bool) -> Symbol {
    let pins_idx: Vec<usize> = (0..part.pins.len()).filter(|&i| part.pins[i].kind != PinKind::Nc).collect();
    let n = pins_idx.len() as i32;
    let numeric = part.pins.iter().all(|p| p.name.chars().all(|c| c.is_ascii_digit()));
    let name_w = if numeric { 0.0 } else { part.pins.iter().map(|p| text_width(&p.name, NAME_SIZE)).fold(0.0, f64::max) };
    let half_w = (((name_w + 0.6) / 2.0).max(0.6) * 2.0).ceil() / 2.0;
    let first_y = -(n - 1) / 2;
    let y_top = first_y as f64 - 0.8;
    let y_bot = (first_y + n - 1) as f64 + 0.8;
    let mut body = vec![closed(&[(-half_w, y_top), (half_w, y_top), (half_w, y_bot), (-half_w, y_bot)], false)];
    let mut pins = Vec::new();
    for (i, &pi) in pins_idx.iter().enumerate() {
        let y = first_y + i as i32;
        let (x, dir, tx, anchor) = if pins_right {
            ((half_w + 1.0).ceil() as i32, Dir::R, half_w - 0.25, Anchor::End)
        } else {
            (-(half_w + 1.0).ceil() as i32, Dir::L, -half_w + 0.25, Anchor::Start)
        };
        let len = (x as f64).abs() - half_w;
        let label = &part.pins[pi].name;
        if numeric {
            body.push(G::Text {
                s: label.clone(),
                at: (if pins_right { half_w - 0.3 } else { -half_w + 0.3 }, y as f64 + NAME_SIZE / 2.0),
                size: NAME_SIZE,
                anchor,
            });
        } else {
            body.push(G::Text { s: label.clone(), at: (tx, y as f64 + NAME_SIZE / 2.0), size: NAME_SIZE, anchor });
        }
        pins.push(SymPin { pin: pi, at: (x, y), dir, len, number: String::new(), show_number: false });
    }
    Symbol { body, pins, bbox: (-half_w, y_top, half_w, y_bot), filled_box: true, two_pin: false }
}

fn side_of(part: &Part, i: usize) -> Dir {
    let p = &part.pins[i];
    let has_reg_out = part.pins.iter().any(|x| x.kind == PinKind::PwrOut);
    match p.kind {
        PinKind::PwrIn if is_ground_name(&p.name) || p.name == "V-" || p.name.eq_ignore_ascii_case("VEE") => Dir::D,
        PinKind::PwrIn if has_reg_out => Dir::L,
        PinKind::PwrIn => Dir::U,
        PinKind::In => Dir::L,
        PinKind::Out | PinKind::OpenColl | PinKind::PwrOut => Dir::R,
        _ => Dir::L, // decided later for I/O
    }
}

/// Keep pins that share a net next to each other (stable otherwise).
fn group_by_net(list: &mut [usize], nets: Option<&[Option<usize>]>) {
    if let Some(nets) = nets {
        let key: Vec<(usize, usize)> = list
            .iter()
            .enumerate()
            .map(|(k, &i)| {
                let first = match nets[i] {
                    Some(n) => list.iter().position(|&j| nets[j] == Some(n)).unwrap_or(k),
                    None => k,
                };
                (first, k)
            })
            .collect();
        let mut idx: Vec<usize> = (0..list.len()).collect();
        idx.sort_by_key(|&k| key[k]);
        let copy: Vec<usize> = list.to_vec();
        for (dst, &k) in idx.iter().enumerate() {
            list[dst] = copy[k];
        }
    }
}

fn ic_box(part: &Part, nets: Option<&[Option<usize>]>) -> Symbol {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut top = Vec::new();
    let mut bottom = Vec::new();
    let mut io = Vec::new();
    for (i, p) in part.pins.iter().enumerate() {
        if p.kind == PinKind::Nc {
            continue;
        }
        if matches!(p.kind, PinKind::Io | PinKind::Passive) {
            io.push(i);
            continue;
        }
        match side_of(part, i) {
            Dir::L => left.push(i),
            Dir::R => right.push(i),
            Dir::U => top.push(i),
            Dir::D => bottom.push(i),
        }
    }
    // balance I/O pins: first ones to the emptier side, keeping pad order
    let total = left.len() + right.len() + io.len();
    let left_target = total.div_ceil(2);
    for i in io {
        if left.len() < left_target {
            left.push(i);
        } else {
            right.push(i);
        }
    }
    group_by_net(&mut left, nets);
    group_by_net(&mut right, nets);
    let rows = left.len().max(right.len()) as i32;
    // pin names of the top and bottom rows get a row of their own so they never touch the side rows
    let (skip_top, skip_bot) = (i32::from(!top.is_empty()), i32::from(!bottom.is_empty()));
    let mut h = rows + 1 + skip_top + skip_bot;
    if h % 2 == 1 {
        h += 1;
    }
    let lw = left.iter().map(|&i| text_width(&part.pins[i].name, NAME_SIZE)).fold(0.0, f64::max);
    let rw = right.iter().map(|&i| text_width(&part.pins[i].name, NAME_SIZE)).fold(0.0, f64::max);
    let tw = top.iter().chain(bottom.iter()).map(|&i| text_width(&part.pins[i].name, NAME_SIZE)).fold(0.0, f64::max);
    let tb = top.len().max(bottom.len()) as f64;
    let need = (lw + rw + 1.0).max(tb * (tw.max(1.0) + 0.6)).max(3.0);
    let mut w = need.ceil() as i32;
    if w % 2 == 1 {
        w += 1;
    }
    let (hw, hh) = (w / 2, h / 2);
    let mut body = vec![closed(&[(-hw as f64, -hh as f64), (hw as f64, -hh as f64), (hw as f64, hh as f64), (-hw as f64, hh as f64)], false)];
    let mut pins = Vec::new();
    let pad_num = |i: usize| part.pins[i].pads.first().cloned().unwrap_or_default();
    for (k, &i) in left.iter().enumerate() {
        let y = -hh + 1 + skip_top + k as i32;
        body.push(G::Text { s: part.pins[i].name.clone(), at: (-hw as f64 + 0.25, y as f64 + NAME_SIZE / 2.0), size: NAME_SIZE, anchor: Anchor::Start });
        pins.push(SymPin { pin: i, at: (-hw - 1, y), dir: Dir::L, len: 1.0, number: pad_num(i), show_number: true });
    }
    for (k, &i) in right.iter().enumerate() {
        let y = -hh + 1 + skip_top + k as i32;
        body.push(G::Text { s: part.pins[i].name.clone(), at: (hw as f64 - 0.25, y as f64 + NAME_SIZE / 2.0), size: NAME_SIZE, anchor: Anchor::End });
        pins.push(SymPin { pin: i, at: (hw + 1, y), dir: Dir::R, len: 1.0, number: pad_num(i), show_number: true });
    }
    let place_row = |list: &[usize], y_edge: i32, dir: Dir, body: &mut Vec<G>, pins: &mut Vec<SymPin>| {
        let n = list.len() as i32;
        if n == 0 {
            return;
        }
        let step = if n > 1 { ((w - 2) / (n - 1)).clamp(1, 3) } else { 1 };
        let start = -(step * (n - 1)) / 2;
        for (k, &i) in list.iter().enumerate() {
            let x = start + step * k as i32;
            let ty = if dir == Dir::U { y_edge as f64 + 0.25 + NAME_SIZE } else { y_edge as f64 - 0.25 };
            body.push(G::Text { s: part.pins[i].name.clone(), at: (x as f64, ty), size: NAME_SIZE, anchor: Anchor::Middle });
            let tip = if dir == Dir::U { y_edge - 1 } else { y_edge + 1 };
            pins.push(SymPin { pin: i, at: (x, tip), dir, len: 1.0, number: pad_num(i), show_number: true });
        }
    };
    place_row(&top, -hh, Dir::U, &mut body, &mut pins);
    place_row(&bottom, hh, Dir::D, &mut body, &mut pins);
    Symbol { body, pins, bbox: (-hw as f64, -hh as f64, hw as f64, hh as f64), filled_box: true, two_pin: false }
}

/// Ground symbol at `at` (grid), stub pointing in `dir`. Returns polylines in units.
pub fn ground_glyph(at: Pt, dir: Dir) -> Vec<Vec<Pt>> {
    let (dx, dy) = (dir.v().0 as f64, dir.v().1 as f64);
    let (px, py) = (-dy, dx);
    let e = (at.0 + dx * 0.8, at.1 + dy * 0.8);
    let mut out = vec![vec![at, e]];
    for (k, half) in [(0.0, 0.55), (0.22, 0.35), (0.44, 0.15)] {
        let c = (e.0 + dx * k, e.1 + dy * k);
        out.push(vec![(c.0 - px * half, c.1 - py * half), (c.0 + px * half, c.1 + py * half)]);
    }
    out
}

/// Supply symbol: stub and bar; the caller writes the net name beyond the bar.
pub fn supply_glyph(at: Pt, dir: Dir) -> (Vec<Vec<Pt>>, Pt) {
    let (dx, dy) = (dir.v().0 as f64, dir.v().1 as f64);
    let (px, py) = (-dy, dx);
    let e = (at.0 + dx * 0.8, at.1 + dy * 0.8);
    let out = vec![vec![at, e], vec![(e.0 - px * 0.5, e.1 - py * 0.5), (e.0 + px * 0.5, e.1 + py * 0.5)]];
    (out, (e.0 + dx * 0.25, e.1 + dy * 0.25))
}
