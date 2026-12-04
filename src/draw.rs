//! A tiny display list shared by the SVG writer and the PNG rasterizer.

use crate::font::{text_strokes, Anchor};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

pub type Pt = (f64, f64);

#[derive(Clone, Debug)]
pub enum Prim {
    /// open polyline with round caps and joins
    Lines {
        pts: Vec<Pt>,
        w: f64,
    },
    /// filled polygons, even-odd rule (rings may be holes)
    Fill {
        rings: Vec<Vec<Pt>>,
    },
    Circle {
        c: Pt,
        r: f64,
        fill: bool,
        w: f64,
    },
    Text {
        s: String,
        at: Pt,
        size: f64,
        anchor: Anchor,
        vertical: bool,
        w: f64,
    },
}

#[derive(Clone, Debug)]
pub struct Item {
    pub prim: Prim,
    pub color: Rgb,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub name: String,
    pub opacity: f64,
    pub items: Vec<Item>,
}

/// Drawing in user units (mm), y pointing down.
#[derive(Clone, Debug)]
pub struct Canvas {
    pub x0: f64,
    pub y0: f64,
    pub w: f64,
    pub h: f64,
    pub bg: Option<Rgb>,
    pub layers: Vec<Layer>,
}

impl Canvas {
    pub fn new(x0: f64, y0: f64, w: f64, h: f64, bg: Option<Rgb>) -> Canvas {
        Canvas { x0, y0, w, h, bg, layers: Vec::new() }
    }
    pub fn layer(&mut self, name: &str, opacity: f64) -> &mut Layer {
        self.layers.push(Layer { name: name.to_string(), opacity, items: Vec::new() });
        self.layers.last_mut().unwrap()
    }
}

impl Layer {
    pub fn line(&mut self, a: Pt, b: Pt, w: f64, color: Rgb) {
        self.items.push(Item { prim: Prim::Lines { pts: vec![a, b], w }, color });
    }
    pub fn poly(&mut self, pts: Vec<Pt>, w: f64, color: Rgb) {
        if pts.len() >= 2 {
            self.items.push(Item { prim: Prim::Lines { pts, w }, color });
        }
    }
    pub fn fill(&mut self, rings: Vec<Vec<Pt>>, color: Rgb) {
        self.items.push(Item { prim: Prim::Fill { rings }, color });
    }
    pub fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, color: Rgb) {
        self.fill(vec![vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]], color);
    }
    pub fn circle(&mut self, c: Pt, r: f64, fill: bool, w: f64, color: Rgb) {
        self.items.push(Item { prim: Prim::Circle { c, r, fill, w }, color });
    }
    pub fn text(&mut self, s: &str, at: Pt, size: f64, anchor: Anchor, color: Rgb) {
        if s.is_empty() {
            return;
        }
        self.items.push(Item { prim: Prim::Text { s: s.to_string(), at, size, anchor, vertical: false, w: size * 0.13 }, color });
    }
    pub fn text_v(&mut self, s: &str, at: Pt, size: f64, anchor: Anchor, color: Rgb) {
        if s.is_empty() {
            return;
        }
        self.items.push(Item { prim: Prim::Text { s: s.to_string(), at, size, anchor, vertical: true, w: size * 0.13 }, color });
    }
}

pub fn n(x: f64) -> String {
    let mut s = format!("{:.3}", x);
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

fn pts_attr(pts: &[Pt]) -> String {
    let mut s = String::new();
    for (i, p) in pts.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(&n(p.0));
        s.push(',');
        s.push_str(&n(p.1));
    }
    s
}

/// Write the canvas as SVG. `px_per_unit` sets the default display size.
pub fn to_svg(c: &Canvas, px_per_unit: f64, title: &str) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" width=\"{}\" height=\"{}\">\n",
        n(c.x0),
        n(c.y0),
        n(c.w),
        n(c.h),
        (c.w * px_per_unit).round(),
        (c.h * px_per_unit).round()
    ));
    if !title.is_empty() {
        s.push_str(&format!("<title>{}</title>\n", xml_escape(title)));
    }
    if let Some(bg) = c.bg {
        s.push_str(&format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{}\"/>\n", n(c.x0), n(c.y0), n(c.w), n(c.h), bg.hex()));
    }
    for l in &c.layers {
        if l.items.is_empty() {
            continue;
        }
        if l.opacity < 1.0 {
            s.push_str(&format!("<g id=\"{}\" opacity=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n", xml_escape(&l.name), n(l.opacity)));
        } else {
            s.push_str(&format!("<g id=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n", xml_escape(&l.name)));
        }
        for it in &l.items {
            let col = it.color.hex();
            match &it.prim {
                Prim::Lines { pts, w } => {
                    s.push_str(&format!("<polyline points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{}\"/>\n", pts_attr(pts), col, n(*w)));
                }
                Prim::Fill { rings } => {
                    let mut d = String::new();
                    for r in rings {
                        if r.len() < 3 {
                            continue;
                        }
                        d.push('M');
                        d.push_str(&pts_attr(r).replace(' ', "L"));
                        d.push('Z');
                    }
                    if !d.is_empty() {
                        s.push_str(&format!("<path d=\"{}\" fill=\"{}\" fill-rule=\"evenodd\"/>\n", d, col));
                    }
                }
                Prim::Circle { c: ctr, r, fill, w } => {
                    if *fill {
                        s.push_str(&format!("<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{}\"/>\n", n(ctr.0), n(ctr.1), n(*r), col));
                    } else {
                        s.push_str(&format!(
                            "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{}\"/>\n",
                            n(ctr.0),
                            n(ctr.1),
                            n(*r),
                            col,
                            n(*w)
                        ));
                    }
                }
                Prim::Text { s: txt, at, size, anchor, vertical, w } => {
                    let strokes = text_strokes(txt, at.0, at.1, *size, *anchor, *vertical);
                    let mut d = String::new();
                    for st in &strokes {
                        d.push('M');
                        d.push_str(&pts_attr(st).replace(' ', "L"));
                    }
                    if !d.is_empty() {
                        s.push_str(&format!(
                            "<path d=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{}\"><title>{}</title></path>\n",
                            d,
                            col,
                            n(*w),
                            xml_escape(txt)
                        ));
                    }
                }
            }
        }
        s.push_str("</g>\n");
    }
    s.push_str("</svg>\n");
    s
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
