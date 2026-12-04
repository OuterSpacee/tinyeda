//! Fabrication output: Gerber X2 (RS-274X with attributes) for copper, mask, paste, silk and
//! outline, plus Excellon drill files. Coordinates are millimetres, origin at the bottom-left
//! board corner, 4.6 format. No timestamps are written, so the same board gives the same bytes.

use crate::board::{Board, PadI, BOTTOM, TOP};
use crate::footprint::Shape;
use crate::geom::P;
use crate::model::Design;
use crate::pcb::{silk, SilkShape};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Solder mask opening grows each pad by this much on every side.
pub const MASK_MARGIN: f64 = 0.05;

struct Gerber<'a> {
    b: &'a Board,
    out: String,
    /// aperture template + function -> D code
    apertures: BTreeMap<(String, String), u32>,
    next: u32,
    current: u32,
}

fn coord(v: f64) -> i64 {
    (v * 1e6).round() as i64
}

fn num(v: f64) -> String {
    let s = format!("{:.6}", v);
    let s = s.trim_end_matches('0');
    let s = s.strip_suffix('.').unwrap_or(s);
    if s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

/// Attribute values: keep it to characters every reader accepts.
fn attr(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || "_+-./()".contains(c) { c } else { '_' }).collect()
}

impl<'a> Gerber<'a> {
    fn new(b: &'a Board, function: &str, polarity: &str) -> Gerber<'a> {
        let mut out = String::new();
        let _ = writeln!(out, "%TF.GenerationSoftware,{},{},{}*%", crate::NAME, crate::NAME, crate::VERSION);
        let _ = writeln!(out, "%TF.SameCoordinates,Original*%");
        let _ = writeln!(out, "%TF.FileFunction,{}*%", function);
        let _ = writeln!(out, "%TF.FilePolarity,{}*%", polarity);
        out.push_str("%FSLAX46Y46*%\n%MOMM*%\n%LPD*%\nG01*\n");
        Gerber { b, out, apertures: BTreeMap::new(), next: 10, current: 0 }
    }

    fn select(&mut self, template: String, function: &str) {
        let key = (template.clone(), function.to_string());
        let code = match self.apertures.get(&key) {
            Some(c) => *c,
            None => {
                let c = self.next;
                self.next += 1;
                if !function.is_empty() {
                    let _ = writeln!(self.out, "%TA.AperFunction,{}*%", function);
                }
                let _ = writeln!(self.out, "%ADD{}{}*%", c, template);
                if !function.is_empty() {
                    self.out.push_str("%TD*%\n");
                }
                self.apertures.insert(key, c);
                c
            }
        };
        if code != self.current {
            let _ = writeln!(self.out, "D{}*", code);
            self.current = code;
        }
    }

    fn circle(&mut self, d: f64, function: &str) {
        self.select(format!("C,{}", num(d)), function);
    }

    fn pt(&self, p: P) -> (i64, i64) {
        let f = self.b.to_fab(p);
        (coord(f.0), coord(f.1))
    }

    fn mv(&mut self, p: P) {
        let (x, y) = self.pt(p);
        let _ = writeln!(self.out, "X{}Y{}D02*", x, y);
    }

    fn draw(&mut self, p: P) {
        let (x, y) = self.pt(p);
        let _ = writeln!(self.out, "X{}Y{}D01*", x, y);
    }

    fn flash(&mut self, p: P) {
        let (x, y) = self.pt(p);
        let _ = writeln!(self.out, "X{}Y{}D03*", x, y);
    }

    fn polyline(&mut self, pts: &[P]) {
        if pts.is_empty() {
            return;
        }
        self.mv(pts[0]);
        if pts.len() == 1 {
            self.draw(pts[0]);
        }
        for p in &pts[1..] {
            self.draw(*p);
        }
    }

    fn region(&mut self, ring: &[P]) {
        if ring.len() < 3 {
            return;
        }
        self.out.push_str("G36*\n");
        self.mv(ring[0]);
        for p in &ring[1..] {
            self.draw(*p);
        }
        self.draw(ring[0]);
        self.out.push_str("G37*\n");
    }

    fn object(&mut self, attrs: &[String]) {
        for a in attrs {
            let _ = writeln!(self.out, "%{}*%", a);
        }
    }

    fn clear_object(&mut self) {
        self.out.push_str("%TD*%\n");
    }

    fn pad(&mut self, p: &PadI, grow: f64, function: &str) {
        let (w, h) = (p.size.0 + 2.0 * grow, p.size.1 + 2.0 * grow);
        match p.shape {
            Shape::Circle => self.circle(w, function),
            Shape::Rect => self.select(format!("R,{}X{}", num(w), num(h)), function),
        }
        self.flash(p.at);
    }

    fn finish(mut self) -> String {
        self.out.push_str("M02*\n");
        self.out
    }
}

fn net_attr(d: &Design, n: usize) -> String {
    format!("TO.N,{}", attr(&d.nets[n].name))
}

fn copper(d: &Design, b: &Board, layer: u8) -> String {
    let function = if layer == TOP { "Copper,L1,Top" } else { "Copper,L2,Bot" };
    let mut g = Gerber::new(b, function, "Positive");
    // 1. pours: dark and clear outlines in order; everything else is drawn afterwards in dark
    for p in b.pours.iter().filter(|p| p.layer == layer) {
        g.object(&[net_attr(d, p.net)]);
        g.out.push_str("%TA.AperFunction,Conductor*%\n");
        for (dark, ring) in &p.rings {
            g.out.push_str(if *dark { "%LPD*%\n" } else { "%LPC*%\n" });
            g.region(ring);
        }
        g.out.push_str("%LPD*%\n");
        g.clear_object();
    }
    // 2. tracks, grouped by net
    let mut by_net: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, t) in b.tracks.iter().enumerate().filter(|(_, t)| t.layer == layer) {
        by_net.entry(t.net).or_default().push(i);
    }
    for (n, idx) in by_net {
        g.object(&[net_attr(d, n)]);
        for i in idx {
            let t = &b.tracks[i];
            g.circle(t.w, "Conductor");
            g.mv(t.a);
            g.draw(t.b);
        }
        g.clear_object();
    }
    // 3. vias
    for v in &b.vias {
        g.object(&[net_attr(d, v.net)]);
        g.circle(v.d, "ViaPad");
        g.flash(v.at);
        g.clear_object();
    }
    // 4. pads
    for p in b.pads.iter().filter(|p| p.on(layer)) {
        let part = &d.parts[p.part];
        let mut attrs = vec![format!("TO.C,{}", attr(&part.refdes))];
        match p.pin {
            Some(k) => attrs.push(format!("TO.P,{},{},{}", attr(&part.refdes), attr(&p.name), attr(&part.pins[k].name))),
            None => attrs.push(format!("TO.P,{},{}", attr(&part.refdes), attr(&p.name))),
        }
        if let Some(n) = p.net {
            attrs.push(net_attr(d, n));
        } else {
            attrs.push("TO.N,".into());
        }
        g.object(&attrs);
        g.pad(p, 0.0, if p.th() { "ComponentPad" } else { "SMDPad,CuDef" });
        g.clear_object();
    }
    g.finish()
}

fn mask(b: &Board, layer: u8) -> String {
    let function = if layer == TOP { "Soldermask,Top" } else { "Soldermask,Bot" };
    let mut g = Gerber::new(b, function, "Negative");
    for p in b.pads.iter().filter(|p| p.on(layer)) {
        g.pad(p, MASK_MARGIN, "");
    }
    for (h, dia) in &b.holes {
        g.circle(dia + 2.0 * MASK_MARGIN, "");
        g.flash(*h);
    }
    g.finish()
}

fn paste(b: &Board) -> String {
    let mut g = Gerber::new(b, "Paste,Top", "Positive");
    for p in b.pads.iter().filter(|p| !p.th()) {
        g.pad(p, 0.0, "");
    }
    g.finish()
}

fn silkscreen(d: &Design, b: &Board) -> String {
    let mut g = Gerber::new(b, "Legend,Top", "Positive");
    for sh in silk(d, b) {
        match sh {
            SilkShape::Line(pts, w) => {
                g.circle(w, "");
                g.polyline(&pts);
            }
            SilkShape::Dot(c, r) => {
                g.circle(2.0 * r, "");
                g.flash(c);
            }
        }
    }
    g.finish()
}

fn outline(b: &Board) -> String {
    let mut g = Gerber::new(b, "Profile,NP", "Positive");
    g.circle(0.1, "Profile");
    let mut o = b.outline();
    o.push(o[0]);
    g.polyline(&o);
    g.finish()
}

/// Excellon drill file. `plated` selects vias and through-hole pads, otherwise the
/// non-plated holes.
fn drill(b: &Board, plated: bool) -> String {
    let mut holes: Vec<(f64, P)> = Vec::new();
    if plated {
        for v in &b.vias {
            holes.push((v.drill, v.at));
        }
        for p in b.pads.iter().filter(|p| p.th()) {
            holes.push((p.drill, p.at));
        }
    } else {
        for (h, dia) in &b.holes {
            holes.push((*dia, *h));
        }
    }
    let mut tools: Vec<i64> = holes.iter().map(|h| (h.0 * 1000.0).round() as i64).collect();
    tools.sort_unstable();
    tools.dedup();
    let mut out = String::new();
    out.push_str("M48\n");
    let _ = writeln!(out, "; {} {} drill file", crate::NAME, crate::VERSION);
    let _ = writeln!(out, "; #@! TF.FileFunction,{}", if plated { "Plated,1,2,PTH" } else { "NonPlated,1,2,NPTH" });
    out.push_str("FMAT,2\nMETRIC\n");
    for (i, t) in tools.iter().enumerate() {
        let _ = writeln!(out, "T{}C{:.3}", i + 1, *t as f64 / 1000.0);
    }
    out.push_str("G90\n%\nG05\n");
    for (i, t) in tools.iter().enumerate() {
        let _ = writeln!(out, "T{}", i + 1);
        for (dia, at) in &holes {
            if (dia * 1000.0).round() as i64 == *t {
                let f = b.to_fab(*at);
                let _ = writeln!(out, "X{:.3}Y{:.3}", f.0, f.1);
            }
        }
    }
    out.push_str("M30\n");
    out
}

/// All fabrication files for a routed board, named `<base>-<layer>.<ext>`.
pub fn fab_files(d: &Design, b: &Board, base: &str) -> Vec<(String, String)> {
    vec![
        (format!("{}-F_Cu.gbr", base), copper(d, b, TOP)),
        (format!("{}-B_Cu.gbr", base), copper(d, b, BOTTOM)),
        (format!("{}-F_Mask.gbr", base), mask(b, TOP)),
        (format!("{}-B_Mask.gbr", base), mask(b, BOTTOM)),
        (format!("{}-F_Paste.gbr", base), paste(b)),
        (format!("{}-F_Silkscreen.gbr", base), silkscreen(d, b)),
        (format!("{}-Edge_Cuts.gbr", base), outline(b)),
        (format!("{}-PTH.drl", base), drill(b, true)),
        (format!("{}-NPTH.drl", base), drill(b, false)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_format() {
        assert_eq!(num(0.25), "0.25");
        assert_eq!(num(1.0), "1");
        assert_eq!(num(-0.0), "0");
        assert_eq!(coord(1.2345678), 1234568);
        assert_eq!(attr("A,B*C"), "A_B_C");
    }
}
