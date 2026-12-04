//! Parametric footprints. Units are mm, y points down, the origin is the footprint centre.
//! Land sizes follow common IPC-7351 nominal values; check them against the datasheet of the
//! exact part you buy, especially for the generic connectors.

use crate::pkg::Pkg;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Rect,
    Circle,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pad {
    pub name: String,
    pub at: (f64, f64),
    pub size: (f64, f64),
    pub shape: Shape,
    /// drill diameter for through-hole pads, 0 for SMD pads
    pub drill: f64,
}

impl Pad {
    pub fn is_th(&self) -> bool {
        self.drill > 0.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Silk {
    Line((f64, f64), (f64, f64)),
    Circle((f64, f64), f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Footprint {
    pub name: String,
    pub pads: Vec<Pad>,
    /// non-plated holes: centre and diameter
    pub holes: Vec<((f64, f64), f64)>,
    pub silk: Vec<Silk>,
    /// x0, y0, x1, y1
    pub courtyard: (f64, f64, f64, f64),
    /// part body outline (for the fab drawing and the 3D-ish render)
    pub body: (f64, f64, f64, f64),
    /// unit vector pointing out of the connector's mouth, if it has one (cable side)
    pub mouth: Option<(f64, f64)>,
}

fn smd(name: impl Into<String>, at: (f64, f64), size: (f64, f64)) -> Pad {
    Pad { name: name.into(), at, size, shape: Shape::Rect, drill: 0.0 }
}

fn th(name: impl Into<String>, at: (f64, f64), dia: f64, drill: f64, square: bool) -> Pad {
    Pad { name: name.into(), at, size: (dia, dia), shape: if square { Shape::Rect } else { Shape::Circle }, drill }
}

/// Positions of `k` pins centred on 0 with the given pitch.
fn row(k: u32, pitch: f64) -> Vec<f64> {
    (0..k).map(|i| (i as f64 - (k as f64 - 1.0) / 2.0) * pitch).collect()
}

/// Pads of a dual row package: pins 1..k down the left side, k+1..2k up the right side.
fn dual(n: u32, pitch: f64, cx: f64, size: (f64, f64)) -> Vec<Pad> {
    let k = n / 2;
    let ys = row(k, pitch);
    let mut v = Vec::new();
    for (i, y) in ys.iter().enumerate() {
        v.push(smd((i + 1).to_string(), (-cx, *y), size));
    }
    for (i, y) in ys.iter().rev().enumerate() {
        v.push(smd((k as usize + i + 1).to_string(), (cx, *y), size));
    }
    v
}

/// Pads of a quad package, counter-clockwise from the top of the left side.
fn quad(n: u32, pitch: f64, c: f64, len: f64, w: f64) -> Vec<Pad> {
    let k = n / 4;
    let r = row(k, pitch);
    let mut v = Vec::new();
    let mut num = 1;
    for y in &r {
        v.push(smd(num.to_string(), (-c, *y), (len, w)));
        num += 1;
    }
    for x in &r {
        v.push(smd(num.to_string(), (*x, c), (w, len)));
        num += 1;
    }
    for y in r.iter().rev() {
        v.push(smd(num.to_string(), (c, *y), (len, w)));
        num += 1;
    }
    for x in r.iter().rev() {
        v.push(smd(num.to_string(), (*x, -c), (w, len)));
        num += 1;
    }
    v
}

fn rect_lines(r: (f64, f64, f64, f64)) -> Vec<Silk> {
    let (x0, y0, x1, y1) = r;
    vec![Silk::Line((x0, y0), (x1, y0)), Silk::Line((x1, y0), (x1, y1)), Silk::Line((x1, y1), (x0, y1)), Silk::Line((x0, y1), (x0, y0))]
}

/// Build the footprint for a package. `Pkg::Virtual` gives an empty footprint.
pub fn footprint(pkg: &Pkg) -> Footprint {
    let mut pads: Vec<Pad> = Vec::new();
    let mut holes = Vec::new();
    let body: (f64, f64, f64, f64);
    let mut extra_silk: Vec<Silk> = Vec::new();
    let mut mouth = None;
    let mut pin1_mark = true;
    let mut outline_circle: Option<f64> = None;
    match pkg {
        Pkg::Chip { code } => {
            let (pw, ph, cx, bl, bw) = match code {
                402 => (0.56, 0.62, 0.48, 1.0, 0.5),
                603 => (0.8, 0.95, 0.825, 1.6, 0.8),
                805 => (1.0, 1.45, 0.95, 2.0, 1.25),
                _ => (1.15, 1.8, 1.475, 3.2, 1.6),
            };
            pads.push(smd("1", (-cx, 0.0), (pw, ph)));
            pads.push(smd("2", (cx, 0.0), (pw, ph)));
            body = (-bl / 2.0, -bw / 2.0, bl / 2.0, bw / 2.0);
            pin1_mark = false;
        }
        Pkg::Sot23 { pins } => {
            let s = (1.325, 0.6);
            let x = 1.1375;
            match pins {
                3 => {
                    pads.push(smd("1", (-x, -0.95), s));
                    pads.push(smd("2", (-x, 0.95), s));
                    pads.push(smd("3", (x, 0.0), s));
                }
                5 => {
                    for (i, y) in [-0.95, 0.0, 0.95].iter().enumerate() {
                        pads.push(smd((i + 1).to_string(), (-x, *y), s));
                    }
                    pads.push(smd("4", (x, 0.95), s));
                    pads.push(smd("5", (x, -0.95), s));
                }
                _ => {
                    for (i, y) in [-0.95, 0.0, 0.95].iter().enumerate() {
                        pads.push(smd((i + 1).to_string(), (-x, *y), s));
                    }
                    for (i, y) in [0.95, 0.0, -0.95].iter().enumerate() {
                        pads.push(smd((i + 4).to_string(), (x, *y), s));
                    }
                }
            }
            body = (-0.65, -1.45, 0.65, 1.45);
        }
        Pkg::Sot223 => {
            for (i, y) in [-2.3, 0.0, 2.3].iter().enumerate() {
                pads.push(smd((i + 1).to_string(), (-3.15, *y), (2.0, 1.5)));
            }
            pads.push(smd("4", (3.15, 0.0), (2.0, 3.8)));
            body = (-1.75, -3.25, 1.75, 3.25);
        }
        Pkg::Sod123 => {
            pads.push(smd("1", (-1.65, 0.0), (0.9, 1.2)));
            pads.push(smd("2", (1.65, 0.0), (0.9, 1.2)));
            body = (-1.35, -0.8, 1.35, 0.8);
        }
        Pkg::Sma => {
            pads.push(smd("1", (-2.0, 0.0), (2.5, 1.7)));
            pads.push(smd("2", (2.0, 0.0), (2.5, 1.7)));
            body = (-2.15, -1.3, 2.15, 1.3);
        }
        Pkg::Soic { pins } => {
            pads = dual(*pins, 1.27, 2.475, (1.95, 0.6));
            let l = (*pins / 2) as f64 * 1.27 - 0.2;
            body = (-1.95, -l / 2.0, 1.95, l / 2.0);
        }
        Pkg::Tssop { pins } => {
            pads = dual(*pins, 0.65, 2.8625, (1.475, 0.4));
            let l = (*pins / 2) as f64 * 0.65 + 0.45;
            body = (-2.2, -l / 2.0, 2.2, l / 2.0);
        }
        Pkg::Qfn { pins, body: b, pitch } => {
            pads = quad(*pins, *pitch, b / 2.0, 0.8, pitch * 0.5);
            let ep = (b - 1.5).max(0.5);
            pads.push(smd("EP", (0.0, 0.0), (ep, ep)));
            body = (-b / 2.0, -b / 2.0, b / 2.0, b / 2.0);
        }
        Pkg::Qfp { pins, body: b, pitch, .. } => {
            let w = if *pitch >= 0.8 { 0.55 } else { 0.3 };
            pads = quad(*pins, *pitch, b / 2.0 + 0.7, 1.5, w);
            body = (-b / 2.0, -b / 2.0, b / 2.0, b / 2.0);
        }
        Pkg::Dip { pins } => {
            let k = pins / 2;
            let ys = row(k, 2.54);
            for (i, y) in ys.iter().enumerate() {
                pads.push(th((i + 1).to_string(), (-3.81, *y), 1.6, 0.8, i == 0));
            }
            for (i, y) in ys.iter().rev().enumerate() {
                pads.push(th((k as usize + i + 1).to_string(), (3.81, *y), 1.6, 0.8, false));
            }
            let l = k as f64 * 2.54;
            body = (-3.2, -l / 2.0, 3.2, l / 2.0);
        }
        Pkg::Header { rows, cols } => {
            let ys = row(*cols, 2.54);
            let xs = row(*rows, 2.54);
            let mut num = 1;
            for y in &ys {
                for x in &xs {
                    pads.push(th(num.to_string(), (*x, *y), 1.7, 1.0, num == 1));
                    num += 1;
                }
            }
            let hw = *rows as f64 * 1.27;
            let hl = *cols as f64 * 1.27;
            body = (-hw, -hl, hw, hl);
            pin1_mark = false;
        }
        Pkg::Axial { pitch } => {
            pads.push(th("1", (-pitch / 2.0, 0.0), 1.6, 0.8, false));
            pads.push(th("2", (pitch / 2.0, 0.0), 1.6, 0.8, false));
            let l = pitch * 0.6;
            body = (-l / 2.0, -1.2, l / 2.0, 1.2);
            extra_silk.push(Silk::Line((-pitch / 2.0 + 1.0, 0.0), (-l / 2.0, 0.0)));
            extra_silk.push(Silk::Line((l / 2.0, 0.0), (pitch / 2.0 - 1.0, 0.0)));
            pin1_mark = false;
        }
        Pkg::Radial { pitch } => {
            pads.push(th("1", (-pitch / 2.0, 0.0), 1.6, 0.8, true));
            pads.push(th("2", (pitch / 2.0, 0.0), 1.6, 0.8, false));
            let d = if *pitch < 3.0 { 5.0 } else { 8.0 };
            body = (-d / 2.0, -d / 2.0, d / 2.0, d / 2.0);
            outline_circle = Some(d / 2.0);
        }
        Pkg::LedTh { dia } => {
            pads.push(th("1", (-1.27, 0.0), 1.8, 0.9, true));
            pads.push(th("2", (1.27, 0.0), 1.8, 0.9, false));
            body = (-dia / 2.0, -dia / 2.0, dia / 2.0, dia / 2.0);
            outline_circle = Some(dia / 2.0);
        }
        Pkg::To220 => {
            for (i, x) in [-2.54, 0.0, 2.54].iter().enumerate() {
                pads.push(th((i + 1).to_string(), (*x, 0.0), 2.0, 1.1, i == 0));
            }
            body = (-5.0, -3.2, 5.0, 1.4);
            pin1_mark = false;
        }
        Pkg::UsbC => {
            // power-only 16-pin style receptacle; only the pads we use are populated
            let y = -3.0;
            for (name, x, w) in [("B12", -3.2, 0.6), ("B9", -2.4, 0.6), ("A5", -1.25, 0.3), ("B5", 1.75, 0.3), ("A9", 2.4, 0.6), ("A12", 3.2, 0.6)] {
                pads.push(smd(name, (x, y), (w, 1.15)));
            }
            for (x, yy) in [(-4.32, -2.5), (4.32, -2.5), (-4.32, 1.7), (4.32, 1.7)] {
                pads.push(th("S1", (x, yy), 1.2, 0.7, false));
            }
            body = (-4.47, -3.6, 4.47, 3.7);
            mouth = Some((0.0, 1.0));
            pin1_mark = false;
        }
        Pkg::Barrel => {
            pads.push(th("1", (0.0, -1.5), 3.0, 1.5, true));
            pads.push(th("2", (0.0, 4.5), 3.0, 1.5, false));
            pads.push(th("3", (4.7, 1.5), 3.0, 1.5, false));
            body = (-4.5, -7.0, 4.5, 7.0);
            mouth = Some((0.0, -1.0));
            pin1_mark = false;
        }
        Pkg::Terminal { n } => {
            let ys = row(*n, 5.08);
            for (i, y) in ys.iter().enumerate() {
                pads.push(th((i + 1).to_string(), (0.0, *y), 2.6, 1.3, i == 0));
            }
            let hl = *n as f64 * 2.54;
            body = (-3.8, -hl, 3.8, hl);
            mouth = Some((-1.0, 0.0));
            pin1_mark = false;
        }
        Pkg::Hc49 => {
            pads.push(th("1", (-2.44, 0.0), 1.5, 0.8, false));
            pads.push(th("2", (2.44, 0.0), 1.5, 0.8, false));
            body = (-5.5, -2.3, 5.5, 2.3);
            pin1_mark = false;
        }
        Pkg::Xtal3225 => {
            let s = (1.4, 1.15);
            pads.push(smd("1", (-1.1, 0.85), s));
            pads.push(smd("2", (1.1, 0.85), s));
            pads.push(smd("3", (1.1, -0.85), s));
            pads.push(smd("4", (-1.1, -0.85), s));
            body = (-1.6, -1.25, 1.6, 1.25);
        }
        Pkg::Sw6mm => {
            pads.push(th("1", (-3.25, -2.25), 2.0, 1.0, false));
            pads.push(th("2", (3.25, -2.25), 2.0, 1.0, false));
            pads.push(th("3", (-3.25, 2.25), 2.0, 1.0, false));
            pads.push(th("4", (3.25, 2.25), 2.0, 1.0, false));
            body = (-3.0, -3.0, 3.0, 3.0);
            outline_circle = Some(1.75);
            pin1_mark = false;
        }
        Pkg::Hole { m } => {
            let d = m + 0.2;
            holes.push(((0.0, 0.0), d));
            body = (-m, -m, *m, *m);
            pin1_mark = false;
        }
        Pkg::Virtual => {
            return Footprint {
                name: "VIRTUAL".into(),
                pads,
                holes,
                silk: Vec::new(),
                courtyard: (0.0, 0.0, 0.0, 0.0),
                body: (0.0, 0.0, 0.0, 0.0),
                mouth: None,
            };
        }
    }
    // courtyard: pads, holes and body plus 0.25 mm
    let mut c = body;
    for p in &pads {
        c.0 = c.0.min(p.at.0 - p.size.0 / 2.0);
        c.1 = c.1.min(p.at.1 - p.size.1 / 2.0);
        c.2 = c.2.max(p.at.0 + p.size.0 / 2.0);
        c.3 = c.3.max(p.at.1 + p.size.1 / 2.0);
    }
    for (h, d) in &holes {
        c.0 = c.0.min(h.0 - d);
        c.1 = c.1.min(h.1 - d);
        c.2 = c.2.max(h.0 + d);
        c.3 = c.3.max(h.1 + d);
    }
    let courtyard = (c.0 - 0.25, c.1 - 0.25, c.2 + 0.25, c.3 + 0.25);

    // silkscreen: body outline kept 0.2 mm clear of copper
    let mut silk = Vec::new();
    let keep: Vec<(f64, f64, f64, f64)> = pads
        .iter()
        .map(|p| (p.at.0 - p.size.0 / 2.0 - 0.2, p.at.1 - p.size.1 / 2.0 - 0.2, p.at.0 + p.size.0 / 2.0 + 0.2, p.at.1 + p.size.1 / 2.0 + 0.2))
        .collect();
    let mut lines: Vec<Silk> =
        if let Some(r) = outline_circle { vec![Silk::Circle((0.0, 0.0), r)] } else { rect_lines((body.0 - 0.1, body.1 - 0.1, body.2 + 0.1, body.3 + 0.1)) };
    lines.extend(extra_silk);
    for l in lines {
        match l {
            Silk::Line(a, b) => {
                for (s, e) in clip_line(a, b, &keep) {
                    silk.push(Silk::Line(s, e));
                }
            }
            Silk::Circle(ctr, r) => {
                // draw circles as arcs between pads (24 segments)
                let mut pts = Vec::new();
                for i in 0..=48 {
                    let t = i as f64 / 48.0 * std::f64::consts::TAU;
                    pts.push((ctr.0 + r * t.cos(), ctr.1 + r * t.sin()));
                }
                for w in pts.windows(2) {
                    for (s, e) in clip_line(w[0], w[1], &keep) {
                        silk.push(Silk::Line(s, e));
                    }
                }
            }
        }
    }
    // pin 1 marker: a dot outside the courtyard corner next to pad 1
    if pin1_mark {
        if let Some(p1) = pads.iter().find(|p| p.name == "1") {
            let (x, y) = if p1.at.0.abs() >= p1.at.1.abs() {
                (p1.at.0 + p1.at.0.signum() * (p1.size.0 / 2.0 + 0.45), p1.at.1)
            } else {
                (p1.at.0, p1.at.1 + p1.at.1.signum() * (p1.size.1 / 2.0 + 0.45))
            };
            silk.push(Silk::Circle((x, y), 0.15));
        }
    }
    Footprint { name: pkg.name(), pads, holes, silk, courtyard, body, mouth }
}

/// Remove the parts of segment a-b that fall inside any keep-out rectangle.
fn clip_line(a: (f64, f64), b: (f64, f64), keep: &[(f64, f64, f64, f64)]) -> Vec<((f64, f64), (f64, f64))> {
    // parametric intervals removed
    let mut cuts: Vec<(f64, f64)> = Vec::new();
    let d = (b.0 - a.0, b.1 - a.1);
    for r in keep {
        // Liang-Barsky
        let mut t0: f64 = 0.0;
        let mut t1: f64 = 1.0;
        let mut ok = true;
        for (p, q) in [(-d.0, a.0 - r.0), (d.0, r.2 - a.0), (-d.1, a.1 - r.1), (d.1, r.3 - a.1)] {
            if p.abs() < 1e-12 {
                if q < 0.0 {
                    ok = false;
                    break;
                }
            } else {
                let t = q / p;
                if p < 0.0 {
                    t0 = t0.max(t);
                } else {
                    t1 = t1.min(t);
                }
            }
        }
        if ok && t0 < t1 {
            cuts.push((t0, t1));
        }
    }
    cuts.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
    let mut out = Vec::new();
    let mut t = 0.0;
    for (c0, c1) in cuts {
        if c0 > t + 1e-6 {
            out.push((t, c0));
        }
        t = t.max(c1);
    }
    if t < 1.0 - 1e-6 {
        out.push((t, 1.0));
    }
    out.into_iter().filter(|(s, e)| (e - s) * (d.0.hypot(d.1)) > 0.15).map(|(s, e)| ((a.0 + d.0 * s, a.1 + d.1 * s), (a.0 + d.0 * e, a.1 + d.1 * e))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_pkgs() -> Vec<Pkg> {
        let names = [
            "0402",
            "0603",
            "0805",
            "1206",
            "SOT-23",
            "SOT-23-5",
            "SOT-23-6",
            "SOT-223",
            "SOD-123",
            "SMA",
            "SOIC-8",
            "SOIC-16",
            "TSSOP-14",
            "TSSOP-20",
            "QFN-16",
            "QFN-32",
            "TQFP-32",
            "LQFP-48",
            "DIP-8",
            "1x4",
            "2x5",
            "AXIAL",
            "RADIAL-2.5",
            "RADIAL-5",
            "LED-3MM",
            "LED-5MM",
            "TO-220",
            "USB-C",
            "BARREL",
            "TERM-3",
            "HC49",
            "XTAL-3225",
            "SW-6MM",
            "MH-M3",
        ];
        names.iter().map(|n| Pkg::parse(n).unwrap()).collect()
    }

    #[test]
    fn pads_match_package_pad_list() {
        for pkg in all_pkgs() {
            let fp = footprint(&pkg);
            let mut want = pkg.pads();
            want.sort();
            want.dedup();
            let mut got: Vec<String> = fp.pads.iter().map(|p| p.name.clone()).collect();
            got.sort();
            got.dedup();
            assert_eq!(want, got, "{}", pkg.name());
        }
    }

    #[test]
    fn pads_inside_courtyard_and_not_overlapping() {
        for pkg in all_pkgs() {
            let fp = footprint(&pkg);
            let c = fp.courtyard;
            for (i, a) in fp.pads.iter().enumerate() {
                assert!(a.at.0 - a.size.0 / 2.0 > c.0 && a.at.0 + a.size.0 / 2.0 < c.2, "{}", pkg.name());
                for b in &fp.pads[i + 1..] {
                    if a.name == b.name {
                        continue;
                    }
                    let gx = ((a.at.0 - b.at.0).abs() - (a.size.0 + b.size.0) / 2.0).max(0.0);
                    let gy = ((a.at.1 - b.at.1).abs() - (a.size.1 + b.size.1) / 2.0).max(0.0);
                    // pads of different numbers keep at least 0.19 mm of gap
                    assert!(gx.hypot(gy) >= 0.19, "{} pads {} {} gap {}", pkg.name(), a.name, b.name, gx.hypot(gy));
                }
            }
        }
    }

    #[test]
    fn soic_numbering_is_counter_clockwise() {
        let fp = footprint(&Pkg::Soic { pins: 8 });
        let p = |n: &str| fp.pads.iter().find(|p| p.name == n).unwrap().at;
        assert!(p("1").0 < 0.0 && p("1").1 < p("4").1);
        assert!(p("5").0 > 0.0 && p("5").1 > p("8").1);
        assert!((p("1").1 - p("8").1).abs() < 1e-9);
    }
}
