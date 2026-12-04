//! Circuit simulator: modified nodal analysis with Newton-Raphson for the nonlinear parts.
//! Supports the DC operating point and transient analysis (trapezoidal integration, backward
//! Euler on the first step and after a switching event).
//!
//! Models: R, C, L, independent V/I sources (DC, pulse, sine), diode/LED (Shockley, optional
//! zener breakdown), NPN/PNP (Ebers-Moll), N/P MOSFET (square law), op-amp (gain 1e5,
//! output limited to its supply pins), LDO (behavioural), NE555 (behavioural comparators,
//! latch and discharge switch). MCUs, connectors, crystals and buttons are left open.

use crate::library::SimKind as Kind;
use crate::model::{Design, Probe, SimKind};
use crate::spice::{led_is, led_vf};
use crate::units::parse_value;

const VT: f64 = 0.025852;
const GMIN: f64 = 1e-12;

#[derive(Clone, Debug)]
pub enum Src {
    Dc(f64),
    Pulse { v1: f64, v2: f64, td: f64, tr: f64, tf: f64, pw: f64, per: f64 },
    Sin { off: f64, amp: f64, freq: f64 },
}

impl Src {
    pub fn at(&self, t: f64) -> f64 {
        match *self {
            Src::Dc(v) => v,
            Src::Pulse { v1, v2, td, tr, tf, pw, per } => {
                if t < td {
                    return v1;
                }
                let mut x = t - td;
                if per > 0.0 {
                    x %= per;
                }
                if x < tr {
                    v1 + (v2 - v1) * x / tr.max(1e-15)
                } else if x < tr + pw {
                    v2
                } else if x < tr + pw + tf {
                    v2 + (v1 - v2) * (x - tr - pw) / tf.max(1e-15)
                } else {
                    v1
                }
            }
            Src::Sin { off, amp, freq } => off + amp * (2.0 * std::f64::consts::PI * freq * t).sin(),
        }
    }
    /// times where the waveform has corners (the stepper lands on them)
    fn corners(&self, stop: f64) -> Vec<f64> {
        let mut v = Vec::new();
        if let Src::Pulse { td, tr, tf, pw, per, .. } = *self {
            let mut base = td;
            loop {
                for c in [0.0, tr, tr + pw, tr + pw + tf] {
                    if base + c <= stop {
                        v.push(base + c);
                    }
                }
                if per <= 0.0 || base > stop || v.len() > 100_000 {
                    break;
                }
                base += per;
            }
        }
        v
    }
}

fn parse_src(raw: &str, n: usize) -> Result<Vec<f64>, String> {
    let parts: Vec<&str> = raw.trim_matches('"').split_whitespace().collect();
    let mut out = Vec::new();
    for p in &parts {
        match parse_value(p) {
            Some((v, _)) => out.push(v),
            None => return Err(format!("'{}' is not a number", p)),
        }
    }
    if out.len() < n {
        return Err(format!("needs at least {} numbers, got {}", n, out.len()));
    }
    Ok(out)
}

#[derive(Clone, Debug)]
enum El {
    R { a: usize, b: usize, g: f64 },
    C { a: usize, b: usize, c: f64 },
    L { a: usize, b: usize, l: f64, br: usize },
    V { a: usize, b: usize, src: Src, br: usize },
    I { a: usize, b: usize, src: Src },
    D { a: usize, k: usize, is: f64, n: f64, bv: Option<f64> },
    Bjt { c: usize, b: usize, e: usize, pnp: bool },
    Mos { d: usize, g: usize, s: usize, pmos: bool },
    Opamp { inp: usize, inn: usize, out: usize, vp: usize, vn: usize, br: usize },
    Ldo { vin: usize, vout: usize, gnd: usize, vset: f64, br: usize },
    Timer { gnd: usize, trig: usize, out: usize, reset: usize, ctrl: usize, thr: usize, dis: usize, vcc: usize },
}

/// A circuit ready to simulate. Node 0 is ground.
pub struct Circuit {
    nodes: Vec<String>,
    els: Vec<El>,
    /// owning part of each element
    owner: Vec<usize>,
    nbr: usize,
    /// 555 latch states, one per Timer element (by element index)
    latch: Vec<bool>,
    pub skipped: Vec<String>,
}

impl Circuit {
    fn size(&self) -> usize {
        self.nodes.len() - 1 + self.nbr
    }
    fn row(&self, node: usize) -> Option<usize> {
        if node == 0 {
            None
        } else {
            Some(node - 1)
        }
    }
    fn brow(&self, br: usize) -> usize {
        self.nodes.len() - 1 + br
    }
    pub fn node_names(&self) -> &[String] {
        &self.nodes
    }
}

/// Build the circuit from a design. Fails when a part's simulation parameters are invalid.
pub fn build(d: &Design) -> Result<Circuit, String> {
    // node per net; nets marked ground (or named GND) are node 0
    let mut node_of = vec![0usize; d.nets.len()];
    let mut nodes = vec!["0".to_string()];
    for (i, n) in d.nets.iter().enumerate() {
        if n.ground || n.name == "GND" {
            node_of[i] = 0;
        } else {
            node_of[i] = nodes.len();
            nodes.push(n.name.clone());
        }
    }
    let mut c = Circuit { nodes, els: Vec::new(), owner: Vec::new(), nbr: 0, latch: Vec::new(), skipped: Vec::new() };
    let mut floating = 0usize;
    for (pi, p) in d.parts.iter().enumerate() {
        // node of a pin by name; unconnected pins get their own floating node
        let mut pin = |name: &str| -> usize {
            let k = p.pin_index(name);
            match k.and_then(|k| d.pin_net[pi][k]) {
                Some(n) => node_of[n],
                None => {
                    floating += 1;
                    c.nodes.push(format!("{}.{}#{}", p.refdes, name, floating));
                    c.nodes.len() - 1
                }
            }
        };
        let mut els: Vec<El> = Vec::new();
        match p.ty.sim {
            Kind::R => {
                let r = p.value.unwrap_or(0.0);
                if r <= 0.0 {
                    return Err(format!("{}: resistance must be above zero", p.refdes));
                }
                els.push(El::R { a: pin("1"), b: pin("2"), g: 1.0 / r });
            }
            Kind::C => {
                let (a, b) = if p.ty.name == "CP" { ("+", "-") } else { ("1", "2") };
                els.push(El::C { a: pin(a), b: pin(b), c: p.value.unwrap_or(0.0) });
            }
            Kind::L => {
                els.push(El::L { a: pin("1"), b: pin("2"), l: p.value.unwrap_or(0.0), br: 0 });
            }
            Kind::Diode => {
                els.push(El::D { a: pin("A"), k: pin("K"), is: 1e-14, n: 1.0, bv: p.param_f64("zener") });
            }
            Kind::Led => {
                let color = if p.value_text.is_empty() { "red".to_string() } else { p.value_text.clone() };
                els.push(El::D { a: pin("A"), k: pin("K"), is: led_is(led_vf(&color)), n: 2.0, bv: None });
            }
            Kind::Npn | Kind::Pnp => els.push(El::Bjt { c: pin("C"), b: pin("B"), e: pin("E"), pnp: p.ty.sim == Kind::Pnp }),
            Kind::Nmos | Kind::Pmos => els.push(El::Mos { d: pin("D"), g: pin("G"), s: pin("S"), pmos: p.ty.sim == Kind::Pmos }),
            Kind::Opamp => els.push(El::Opamp { inp: pin("IN+"), inn: pin("IN-"), out: pin("OUT"), vp: pin("V+"), vn: pin("V-"), br: 0 }),
            Kind::DualOpamp => {
                els.push(El::Opamp { inp: pin("INA+"), inn: pin("INA-"), out: pin("OUTA"), vp: pin("V+"), vn: pin("V-"), br: 0 });
                els.push(El::Opamp { inp: pin("INB+"), inn: pin("INB-"), out: pin("OUTB"), vp: pin("V+"), vn: pin("V-"), br: 0 });
            }
            Kind::Ldo => els.push(El::Ldo { vin: pin("VIN"), vout: pin("VOUT"), gnd: pin("GND"), vset: p.value.unwrap_or(3.3), br: 0 }),
            Kind::Ne555 => els.push(El::Timer {
                gnd: pin("GND"),
                trig: pin("TRIG"),
                out: pin("OUT"),
                reset: pin("RESET"),
                ctrl: pin("CTRL"),
                thr: pin("THR"),
                dis: pin("DIS"),
                vcc: pin("VCC"),
            }),
            Kind::VSrc => {
                let src = if let Some(raw) = p.param("pulse") {
                    let v = parse_src(raw, 2).map_err(|e| format!("{}: pulse {}", p.refdes, e))?;
                    let g = |i: usize, dflt: f64| v.get(i).cloned().unwrap_or(dflt);
                    Src::Pulse { v1: v[0], v2: v[1], td: g(2, 0.0), tr: g(3, 1e-9), tf: g(4, 1e-9), pw: g(5, f64::INFINITY), per: g(6, 0.0) }
                } else if let Some(raw) = p.param("sin") {
                    let v = parse_src(raw, 3).map_err(|e| format!("{}: sin {}", p.refdes, e))?;
                    Src::Sin { off: v[0], amp: v[1], freq: v[2] }
                } else {
                    Src::Dc(p.value.unwrap_or(0.0))
                };
                els.push(El::V { a: pin("+"), b: pin("-"), src, br: 0 });
            }
            Kind::ISrc => els.push(El::I { a: pin("+"), b: pin("-"), src: Src::Dc(p.value.unwrap_or(0.0)) }),
            Kind::Switch => {}
            Kind::None => {
                if !p.is_mechanical() && p.ty.cat != crate::library::Category::Connector {
                    c.skipped.push(format!("{} ({})", p.refdes, p.type_name));
                }
            }
        }
        for mut e in els {
            match &mut e {
                El::L { br, .. } | El::V { br, .. } | El::Opamp { br, .. } | El::Ldo { br, .. } => {
                    *br = c.nbr;
                    c.nbr += 1;
                }
                _ => {}
            }
            c.els.push(e);
            c.owner.push(pi);
        }
    }
    c.latch = vec![true; c.els.len()];
    Ok(c)
}

// ------------------------------------------------------------------ linear algebra

struct Sys {
    n: usize,
    a: Vec<f64>,
    b: Vec<f64>,
}

impl Sys {
    fn new(n: usize) -> Sys {
        Sys { n, a: vec![0.0; n * n], b: vec![0.0; n] }
    }
    fn add(&mut self, r: Option<usize>, c: Option<usize>, v: f64) {
        if let (Some(r), Some(c)) = (r, c) {
            self.a[r * self.n + c] += v;
        }
    }
    fn rhs(&mut self, r: Option<usize>, v: f64) {
        if let Some(r) = r {
            self.b[r] += v;
        }
    }
    /// Gaussian elimination with partial pivoting.
    fn solve(mut self) -> Option<Vec<f64>> {
        let n = self.n;
        for col in 0..n {
            let mut piv = col;
            let mut best = self.a[col * n + col].abs();
            for r in col + 1..n {
                let v = self.a[r * n + col].abs();
                if v > best {
                    best = v;
                    piv = r;
                }
            }
            if best < 1e-30 {
                return None;
            }
            if piv != col {
                for k in 0..n {
                    self.a.swap(col * n + k, piv * n + k);
                }
                self.b.swap(col, piv);
            }
            let d = self.a[col * n + col];
            for r in col + 1..n {
                let f = self.a[r * n + col] / d;
                if f == 0.0 {
                    continue;
                }
                for k in col..n {
                    self.a[r * n + k] -= f * self.a[col * n + k];
                }
                self.b[r] -= f * self.b[col];
            }
        }
        let mut x = vec![0.0; n];
        for r in (0..n).rev() {
            let row = &self.a[r * n + r + 1..r * n + n];
            let s: f64 = self.b[r] - row.iter().zip(&x[r + 1..]).map(|(a, v)| a * v).sum::<f64>();
            x[r] = s / self.a[r * n + r];
        }
        if x.iter().all(|v| v.is_finite()) {
            Some(x)
        } else {
            None
        }
    }
}

// ------------------------------------------------------------------ device equations

/// Diode current and conductance with breakdown.
fn diode(v: f64, is: f64, n: f64, bv: Option<f64>) -> (f64, f64) {
    let nvt = n * VT;
    let ex = (v / nvt).min(80.0).exp();
    let mut i = is * (ex - 1.0);
    let mut g = is * ex / nvt;
    if let Some(bv) = bv {
        let eb = ((-v - bv) / VT).min(80.0).exp();
        i -= 1e-3 * eb;
        g += 1e-3 * eb / VT;
    }
    (i + GMIN * v, g + GMIN)
}

/// SPICE-style junction voltage limiting.
fn limit(vnew: f64, vold: f64, nvt: f64, vcrit: f64) -> f64 {
    if vnew > vcrit && (vnew - vold).abs() > 2.0 * nvt {
        if vold > 0.0 {
            let arg = 1.0 + (vnew - vold) / nvt;
            if arg > 0.0 {
                vold + nvt * arg.ln()
            } else {
                vcrit
            }
        } else {
            nvt * (vnew / nvt).ln()
        }
    } else {
        vnew
    }
}

/// Smooth limit of `x` to [lo, hi] (softplus corners of width w).
fn soft_clamp(x: f64, lo: f64, hi: f64, w: f64) -> (f64, f64) {
    // returns value and derivative
    let sp = |z: f64| -> (f64, f64) {
        if z > 30.0 {
            (z, 1.0)
        } else if z < -30.0 {
            (z.exp(), z.exp())
        } else {
            let e = z.exp();
            ((1.0 + e).ln(), e / (1.0 + e))
        }
    };
    // lower: lo + w*sp((x-lo)/w); upper: hi - w*sp((hi-y)/w)
    let (a, da) = sp((x - lo) / w);
    let y = lo + w * a;
    let (b, db) = sp((hi - y) / w);
    (hi - w * b, db * da)
}

/// Integration mode for one solve.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Dc,
    /// step size, trapezoidal (true) or backward Euler (false)
    Tran(f64, bool),
}

/// State carried between time points.
#[derive(Clone)]
struct State {
    x: Vec<f64>,
    /// capacitor current per element (index by element), inductor voltage per element
    hist: Vec<f64>,
}

struct Ctx<'a> {
    c: &'a Circuit,
    t: f64,
    mode: Mode,
    prev: Option<&'a State>,
    /// scale for independent sources (source stepping)
    scale: f64,
    gshunt: f64,
}

fn v_of(_c: &Circuit, x: &[f64], node: usize) -> f64 {
    if node == 0 {
        0.0
    } else {
        x[node - 1]
    }
}

/// Stamp a nonlinear current I(v) leaving node `p` and entering node `q`, linearised as
/// I0 + sum g_k (v_k - v_k0) over controlling node pairs.
fn stamp_current(s: &mut Sys, c: &Circuit, p: usize, q: usize, i0: f64, ctl: &[(usize, usize, f64, f64)]) {
    // ctl: (node+, node-, g, v0)
    let mut ieq = i0;
    for &(cp, cn, g, v0) in ctl {
        s.add(c.row(p), c.row(cp), g);
        s.add(c.row(p), c.row(cn), -g);
        s.add(c.row(q), c.row(cp), -g);
        s.add(c.row(q), c.row(cn), g);
        ieq -= g * v0;
    }
    s.rhs(c.row(p), -ieq);
    s.rhs(c.row(q), ieq);
}

fn stamp_g(s: &mut Sys, c: &Circuit, a: usize, b: usize, g: f64) {
    s.add(c.row(a), c.row(a), g);
    s.add(c.row(b), c.row(b), g);
    s.add(c.row(a), c.row(b), -g);
    s.add(c.row(b), c.row(a), -g);
}

fn assemble(ctx: &Ctx, x: &[f64], jv: &mut [f64]) -> Sys {
    let c = ctx.c;
    let mut s = Sys::new(c.size());
    let v = |n: usize| v_of(c, x, n);
    for i in 0..c.nodes.len() - 1 {
        s.a[i * s.n + i] += GMIN + ctx.gshunt;
    }
    for (ei, e) in c.els.iter().enumerate() {
        match e {
            El::R { a, b, g } => stamp_g(&mut s, c, *a, *b, *g),
            El::C { a, b, c: cap } => {
                if let (Mode::Tran(h, trap), Some(prev)) = (ctx.mode, ctx.prev) {
                    let vp = v_of(c, &prev.x, *a) - v_of(c, &prev.x, *b);
                    let (geq, ieq) = if trap { (2.0 * cap / h, -(2.0 * cap / h) * vp - prev.hist[ei]) } else { (cap / h, -(cap / h) * vp) };
                    stamp_g(&mut s, c, *a, *b, geq);
                    s.rhs(c.row(*a), -ieq);
                    s.rhs(c.row(*b), ieq);
                }
            }
            El::L { a, b, l, br } => {
                let r = Some(c.brow(*br));
                s.add(c.row(*a), r, 1.0);
                s.add(c.row(*b), r, -1.0);
                s.add(r, c.row(*a), 1.0);
                s.add(r, c.row(*b), -1.0);
                if let (Mode::Tran(h, trap), Some(prev)) = (ctx.mode, ctx.prev) {
                    let ip = prev.x[c.brow(*br)];
                    if trap {
                        s.add(r, r, -2.0 * l / h);
                        s.rhs(r, -2.0 * l / h * ip - prev.hist[ei]);
                    } else {
                        s.add(r, r, -l / h);
                        s.rhs(r, -l / h * ip);
                    }
                }
            }
            El::V { a, b, src, br } => {
                let r = Some(c.brow(*br));
                s.add(c.row(*a), r, 1.0);
                s.add(c.row(*b), r, -1.0);
                s.add(r, c.row(*a), 1.0);
                s.add(r, c.row(*b), -1.0);
                s.rhs(r, src.at(ctx.t) * ctx.scale);
            }
            El::I { a, b, src } => {
                let i = src.at(ctx.t) * ctx.scale;
                s.rhs(c.row(*a), -i);
                s.rhs(c.row(*b), i);
            }
            El::D { a, k, is, n, bv } => {
                let nvt = n * VT;
                let vcrit = nvt * (nvt / (std::f64::consts::SQRT_2 * is)).ln();
                let vd = limit(v(*a) - v(*k), jv[ei], nvt, vcrit);
                jv[ei] = vd;
                let (i, g) = diode(vd, *is, *n, *bv);
                stamp_current(&mut s, c, *a, *k, i, &[(*a, *k, g, vd)]);
            }
            El::Bjt { c: cn, b, e: en, pnp } => {
                let sg = if *pnp { -1.0 } else { 1.0 };
                let is = 1e-14;
                let (bf, brr) = (100.0, 1.0);
                let vcrit = VT * (VT / (std::f64::consts::SQRT_2 * is)).ln();
                let vbe = limit(sg * (v(*b) - v(*en)), jv[ei], VT, vcrit);
                jv[ei] = vbe;
                let vbc = (sg * (v(*b) - v(*cn))).min(vbe + 1.0);
                let ebe = (vbe / VT).min(80.0).exp();
                let ebc = (vbc / VT).min(80.0).exp();
                let it = is * (ebe - ebc);
                let ib = is / bf * (ebe - 1.0) + is / brr * (ebc - 1.0);
                let ic = it - is / brr * (ebc - 1.0);
                let gbe = is * ebe / VT;
                let gbc = is * ebc / VT;
                // derivatives wrt vbe and vbc
                let dic_dbe = gbe;
                let dic_dbc = -gbc - gbc / brr;
                let dib_dbe = gbe / bf;
                let dib_dbc = gbc / brr;
                // collector current flows into C (leaves node C into the device) for NPN
                let (bb, ee, cc) = (*b, *en, *cn);
                let ctl = |dbe: f64, dbc: f64| -> [(usize, usize, f64, f64); 2] {
                    if *pnp {
                        // voltages are negated: vbe = v(e) - v(b)
                        [(ee, bb, dbe, vbe), (cc, bb, dbc, vbc)]
                    } else {
                        [(bb, ee, dbe, vbe), (bb, cc, dbc, vbc)]
                    }
                };
                let (ic_s, ib_s) = (sg * ic, sg * ib);
                let c1 = ctl(sg * dic_dbe, sg * dic_dbc);
                stamp_current(&mut s, c, cc, ee, ic_s, &c1);
                let c2 = ctl(sg * dib_dbe, sg * dib_dbc);
                stamp_current(&mut s, c, bb, ee, ib_s, &c2);
                stamp_g(&mut s, c, bb, ee, GMIN);
                stamp_g(&mut s, c, bb, cc, GMIN);
            }
            El::Mos { d, g, s: sn, pmos } => {
                let sg = if *pmos { -1.0 } else { 1.0 };
                let (vto, kp, lambda) = (1.5, 1.0, 0.01);
                let (mut dd, mut ss) = (*d, *sn);
                if sg * (v(dd) - v(ss)) < 0.0 {
                    std::mem::swap(&mut dd, &mut ss);
                }
                let vgs = sg * (v(*g) - v(ss));
                let vds = sg * (v(dd) - v(ss));
                let vov = vgs - vto;
                let (id, gm, gds) = if vov <= 0.0 {
                    (0.0, 0.0, 0.0)
                } else if vds < vov {
                    let id = kp * (vov * vds - vds * vds / 2.0) * (1.0 + lambda * vds);
                    let gm = kp * vds * (1.0 + lambda * vds);
                    let gds = kp * (vov - vds) * (1.0 + lambda * vds) + kp * (vov * vds - vds * vds / 2.0) * lambda;
                    (id, gm, gds)
                } else {
                    let id = kp / 2.0 * vov * vov * (1.0 + lambda * vds);
                    (id, kp * vov * (1.0 + lambda * vds), kp / 2.0 * vov * vov * lambda)
                };
                // NMOS: current from drain to source, controlled by v(g)-v(s) and v(d)-v(s);
                // PMOS: from source to drain, controlled by v(s)-v(g) and v(s)-v(d)
                if *pmos {
                    stamp_current(&mut s, c, ss, dd, id, &[(ss, *g, gm, vgs), (ss, dd, gds, vds)]);
                } else {
                    stamp_current(&mut s, c, dd, ss, id, &[(*g, ss, gm, vgs), (dd, ss, gds, vds)]);
                }
                stamp_g(&mut s, c, dd, ss, GMIN);
            }
            El::Opamp { inp, inn, out, vp, vn, br } => {
                // V(out) = clamp(A * (v+ - v-), rails); the branch carries the output current
                let r = Some(c.brow(*br));
                s.add(c.row(*out), r, 1.0);
                s.add(r, c.row(*out), 1.0);
                let a = 1e5;
                let (lo, hi) = (v(*vn), v(*vp));
                let (lo, hi) = if hi - lo < 0.1 { (lo - 15.0, lo + 15.0) } else { (lo, hi) };
                let vin = v(*inp) - v(*inn);
                let (y, dy) = soft_clamp(a * vin, lo, hi, 0.02);
                // V(out) - dy*a*(vin) = y - dy*a*vin0
                s.add(r, c.row(*inp), -dy * a);
                s.add(r, c.row(*inn), dy * a);
                s.rhs(r, y - dy * a * vin);
            }
            El::Ldo { vin, vout, gnd, vset, br } => {
                // current from VIN to VOUT; V(out)-V(gnd) = min(V(in)-V(gnd)-0.3, vset) >= 0
                let r = Some(c.brow(*br));
                s.add(c.row(*vin), r, 1.0);
                s.add(c.row(*vout), r, -1.0);
                let vi = v(*vin) - v(*gnd);
                let (y, dy) = soft_clamp(vi - 0.3, 0.0, *vset, 0.01);
                s.add(r, c.row(*vout), 1.0);
                s.add(r, c.row(*gnd), -1.0);
                s.add(r, c.row(*vin), -dy);
                s.add(r, c.row(*gnd), dy);
                s.rhs(r, y - dy * vi);
                // quiescent current and a weak input load keep VIN defined
                stamp_g(&mut s, c, *vin, *gnd, 1e-6);
            }
            El::Timer { gnd, out, ctrl, dis, vcc, .. } => {
                // internal divider: VCC -5k- CTRL -10k- GND
                stamp_g(&mut s, c, *vcc, *ctrl, 1.0 / 5e3);
                stamp_g(&mut s, c, *ctrl, *gnd, 1.0 / 10e3);
                let q = c.latch[ei];
                // output: 10 ohm to (VCC - 1.5 V) when high, to GND when low
                let go = 0.1;
                stamp_g(&mut s, c, *out, *gnd, go);
                if q {
                    // current go*(V(vcc)-V(gnd)-1.5) into OUT
                    s.add(c.row(*out), c.row(*vcc), -go);
                    s.add(c.row(*out), c.row(*gnd), go);
                    s.rhs(c.row(*out), -go * 1.5);
                    s.add(c.row(*gnd), c.row(*vcc), go);
                    s.add(c.row(*gnd), c.row(*gnd), -go);
                    s.rhs(c.row(*gnd), go * 1.5);
                }
                stamp_g(&mut s, c, *dis, *gnd, if q { 1e-9 } else { 1.0 / 20.0 });
            }
        }
    }
    s
}

/// Newton-Raphson solve at one time point.
fn newton(ctx: &Ctx, x0: &[f64], jv: &mut [f64]) -> Option<Vec<f64>> {
    let mut x = x0.to_vec();
    let nn = ctx.c.nodes.len() - 1;
    for _ in 0..150 {
        let before = jv.to_vec();
        let s = assemble(ctx, &x, jv);
        let xn = s.solve()?;
        // a junction voltage still being limited means the solution is not settled yet, even if
        // the node voltages did not move (a diode switching on behind a large step)
        let mut done = jv.iter().zip(&before).all(|(a, b)| (a - b).abs() <= 1e-9 + 1e-6 * a.abs());
        let mut next = xn.clone();
        for i in 0..xn.len() {
            let mut dx = xn[i] - x[i];
            if i < nn && dx.abs() > 2.0 {
                // damp large node-voltage moves
                dx = 2.0 * dx.signum();
                done = false;
            }
            next[i] = x[i] + dx;
            let tol = if i < nn { 1e-6 + 1e-6 * xn[i].abs() } else { 1e-9 + 1e-6 * xn[i].abs() };
            if (xn[i] - x[i]).abs() > tol {
                done = false;
            }
        }
        x = next;
        if done {
            return Some(x);
        }
    }
    None
}

fn update_latches(c: &mut Circuit, x: &[f64]) -> bool {
    let mut changed = false;
    for (ei, e) in c.els.iter().enumerate() {
        if let El::Timer { gnd, trig, reset, ctrl, thr, vcc, .. } = e {
            let v = |n: usize| v_of(c, x, n);
            let g = v(*gnd);
            let upper = v(*ctrl) - g;
            let lower = upper / 2.0;
            let mut q = c.latch[ei];
            // an unconnected RESET floats high
            let rs = v(*reset) - g;
            let reset_low = rs < 0.7 && (v(*vcc) - g) > 0.7 && reset_connected(c, *reset);
            if reset_low {
                q = false;
            } else if v(*trig) - g < lower {
                q = true;
            } else if v(*thr) - g > upper {
                q = false;
            }
            if q != c.latch[ei] {
                changed = true;
            }
            c.latch[ei] = q;
        }
    }
    let _ = c.size();
    changed
}

fn reset_connected(c: &Circuit, node: usize) -> bool {
    node == 0 || !c.nodes[node].contains('#')
}

/// DC operating point (with gmin and source stepping as fallbacks).
fn dc(c: &mut Circuit) -> Result<Vec<f64>, String> {
    dc_jv(c).map(|r| r.0)
}

/// Operating point and the junction voltages it settled at.
fn dc_jv(c: &mut Circuit) -> Result<(Vec<f64>, Vec<f64>), String> {
    let n = c.size();
    let mut jv = vec![0.0; c.els.len()];
    let mut x = vec![0.0; n];
    for _ in 0..12 {
        x = solve_dc(c, &x, &mut jv)?;
        if !update_latches(c, &x) {
            return Ok((x, jv));
        }
    }
    Ok((x, jv))
}

fn solve_dc(c: &Circuit, x0: &[f64], jv: &mut [f64]) -> Result<Vec<f64>, String> {
    let ctx = |scale: f64, gshunt: f64| Ctx { c, t: 0.0, mode: Mode::Dc, prev: None, scale, gshunt };
    if let Some(x) = newton(&ctx(1.0, 0.0), x0, jv) {
        return Ok(x);
    }
    // gmin stepping
    let mut x = x0.to_vec();
    let mut ok = true;
    for k in 0..=10 {
        let g = 10f64.powi(-2 - k);
        match newton(&ctx(1.0, g), &x, jv) {
            Some(nx) => x = nx,
            None => {
                ok = false;
                break;
            }
        }
    }
    if ok {
        if let Some(nx) = newton(&ctx(1.0, 0.0), &x, jv) {
            return Ok(nx);
        }
    }
    // source stepping
    let mut x = vec![0.0; x0.len()];
    for k in 1..=20 {
        match newton(&ctx(k as f64 / 20.0, 0.0), &x, jv) {
            Some(nx) => x = nx,
            None => return Err("the DC operating point did not converge".into()),
        }
    }
    Ok(x)
}

/// Element currents for the history terms and probes: capacitor current, inductor voltage.
fn history(c: &Circuit, x: &[f64], prev: Option<&State>, mode: Mode) -> Vec<f64> {
    let mut h = vec![0.0; c.els.len()];
    for (ei, e) in c.els.iter().enumerate() {
        match e {
            El::C { a, b, c: cap } => {
                if let (Mode::Tran(dt, trap), Some(p)) = (mode, prev) {
                    let v = v_of(c, x, *a) - v_of(c, x, *b);
                    let vp = v_of(c, &p.x, *a) - v_of(c, &p.x, *b);
                    h[ei] = if trap { 2.0 * cap / dt * (v - vp) - p.hist[ei] } else { cap / dt * (v - vp) };
                }
            }
            El::L { a, b, .. } => {
                h[ei] = v_of(c, x, *a) - v_of(c, x, *b);
            }
            _ => {}
        }
    }
    h
}

/// Result of a simulation.
pub struct SimResult {
    /// signal names ("V(OUT)", "I(R1)")
    pub names: Vec<String>,
    /// time points (a single 0 for the operating point)
    pub t: Vec<f64>,
    /// one row per time point
    pub rows: Vec<Vec<f64>>,
    pub kind: SimKind,
    pub skipped: Vec<String>,
}

/// What to record.
#[derive(Clone, Debug)]
pub enum Signal {
    V(usize),
    I(usize),
}

fn current_of(c: &Circuit, st: &State, part: usize) -> Option<f64> {
    let x = &st.x;
    for (ei, e) in c.els.iter().enumerate() {
        if c.owner[ei] != part {
            continue;
        }
        let v = |n: usize| v_of(c, x, n);
        return Some(match e {
            El::R { a, b, g } => (v(*a) - v(*b)) * g,
            El::C { .. } => st.hist[ei],
            El::L { br, .. } | El::V { br, .. } => x[c.brow(*br)],
            El::I { src, .. } => src.at(0.0),
            El::D { a, k, is, n, bv } => diode(v(*a) - v(*k), *is, *n, *bv).0,
            El::Ldo { br, .. } => x[c.brow(*br)],
            _ => return None,
        });
    }
    None
}

fn record(c: &Circuit, st: &State, sigs: &[(Signal, usize)]) -> Vec<f64> {
    sigs.iter()
        .map(|(s, node)| match s {
            Signal::V(_) => v_of(c, &st.x, *node),
            Signal::I(p) => current_of(c, st, *p).unwrap_or(f64::NAN),
        })
        .collect()
}

/// Run the design's first `sim` statement.
pub fn run(d: &Design) -> Result<SimResult, String> {
    let cmd = d.sims.first().ok_or("the design has no `sim` statement: add `sim op`, `sim tran 10m step=10u` or `sim ac 10 100k`")?;
    run_cmd(d, cmd)
}

/// Run every `sim` statement in order (stops at the first failure).
pub fn run_all(d: &Design) -> Result<Vec<SimResult>, String> {
    if d.sims.is_empty() {
        run(d)?;
    }
    d.sims.iter().map(|cmd| run_cmd(d, cmd)).collect()
}

fn run_cmd(d: &Design, cmd: &crate::model::SimCmd) -> Result<SimResult, String> {
    let mut c = build(d)?;
    // signals: probes, or every named non-ground net
    let mut sigs: Vec<(Signal, usize, String)> = Vec::new();
    let node_index = |c: &Circuit, net: usize| -> usize { c.nodes.iter().position(|n| n == &d.nets[net].name).unwrap_or(0) };
    if d.probes.is_empty() {
        for (i, n) in d.nets.iter().enumerate() {
            let ni = node_index(&c, i);
            if ni != 0 {
                sigs.push((Signal::V(i), ni, format!("V({})", n.name)));
            }
        }
    } else {
        for (p, _) in &d.probes {
            match p {
                Probe::V(n) => sigs.push((Signal::V(*n), node_index(&c, *n), format!("V({})", d.nets[*n].name))),
                Probe::I(part) => {
                    if !c
                        .owner
                        .iter()
                        .enumerate()
                        .any(|(ei, o)| *o == *part && !matches!(c.els[ei], El::Bjt { .. } | El::Mos { .. } | El::Opamp { .. } | El::Timer { .. }))
                    {
                        return Err(format!("I({}): current probes work on R, C, L, D, LED, LDO and V/I sources", d.parts[*part].refdes));
                    }
                    sigs.push((Signal::I(*part), 0, format!("I({})", d.parts[*part].refdes)));
                }
            }
        }
    }
    let rec: Vec<(Signal, usize)> = sigs.iter().map(|s| (s.0.clone(), s.1)).collect();
    let names: Vec<String> = sigs.iter().map(|s| s.2.clone()).collect();
    match cmd.kind {
        SimKind::Op => {
            let x = dc(&mut c)?;
            let st = State { hist: history(&c, &x, None, Mode::Dc), x };
            Ok(SimResult { names, t: vec![0.0], rows: vec![record(&c, &st, &rec)], kind: cmd.kind.clone(), skipped: c.skipped.clone() })
        }
        SimKind::Tran { stop, step, ic_zero } => {
            if stop <= 0.0 || step <= 0.0 || stop / step > 2e6 {
                return Err("sim tran: needs stop > 0 and step > 0 with at most 2 million steps".into());
            }
            let x0 = if ic_zero {
                // all capacitors discharged, inductors without current: a backward Euler step
                // from zero is the start
                vec![0.0; c.size()]
            } else {
                dc(&mut c)?
            };
            let mut st = State { hist: vec![0.0; c.els.len()], x: x0 };
            if !ic_zero {
                st.hist = history(&c, &st.x, None, Mode::Dc);
            }
            let mut corners: Vec<f64> = Vec::new();
            for e in &c.els {
                if let El::V { src, .. } = e {
                    corners.extend(src.corners(stop));
                }
            }
            corners.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mut t = 0.0;
            let mut ts = vec![0.0];
            let mut rows = vec![record(&c, &st, &rec)];
            let mut jv = vec![0.0; c.els.len()];
            let mut first = true;
            let nsteps = (stop / step).round() as usize;
            let mut ci = 0;
            for k in 1..=nsteps {
                let target = (k as f64 * step).min(stop);
                // walk to the target, landing on waveform corners
                while t < target - step * 1e-9 {
                    while ci < corners.len() && corners[ci] <= t + step * 1e-9 {
                        ci += 1;
                    }
                    let mut next = target;
                    if ci < corners.len() && corners[ci] < target - step * 1e-9 {
                        next = corners[ci];
                    }
                    let mut h = next - t;
                    let mut tries = 0;
                    loop {
                        let mode = Mode::Tran(h, !first);
                        let ctx = Ctx { c: &c, t: t + h, mode, prev: Some(&st), scale: 1.0, gshunt: 0.0 };
                        match newton(&ctx, &st.x, &mut jv) {
                            Some(x) => {
                                let hist = history(&c, &x, Some(&st), mode);
                                st = State { x, hist };
                                t += h;
                                first = false;
                                break;
                            }
                            None => {
                                tries += 1;
                                if tries > 12 {
                                    return Err(format!("transient analysis did not converge at t = {}", crate::units::fmt_si(t, "s")));
                                }
                                h /= 4.0;
                            }
                        }
                    }
                    if update_latches(&mut c, &st.x) {
                        // restart integration cleanly after a switching event
                        first = true;
                    }
                }
                ts.push(t);
                rows.push(record(&c, &st, &rec));
            }
            Ok(SimResult { names, t: ts, rows, kind: cmd.kind.clone(), skipped: c.skipped.clone() })
        }
        SimKind::Ac { start, stop, points } => {
            let (freqs, vals) = ac_sweep(d, &mut c, start, stop, points, &rec)?;
            let mut out_names = Vec::new();
            for n in &names {
                out_names.push(format!("{} dB", n));
                out_names.push(format!("{} deg", n));
            }
            let mut rows: Vec<Vec<f64>> = vec![Vec::new(); freqs.len()];
            for s in 0..rec.len() {
                let mut prev: Option<f64> = None;
                for (row, v) in rows.iter_mut().zip(&vals) {
                    let z = v[s];
                    let mut ph = z.1.atan2(z.0).to_degrees();
                    // unwrap so the phase curve stays continuous
                    if let Some(p) = prev {
                        while ph - p > 180.0 {
                            ph -= 360.0;
                        }
                        while ph - p < -180.0 {
                            ph += 360.0;
                        }
                    }
                    prev = Some(ph);
                    row.push(20.0 * z.0.hypot(z.1).max(1e-30).log10());
                    row.push(ph);
                }
            }
            Ok(SimResult { names: out_names, t: freqs, rows, kind: cmd.kind.clone(), skipped: c.skipped.clone() })
        }
    }
}

// ------------------------------------------------------------------ AC analysis

type Cx = (f64, f64);

fn cmul(a: Cx, b: Cx) -> Cx {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn cdiv(a: Cx, b: Cx) -> Cx {
    let d = b.0 * b.0 + b.1 * b.1;
    ((a.0 * b.0 + a.1 * b.1) / d, (a.1 * b.0 - a.0 * b.1) / d)
}

/// Complex Gaussian elimination with partial pivoting.
fn csolve(n: usize, mut a: Vec<Cx>, mut b: Vec<Cx>) -> Option<Vec<Cx>> {
    let abs = |z: Cx| z.0.hypot(z.1);
    for col in 0..n {
        let piv = (col..n).max_by(|&i, &j| abs(a[i * n + col]).partial_cmp(&abs(a[j * n + col])).unwrap())?;
        if abs(a[piv * n + col]) < 1e-30 {
            return None;
        }
        if piv != col {
            for k in 0..n {
                a.swap(col * n + k, piv * n + k);
            }
            b.swap(col, piv);
        }
        let p = a[col * n + col];
        for r in col + 1..n {
            let f = cdiv(a[r * n + col], p);
            if f == (0.0, 0.0) {
                continue;
            }
            for k in col..n {
                let m = cmul(f, a[col * n + k]);
                a[r * n + k].0 -= m.0;
                a[r * n + k].1 -= m.1;
            }
            let m = cmul(f, b[col]);
            b[r].0 -= m.0;
            b[r].1 -= m.1;
        }
    }
    let mut x = vec![(0.0, 0.0); n];
    for r in (0..n).rev() {
        let mut s = b[r];
        for k in r + 1..n {
            let m = cmul(a[r * n + k], x[k]);
            s.0 -= m.0;
            s.1 -= m.1;
        }
        x[r] = cdiv(s, a[r * n + r]);
    }
    Some(x)
}

/// Small-signal sweep around the DC operating point. The stimulus is every source with an
/// `ac=` amplitude; the nonlinear parts are linearised at the operating point (their Newton
/// Jacobian), capacitors and inductors get their admittance at each frequency.
fn ac_sweep(d: &Design, c: &mut Circuit, start: f64, stop: f64, points: usize, sigs: &[(Signal, usize)]) -> Result<(Vec<f64>, Vec<Vec<Cx>>), String> {
    let (x, mut jv) = dc_jv(c)?;
    let n = c.size();
    let ctx = Ctx { c, t: 0.0, mode: Mode::Dc, prev: None, scale: 1.0, gshunt: 0.0 };
    let g = assemble(&ctx, &x, &mut jv).a;
    let mut rhs = vec![(0.0, 0.0); n];
    let mut driven = false;
    for (ei, e) in c.els.iter().enumerate() {
        let amp = match d.parts[c.owner[ei]].param_f64("ac") {
            Some(a) => a,
            None => continue,
        };
        match e {
            El::V { br, .. } => rhs[c.brow(*br)].0 += amp,
            El::I { a, b, .. } => {
                if let Some(r) = c.row(*a) {
                    rhs[r].0 -= amp;
                }
                if let Some(r) = c.row(*b) {
                    rhs[r].0 += amp;
                }
            }
            _ => continue,
        }
        driven = true;
    }
    if !driven {
        return Err("sim ac: no source has an AC amplitude; add ac=1 to the input source, as in V2 = V(sin=\"2.5 1 1k\", ac=1)".into());
    }
    for (s, _) in sigs {
        if let Signal::I(p) = s {
            if !c.owner.iter().enumerate().any(|(ei, o)| o == p && matches!(c.els[ei], El::R { .. } | El::C { .. } | El::L { .. } | El::V { .. })) {
                return Err(format!("I({}): AC current probes work on R, C, L and V sources", d.parts[*p].refdes));
            }
        }
    }
    let decades = (stop / start).log10();
    let steps = (decades * points as f64 - 1e-9).ceil().max(1.0) as usize;
    let freqs: Vec<f64> = (0..=steps).map(|k| (start * 10f64.powf(k as f64 / points as f64)).min(stop)).collect();
    let mut out = Vec::with_capacity(freqs.len());
    for &f in &freqs {
        let w = 2.0 * std::f64::consts::PI * f;
        let mut y: Vec<Cx> = g.iter().map(|&v| (v, 0.0)).collect();
        for e in &c.els {
            match e {
                El::C { a, b, c: cap } => {
                    let b_ = w * cap;
                    for (p, q, sgn) in [(*a, *a, 1.0), (*b, *b, 1.0), (*a, *b, -1.0), (*b, *a, -1.0)] {
                        if let (Some(r), Some(k)) = (c.row(p), c.row(q)) {
                            y[r * n + k].1 += sgn * b_;
                        }
                    }
                }
                El::L { l, br, .. } => {
                    let r = c.brow(*br);
                    y[r * n + r].1 -= w * l;
                }
                _ => {}
            }
        }
        let xs = csolve(n, y, rhs.clone()).ok_or_else(|| format!("sim ac: the circuit has no solution at {}", crate::units::fmt_si(f, "Hz")))?;
        let v = |node: usize| if node == 0 { (0.0, 0.0) } else { xs[node - 1] };
        let row: Vec<Cx> = sigs
            .iter()
            .map(|(s, node)| match s {
                Signal::V(_) => v(*node),
                Signal::I(p) => {
                    let mut i = (0.0, 0.0);
                    for (ei, e) in c.els.iter().enumerate() {
                        if c.owner[ei] != *p {
                            continue;
                        }
                        let dv = |a: usize, b: usize| (v(a).0 - v(b).0, v(a).1 - v(b).1);
                        i = match e {
                            El::R { a, b, g } => {
                                let u = dv(*a, *b);
                                (u.0 * g, u.1 * g)
                            }
                            El::C { a, b, c: cap } => cmul((0.0, w * cap), dv(*a, *b)),
                            El::L { br, .. } | El::V { br, .. } => xs[c.brow(*br)],
                            _ => continue,
                        };
                        break;
                    }
                    i
                }
            })
            .collect();
        out.push(row);
    }
    Ok((freqs, out))
}

// ------------------------------------------------------------------ reporting

/// Text report: operating point values, or per-signal min / max / final for a transient run.
pub fn report(r: &SimResult) -> String {
    let mut s = String::new();
    let unit = |n: &str| if n.starts_with("I(") { "A" } else { "V" };
    match r.kind {
        SimKind::Op => {
            s.push_str("operating point\n");
            for (i, n) in r.names.iter().enumerate() {
                s.push_str(&format!("  {:<14} {}\n", n, crate::units::fmt_si(r.rows[0][i], unit(n))));
            }
        }
        SimKind::Tran { stop, .. } => {
            s.push_str(&format!("transient 0 to {}, {} points\n", crate::units::fmt_si(stop, "s"), r.t.len()));
            s.push_str(&format!("  {:<14} {:>10} {:>10} {:>10}\n", "signal", "min", "max", "final"));
            for (i, n) in r.names.iter().enumerate() {
                let col: Vec<f64> = r.rows.iter().map(|row| row[i]).collect();
                let mn = col.iter().cloned().fold(f64::INFINITY, f64::min);
                let mx = col.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                let u = unit(n);
                s.push_str(&format!(
                    "  {:<14} {:>10} {:>10} {:>10}\n",
                    n,
                    crate::units::fmt_si(mn, u),
                    crate::units::fmt_si(mx, u),
                    crate::units::fmt_si(*col.last().unwrap_or(&0.0), u)
                ));
            }
        }
        SimKind::Ac { start, stop, .. } => {
            s.push_str(&format!(
                "ac {} to {}, {} points
",
                crate::units::fmt_si(start, "Hz"),
                crate::units::fmt_si(stop, "Hz"),
                r.t.len()
            ));
            s.push_str(&format!(
                "  {:<14} {:>10} {:>18} {:>12} {:>10}
",
                "signal", "start", "peak", "-3 dB at", "phase"
            ));
            for k in 0..r.names.len() / 2 {
                let db: Vec<f64> = r.rows.iter().map(|row| row[2 * k]).collect();
                let ph: Vec<f64> = r.rows.iter().map(|row| row[2 * k + 1]).collect();
                let (pi, pk) = db.iter().cloned().enumerate().fold((0, f64::NEG_INFINITY), |m, (i, v)| if v > m.1 { (i, v) } else { m });
                let (corner, phase) = match ac_corner(&r.t, &db, &ph) {
                    Some((f, p)) => (crate::units::fmt_si(f, "Hz"), format!("{:.1} deg", p)),
                    None => ("none".into(), String::new()),
                };
                s.push_str(&format!(
                    "  {:<14} {:>10} {:>18} {:>12} {:>10}
",
                    r.names[2 * k].trim_end_matches(" dB"),
                    format!("{:.2} dB", if db[0].abs() < 0.005 { 0.0 } else { db[0] }),
                    format!("{:.2} dB at {}", if pk.abs() < 0.005 { 0.0 } else { pk }, crate::units::fmt_si(r.t[pi], "Hz")),
                    corner,
                    phase
                ));
            }
        }
    }
    if !r.skipped.is_empty() {
        s.push_str(&format!("not simulated (no model): {}\n", r.skipped.join(", ")));
    }
    s
}

/// First frequency where the magnitude falls 3 dB below its value at the start of the sweep,
/// interpolated on a log frequency axis, and the phase there.
pub fn ac_corner(f: &[f64], db: &[f64], ph: &[f64]) -> Option<(f64, f64)> {
    let target = db.first()? - 3.0103;
    for k in 1..f.len() {
        if db[k] <= target && db[k - 1] > target {
            let u = (db[k - 1] - target) / (db[k - 1] - db[k]);
            let lf = f[k - 1].log10() + u * (f[k].log10() - f[k - 1].log10());
            return Some((10f64.powf(lf), ph[k - 1] + u * (ph[k] - ph[k - 1])));
        }
    }
    None
}

pub fn csv(r: &SimResult) -> String {
    let mut s = String::from(if matches!(r.kind, SimKind::Ac { .. }) { "frequency" } else { "time" });
    for n in &r.names {
        s.push(',');
        s.push_str(n);
    }
    s.push('\n');
    for (t, row) in r.t.iter().zip(&r.rows) {
        s.push_str(&format!("{:.8e}", t));
        for v in row {
            s.push_str(&format!(",{:.8e}", v));
        }
        s.push('\n');
    }
    s
}

// ------------------------------------------------------------------ waveform plot

/// "Nice" axis ticks covering [lo, hi].
fn ticks(lo: f64, hi: f64, n: usize) -> Vec<f64> {
    let span = (hi - lo).max(1e-30);
    let raw = span / n as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| span / s <= n as f64 + 1.0).unwrap_or(10.0 * mag);
    let mut v = Vec::new();
    let mut t = (lo / step).ceil() * step;
    while t <= hi + step * 1e-9 {
        v.push(if t.abs() < step * 1e-9 { 0.0 } else { t });
        t += step;
    }
    v
}

const TRACE: [crate::draw::Rgb; 6] = [
    crate::draw::Rgb(0x1f, 0x5f, 0xd6),
    crate::draw::Rgb(0xc8, 0x1d, 0x25),
    crate::draw::Rgb(0x1a, 0x8a, 0x4a),
    crate::draw::Rgb(0x8a, 0x3f, 0xc0),
    crate::draw::Rgb(0xd0, 0x7a, 0x00),
    crate::draw::Rgb(0x00, 0x8b, 0x8b),
];

/// Bode plot of an AC sweep: magnitude and phase panels on a log frequency axis.
fn bode(r: &SimResult, title: &str) -> crate::draw::Canvas {
    use crate::draw::{Canvas, Rgb};
    use crate::font::Anchor;
    let (w, ph, left, top, gap) = (160.0, 40.0, 22.0, 16.0, 10.0);
    let nsig = (r.names.len() / 2).clamp(1, 6);
    let height = top + 2.0 * ph + gap + 8.0;
    let mut c = Canvas::new(0.0, 0.0, left + w + 6.0, height, Some(Rgb(0xff, 0xff, 0xff)));
    let (grid, minor, axis, text) = (Rgb(0xe4, 0xe6, 0xea), Rgb(0xf0, 0xf1, 0xf4), Rgb(0x55, 0x55, 0x55), Rgb(0x33, 0x33, 0x33));
    let f0 = r.t.first().cloned().unwrap_or(1.0).max(1e-30);
    let f1 = r.t.last().cloned().unwrap_or(10.0).max(f0 * 1.0001);
    let xs = |f: f64| left + (f.log10() - f0.log10()) / (f1.log10() - f0.log10()) * w;
    {
        let ly = c.layer("title", 1.0);
        ly.text(title, (left, 7.0), 3.4, Anchor::Start, text);
    }
    for (panel, (label, unit)) in [("magnitude", "dB"), ("phase", "deg")].iter().enumerate() {
        let y0 = top + panel as f64 * (ph + gap);
        let vals: Vec<f64> = r.rows.iter().flat_map(|row| (0..nsig).map(move |k| row[2 * k + panel])).filter(|v| v.is_finite() && *v > -300.0).collect();
        let mut lo = vals.iter().cloned().fold(f64::INFINITY, f64::min);
        let mut hi = vals.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        if !lo.is_finite() {
            lo = -1.0;
            hi = 1.0;
        }
        let pad = ((hi - lo) * 0.08).max(1.0);
        lo -= pad;
        hi += pad;
        let ys = |v: f64| y0 + ph - (v.max(lo) - lo) / (hi - lo) * ph;
        let ly = c.layer(&format!("panel-{}", panel), 1.0);
        let step_hint = if panel == 1 { [45.0, 90.0, 180.0].iter().cloned().find(|s| (hi - lo) / s <= 5.0) } else { None };
        let yt = match step_hint {
            Some(s) => {
                let mut v = Vec::new();
                let mut t = (lo / s).ceil() * s;
                while t <= hi {
                    v.push(t);
                    t += s;
                }
                v
            }
            None => ticks(lo, hi, 4),
        };
        for v in yt {
            ly.line((left, ys(v)), (left + w, ys(v)), 0.15, grid);
            ly.text(&crate::units::fmt_sig(v, 3), (left - 1.0, ys(v) + 0.8), 2.2, Anchor::End, axis);
        }
        let mut dec = 10f64.powf(f0.log10().floor());
        while dec <= f1 * 1.0001 {
            for m in 1..10 {
                let f = dec * m as f64;
                if f < f0 * 0.9999 || f > f1 * 1.0001 {
                    continue;
                }
                ly.line((xs(f), y0), (xs(f), y0 + ph), 0.15, if m == 1 { grid } else { minor });
                if m == 1 && panel == 1 {
                    ly.text(&crate::units::fmt_si(f, "Hz"), (xs(f), y0 + ph + 3.2), 2.2, Anchor::Middle, axis);
                }
            }
            dec *= 10.0;
        }
        ly.poly(vec![(left, y0), (left + w, y0), (left + w, y0 + ph), (left, y0 + ph), (left, y0)], 0.25, axis);
        let head = format!("{} ({})", label, unit);
        ly.text(&head, (left, y0 - 1.4), 2.4, Anchor::Start, text);
        let mut lx = left + crate::font::text_width(&head, 2.4) + 5.0;
        for k in 0..nsig {
            let pts: Vec<(f64, f64)> =
                r.t.iter().zip(&r.rows).filter(|(_, row)| row[2 * k + panel].is_finite()).map(|(f, row)| (xs(*f), ys(row[2 * k + panel]))).collect();
            ly.poly(pts, 0.35, TRACE[k % TRACE.len()]);
            if panel == 0 {
                let name = r.names[2 * k].trim_end_matches(" dB");
                ly.text(name, (lx, y0 - 1.4), 2.6, Anchor::Start, TRACE[k % TRACE.len()]);
                lx += crate::font::text_width(name, 2.6) + 4.0;
            }
        }
    }
    c
}

/// Waveforms: one panel per signal (at most six) on a shared time axis, or a Bode plot for an
/// AC sweep.
pub fn plot(r: &SimResult, title: &str) -> crate::draw::Canvas {
    if matches!(r.kind, SimKind::Ac { .. }) {
        return bode(r, title);
    }
    use crate::draw::{Canvas, Rgb};
    use crate::font::Anchor;
    let n = r.names.len().clamp(1, 6);
    let (w, ph, left, top) = (160.0, 32.0, 22.0, 16.0);
    let gap = 8.0;
    let height = top + n as f64 * (ph + gap) - gap + 7.0;
    let mut c = Canvas::new(0.0, 0.0, left + w + 6.0, height, Some(Rgb(0xff, 0xff, 0xff)));
    let grid = Rgb(0xe4, 0xe6, 0xea);
    let axis = Rgb(0x55, 0x55, 0x55);
    let text = Rgb(0x33, 0x33, 0x33);
    let t0 = *r.t.first().unwrap_or(&0.0);
    let t1 = r.t.last().cloned().unwrap_or(1.0).max(t0 + 1e-15);
    {
        let ly = c.layer("title", 1.0);
        ly.text(title, (left, 7.0), 3.4, Anchor::Start, text);
    }
    for (k, name) in r.names.iter().take(n).enumerate() {
        let y0 = top + k as f64 * (ph + gap);
        let col: Vec<f64> = r.rows.iter().map(|row| row[k]).collect();
        let mut lo = col.iter().cloned().filter(|v| v.is_finite()).fold(f64::INFINITY, f64::min);
        let mut hi = col.iter().cloned().filter(|v| v.is_finite()).fold(f64::NEG_INFINITY, f64::max);
        if !lo.is_finite() {
            lo = 0.0;
            hi = 1.0;
        }
        let pad = ((hi - lo) * 0.08).max(hi.abs().max(lo.abs()) * 1e-3).max(1e-12);
        lo -= pad;
        hi += pad;
        let unit = if name.starts_with("I(") { "A" } else { "V" };
        let xs = |t: f64| left + (t - t0) / (t1 - t0) * w;
        let ys = |v: f64| y0 + ph - (v - lo) / (hi - lo) * ph;
        let ly = c.layer(&format!("panel-{}", k), 1.0);
        for v in ticks(lo, hi, 4) {
            ly.line((left, ys(v)), (left + w, ys(v)), 0.15, grid);
            ly.text(&crate::units::fmt_si(v, unit), (left - 1.0, ys(v) + 0.8), 2.2, Anchor::End, axis);
        }
        let tt = ticks(t0, t1, 8);
        for t in &tt {
            ly.line((xs(*t), y0), (xs(*t), y0 + ph), 0.15, grid);
        }
        ly.poly(vec![(left, y0), (left + w, y0), (left + w, y0 + ph), (left, y0 + ph), (left, y0)], 0.25, axis);
        if k + 1 == n {
            for t in &tt {
                ly.text(&crate::units::fmt_si(*t, "s"), (xs(*t), y0 + ph + 3.2), 2.2, Anchor::Middle, axis);
            }
        }
        // min/max per horizontal step keeps spikes visible with few points
        let cols = (w * 4.0) as usize;
        let mut pts: Vec<(f64, f64)> = Vec::new();
        if r.t.len() <= cols * 2 {
            for (t, v) in r.t.iter().zip(&col) {
                if v.is_finite() {
                    pts.push((xs(*t), ys(*v)));
                }
            }
        } else {
            let mut i = 0;
            for cidx in 0..cols {
                let tend = t0 + (cidx + 1) as f64 / cols as f64 * (t1 - t0);
                let (mut mn, mut mx, mut first) = (f64::INFINITY, f64::NEG_INFINITY, None);
                let mut last = None;
                while i < r.t.len() && r.t[i] <= tend + 1e-15 {
                    let v = col[i];
                    if v.is_finite() {
                        if first.is_none() {
                            first = Some(v);
                        }
                        mn = mn.min(v);
                        mx = mx.max(v);
                        last = Some(v);
                    }
                    i += 1;
                }
                if let (Some(f), Some(l)) = (first, last) {
                    let x = left + (cidx as f64 + 0.5) / cols as f64 * w;
                    // keep the direction of travel so the line stays continuous
                    if f <= l {
                        pts.push((x, ys(mn)));
                        pts.push((x, ys(mx)));
                    } else {
                        pts.push((x, ys(mx)));
                        pts.push((x, ys(mn)));
                    }
                }
            }
        }
        ly.poly(pts, 0.35, TRACE[k % TRACE.len()]);
        ly.text(name, (left, y0 - 1.4), 2.6, Anchor::Start, TRACE[k % TRACE.len()]);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sim(src: &str) -> SimResult {
        let d = crate::elab::elaborate(src).unwrap_or_else(|e| panic!("{:?}", e));
        run(&d).unwrap()
    }

    fn col(r: &SimResult, name: &str) -> Vec<f64> {
        let i = r.names.iter().position(|n| n == name).unwrap_or_else(|| panic!("no {} in {:?}", name, r.names));
        r.rows.iter().map(|row| row[i]).collect()
    }

    fn at(r: &SimResult, name: &str, t: f64) -> f64 {
        let c = col(r, name);
        let k = r.t.iter().position(|x| (*x - t).abs() < 1e-12).unwrap_or_else(|| panic!("no time {}", t));
        c[k]
    }

    #[test]
    fn divider_dc() {
        let r = sim("V1 = V(9)\nR1 = R(10k)\nR2 = R(20k)\nIN ~ V1 ~ GND\nIN ~ R1 ~ MID ~ R2 ~ GND\nsim op\nprobe MID I(R1)");
        let v = col(&r, "V(MID)")[0];
        assert!((v - 6.0).abs() < 1e-6, "{}", v);
        let i = col(&r, "I(R1)")[0];
        assert!((i - 3e-4).abs() < 1e-9, "{}", i);
    }

    #[test]
    fn rc_charge_matches_exponential() {
        // tau = 1 ms
        let r = sim("V1 = V(5)\nR1 = R(1k)\nC1 = C(1u)\nIN ~ V1 ~ GND\nIN ~ R1 ~ OUT ~ C1 ~ GND\nsim tran 5m step=10u ic=0\nprobe OUT");
        for k in [1, 2, 3, 5] {
            let t = k as f64 * 1e-3;
            let want = 5.0 * (1.0 - (-t / 1e-3).exp());
            let got = at(&r, "V(OUT)", t);
            assert!((got - want).abs() < 0.005 * 5.0, "t={} got {} want {}", t, got, want);
        }
    }

    #[test]
    fn rl_current_rise() {
        // tau = L/R = 1 mH / 10 = 100 us, final current 0.5 A
        let r = sim("V1 = V(5)\nR1 = R(10)\nL1 = L(1m)\nIN ~ V1 ~ GND\nIN ~ R1 ~ X ~ L1 ~ GND\nsim tran 500u step=1u ic=0\nprobe I(L1)");
        for k in [1, 2, 4] {
            let t = k as f64 * 100e-6;
            let want = 0.5 * (1.0 - (-t / 100e-6).exp());
            let got = at(&r, "I(L1)", t);
            assert!((got - want).abs() < 0.005 * 0.5, "t={} got {} want {}", t, got, want);
        }
    }

    #[test]
    fn lc_rings_at_resonance() {
        // 10 uH, 1 uF: f0 = 50.33 kHz; light damping from 0.1 ohm
        let r = sim(
            "V1 = V(pulse=\"0 1 0 1n 1n 1 0\")\nR1 = R(0.1)\nL1 = L(10u)\nC1 = C(1u)\nIN ~ V1 ~ GND\nIN ~ R1 ~ X ~ L1 ~ OUT ~ C1 ~ GND\nsim tran 200u step=50n ic=0\nprobe OUT",
        );
        let v = col(&r, "V(OUT)");
        // upward crossings of 1 V
        let mut ups = Vec::new();
        for k in 1..v.len() {
            if v[k - 1] < 1.0 && v[k] >= 1.0 {
                ups.push(r.t[k]);
            }
        }
        assert!(ups.len() >= 5, "{:?}", ups.len());
        let period = (ups[ups.len() - 1] - ups[0]) / (ups.len() - 1) as f64;
        let f = 1.0 / period;
        let f0 = 1.0 / (2.0 * std::f64::consts::PI * (10e-6f64 * 1e-6).sqrt());
        assert!((f - f0).abs() / f0 < 0.01, "f {} f0 {}", f, f0);
    }

    #[test]
    fn diode_drop_satisfies_shockley_and_kcl() {
        let r = sim("V1 = V(5)\nR1 = R(1k)\nD1 = D()\nIN ~ V1 ~ GND\nIN ~ R1 ~ A ~ D1 ~ GND\nsim op\nprobe A I(R1)");
        let va = col(&r, "V(A)")[0];
        let i = col(&r, "I(R1)")[0];
        assert!((i - (5.0 - va) / 1e3).abs() < 1e-12);
        let id = 1e-14 * ((va / VT).exp() - 1.0);
        assert!((id - i).abs() / i < 1e-4, "{} {}", id, i);
        assert!(va > 0.6 && va < 0.75, "{}", va);
    }

    const AMP: &str = "V1 = V(12)\nVP ~ V1 ~ GND\nV2 = V(1)\nIN ~ V2 ~ GND\nU1 = Opamp()\nU1.V+ ~ VP\nU1.V- ~ GND\nIN ~ U1.IN+\nR2 = R(10k)\nU1.OUT ~ OUT ~ R1 ~ FB ~ R2 ~ GND\nFB ~ U1.IN-\nsim op\nprobe OUT\n";

    #[test]
    fn non_inverting_amplifier_gain() {
        let r = sim(&format!("R1 = R(30k)\n{}", AMP));
        let v = col(&r, "V(OUT)")[0];
        assert!((v - 4.0).abs() < 1e-3, "{}", v);
    }

    #[test]
    fn opamp_output_stays_within_rails() {
        // gain 21 would ask for 21 V from a 12 V supply
        let r = sim(&format!("R1 = R(200k)\n{}", AMP));
        let v = col(&r, "V(OUT)")[0];
        assert!(v <= 12.0 + 1e-6 && v > 11.9, "{}", v);
    }

    #[test]
    fn ldo_regulates_and_drops_out() {
        let r = sim("V1 = V(5)\nVIN ~ V1 ~ GND\nU1 = LDO(3.3)\nVIN ~ U1.VIN\nU1.VOUT ~ OUT\nU1.GND ~ GND\nR1 = R(33)\nOUT ~ R1 ~ GND\nsim op\nprobe OUT I(V1)");
        let v = col(&r, "V(OUT)")[0];
        assert!((v - 3.3).abs() < 0.01, "{}", v);
        // the 100 mA load comes from the input source
        let i = col(&r, "I(V1)")[0];
        assert!((i.abs() - 0.1).abs() < 0.002, "{}", i);
        let r = sim("V1 = V(3)\nVIN ~ V1 ~ GND\nU1 = LDO(3.3)\nVIN ~ U1.VIN\nU1.VOUT ~ OUT\nU1.GND ~ GND\nR1 = R(1k)\nOUT ~ R1 ~ GND\nsim op\nprobe OUT");
        let v = col(&r, "V(OUT)")[0];
        assert!((v - 2.7).abs() < 0.02, "{}", v);
    }

    #[test]
    fn ne555_astable_period() {
        // period = 0.693 (RA + 2 RB) C; the capacitor swings between 1/3 and 2/3 of VCC
        let src = "V1 = V(5)\nVCC ~ V1 ~ GND\nU1 = NE555()\nU1.VCC ~ VCC\nU1.RESET ~ VCC\nU1.GND ~ GND\nRA = R(10k)\nRB = R(47k)\nCT = C(1u)\nCC = C(10n)\nRL = R(1k)\nVCC ~ RA ~ DIS ~ RB ~ THR\nU1.DIS ~ DIS\nU1.THR ~ THR\nU1.TRIG ~ THR\nTHR ~ CT ~ GND\nU1.CTRL ~ CC ~ GND\nU1.OUT ~ OUT ~ RL ~ GND\nsim tran 600m step=20u ic=0\nprobe OUT THR";
        let r = sim(src);
        let v = col(&r, "V(OUT)");
        let mut rises = Vec::new();
        for k in 1..v.len() {
            if v[k - 1] < 1.5 && v[k] >= 1.5 {
                rises.push(r.t[k]);
            }
        }
        assert!(rises.len() >= 4, "{:?}", rises);
        let period = (rises[rises.len() - 1] - rises[1]) / (rises.len() - 2) as f64;
        let want = 0.693 * (10e3 + 2.0 * 47e3) * 1e-6;
        assert!((period - want).abs() / want < 0.02, "period {} want {}", period, want);
        let thr = col(&r, "V(THR)");
        let tail: Vec<f64> = thr[thr.len() / 2..].to_vec();
        let mx = tail.iter().cloned().fold(0.0, f64::max);
        let mn = tail.iter().cloned().fold(10.0, f64::min);
        assert!((mx - 10.0 / 3.0).abs() < 0.05 && (mn - 5.0 / 3.0).abs() < 0.05, "{} {}", mn, mx);
    }

    /// Compare an AC sweep with an analytic transfer function h(w) = (re, im).
    fn check_ac(r: &SimResult, sig: &str, h: impl Fn(f64) -> (f64, f64), db_tol: f64, deg_tol: f64) {
        let db = col(r, &format!("{} dB", sig));
        let ph = col(r, &format!("{} deg", sig));
        for (k, f) in r.t.iter().enumerate() {
            let (re, im) = h(2.0 * std::f64::consts::PI * f);
            let want_db = 20.0 * re.hypot(im).log10();
            let mut want_ph = im.atan2(re).to_degrees();
            while want_ph - ph[k] > 180.0 {
                want_ph -= 360.0;
            }
            while want_ph - ph[k] < -180.0 {
                want_ph += 360.0;
            }
            assert!((db[k] - want_db).abs() < db_tol, "{} at {} Hz: {} dB, want {}", sig, f, db[k], want_db);
            assert!((ph[k] - want_ph).abs() < deg_tol, "{} at {} Hz: {} deg, want {}", sig, f, ph[k], want_ph);
        }
    }

    #[test]
    fn ac_rc_lowpass_matches_analytic() {
        // H = 1 / (1 + j w R C), corner 1/(2 pi R C) = 159.15 Hz
        let r = sim("V1 = V(0, ac=1)
R1 = R(1k)
C1 = C(1u)
IN ~ V1 ~ GND
IN ~ R1 ~ OUT ~ C1 ~ GND
sim ac 1 100k points=25
probe OUT I(C1)");
        assert_eq!(r.t.len(), 126);
        let rc = 1e3 * 1e-6;
        check_ac(&r, "V(OUT)", |w| cinv((1.0, w * rc)), 1e-6, 1e-4);
        // capacitor current = j w C V(OUT)
        check_ac(
            &r,
            "I(C1)",
            |w| {
                let v = cinv((1.0, w * rc));
                (-w * 1e-6 * v.1, w * 1e-6 * v.0)
            },
            1e-6,
            1e-4,
        );
        let db: Vec<f64> = col(&r, "V(OUT) dB");
        let ph: Vec<f64> = col(&r, "V(OUT) deg");
        let (f, p) = ac_corner(&r.t, &db, &ph).unwrap();
        assert!((f - 159.155).abs() < 0.5 && (p + 45.0).abs() < 0.5, "{} {}", f, p);
        // RL high-pass across the inductor: H = j w L / (R + j w L)
        let r = sim("V1 = V(0, ac=1)
R1 = R(100)
L1 = L(10m)
IN ~ V1 ~ GND
IN ~ R1 ~ OUT ~ L1 ~ GND
sim ac 10 1meg
probe OUT");
        check_ac(
            &r,
            "V(OUT)",
            |w| {
                let q = cinv((100.0, w * 10e-3));
                (-w * 10e-3 * q.1, w * 10e-3 * q.0)
            },
            1e-6,
            1e-4,
        );
    }

    fn cinv(z: (f64, f64)) -> (f64, f64) {
        let d = z.0 * z.0 + z.1 * z.1;
        (z.0 / d, -z.1 / d)
    }

    #[test]
    fn ac_sallen_key_matches_analytic() {
        // unity-gain Sallen-Key: H = 1 / (1 - w^2 R1 R2 C1 C2 + j w C2 (R1 + R2))
        let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/sallen-key.eda")).unwrap();
        let d = crate::elab::elaborate(&src).unwrap();
        let cmd = d.sims.iter().find(|s| matches!(s.kind, SimKind::Ac { .. })).expect("the example has an ac sweep");
        let r = run_cmd(&d, cmd).unwrap();
        let val = |n: &str| d.parts.iter().find(|p| p.refdes == n).unwrap().value.unwrap();
        let (r1, r2, c1, c2) = (val("R1"), val("R2"), val("C1"), val("C2"));
        // the op-amp model has an open-loop gain of 1e5, hence the small tolerance
        check_ac(&r, "V(OUT)", |w| cinv((1.0 - w * w * r1 * r2 * c1 * c2, w * c2 * (r1 + r2))), 0.01, 0.1);
        let (f, p) = ac_corner(&r.t, &col(&r, "V(OUT) dB"), &col(&r, "V(OUT) deg")).unwrap();
        let f0 = 1.0 / (2.0 * std::f64::consts::PI * (r1 * r2 * c1 * c2).sqrt());
        // Butterworth: the -3 dB point is f0, with -90 degrees
        assert!((f - f0).abs() / f0 < 0.01 && (p + 90.0).abs() < 1.0, "{} {} (f0 {})", f, p, f0);
    }

    #[test]
    fn ac_needs_a_source_amplitude() {
        let d = crate::elab::elaborate(
            "V1 = V(1)
R1 = R(1k)
C1 = C(1u)
IN ~ V1 ~ GND
IN ~ R1 ~ OUT ~ C1 ~ GND
sim ac 1 1k",
        )
        .unwrap();
        let e = run(&d).err().unwrap();
        assert!(e.contains("ac=1"), "{}", e);
    }

    #[test]
    fn ne555_output_has_no_step_spike_with_led_load() {
        // the LED turning on behind the output edge used to leave one point at the unloaded level
        let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/555-blinker.eda")).unwrap();
        let r = sim(&src);
        let v = col(&r, "V(OUT)");
        let high: Vec<f64> = v.iter().cloned().filter(|&x| x > 1.0).collect();
        let level = high[high.len() / 2];
        for (k, x) in v.iter().enumerate() {
            assert!(*x <= level + 1e-3, "spike to {} V at t = {} (high level {})", x, r.t[k], level);
        }
    }

    #[test]
    fn mosfet_switch_and_emitter_follower() {
        let r =
            sim("V1 = V(5)\nVCC ~ V1 ~ GND\nV2 = V(5)\nG ~ V2 ~ GND\nQ1 = NMOS()\nQ1.G ~ G\nQ1.S ~ GND\nR1 = R(100)\nVCC ~ R1 ~ D\nQ1.D ~ D\nsim op\nprobe D");
        let v = col(&r, "V(D)")[0];
        assert!(v < 0.1, "{}", v);
        // PMOS high-side switch: gate low turns it on
        let r = sim("V1 = V(5)\nVCC ~ V1 ~ GND\nQ1 = PMOS()\nQ1.G ~ GND\nQ1.S ~ VCC\nR1 = R(100)\nQ1.D ~ D ~ R1 ~ GND\nsim op\nprobe D");
        let v = col(&r, "V(D)")[0];
        assert!(v > 4.9, "{}", v);
        // emitter follower: V(E) about V(B) - 0.65
        let r =
            sim("V1 = V(5)\nVCC ~ V1 ~ GND\nV2 = V(2)\nB ~ V2 ~ GND\nQ1 = NPN()\nQ1.B ~ B\nQ1.C ~ VCC\nQ1.E ~ E\nR1 = R(1k)\nE ~ R1 ~ GND\nsim op\nprobe E");
        let v = col(&r, "V(E)")[0];
        assert!(v > 1.25 && v < 1.45, "{}", v);
        // PNP follower to the negative side: V(E) about V(B) + 0.65
        let r =
            sim("V1 = V(5)\nVCC ~ V1 ~ GND\nV2 = V(2)\nB ~ V2 ~ GND\nQ1 = PNP()\nQ1.B ~ B\nQ1.C ~ GND\nQ1.E ~ E\nR1 = R(1k)\nVCC ~ R1 ~ E\nsim op\nprobe E");
        let v = col(&r, "V(E)")[0];
        assert!(v > 2.55 && v < 2.75, "{}", v);
    }

    #[test]
    fn sallen_key_example_matches_transfer_function() {
        // H(s) = 1 / (1 + s C2 (R1 + R2) + s^2 R1 R2 C1 C2); R = 11k (E24), C1 = 20n, C2 = 10n, 1 kHz
        let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/sallen-key.eda")).unwrap();
        let r = sim(&src);
        let out = col(&r, "V(OUT)");
        let tail: Vec<f64> = r.t.iter().zip(&out).filter(|(t, _)| **t >= 3e-3).map(|(_, v)| *v).collect();
        let amp = (tail.iter().cloned().fold(f64::MIN, f64::max) - tail.iter().cloned().fold(f64::MAX, f64::min)) / 2.0;
        let w = 2.0 * std::f64::consts::PI * 1e3;
        let (re, im) = (1.0 - w * w * 11e3 * 11e3 * 20e-9 * 10e-9, w * 10e-9 * 22e3);
        let want = 1.0 / (re * re + im * im).sqrt();
        assert!((amp - want).abs() / want < 0.002, "amplitude {} want {}", amp, want);
    }
}
