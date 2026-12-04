//! Anti-aliased polygon rasterizer (signed-area accumulation) and a PNG encoder.

use crate::draw::{Canvas, Prim, Pt, Rgb};
use crate::font::text_strokes;

pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

/// Coverage accumulator for one shape, limited to a pixel window.
struct Acc {
    x0: i64,
    y0: i64,
    w: usize,
    h: usize,
    a: Vec<f32>,
}

impl Acc {
    fn new(x0: i64, y0: i64, w: usize, h: usize) -> Acc {
        Acc { x0, y0, w, h, a: vec![0.0; (w + 3) * h] }
    }

    /// Add an edge in window-local pixel coordinates, clipping to [0, w] horizontally.
    fn edge(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        let wf = self.w as f32;
        // split at x = 0 and x = w so clamping keeps the area exact
        let mut pts = vec![p0];
        let mut ts: Vec<f32> = Vec::new();
        for bound in [0.0f32, wf] {
            if (p0.0 - bound) * (p1.0 - bound) < 0.0 {
                ts.push((bound - p0.0) / (p1.0 - p0.0));
            }
        }
        ts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        for t in ts {
            pts.push((p0.0 + (p1.0 - p0.0) * t, p0.1 + (p1.1 - p0.1) * t));
        }
        pts.push(p1);
        for k in 0..pts.len() - 1 {
            let a = (pts[k].0.clamp(0.0, wf), pts[k].1);
            let b = (pts[k + 1].0.clamp(0.0, wf), pts[k + 1].1);
            self.line(a, b);
        }
    }

    fn line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        if (p0.1 - p1.1).abs() <= 1e-6 {
            return;
        }
        let stride = self.w + 3;
        let (dir, p0, p1) = if p0.1 < p1.1 { (1.0f32, p0, p1) } else { (-1.0f32, p1, p0) };
        let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
        let mut x = p0.0;
        if p0.1 < 0.0 {
            x -= p0.1 * dxdy;
        }
        let ystart = if p0.1 < 0.0 { 0 } else { p0.1 as usize };
        let yend = (self.h as f32).min(p1.1.ceil()).max(0.0) as usize;
        for y in ystart..yend {
            let ls = y * stride;
            let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (x0, x1) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let x0f = x0.floor();
            let x0i = x0f as usize;
            let x1c = x1.ceil();
            let x1i = x1c as usize;
            if x1i <= x0i + 1 {
                let xmf = 0.5 * (x + xnext) - x0f;
                self.a[ls + x0i] += d - d * xmf;
                self.a[ls + x0i + 1] += d * xmf;
            } else {
                let s = 1.0 / (x1 - x0);
                let x0r = x0 - x0f;
                let a0 = 0.5 * s * (1.0 - x0r) * (1.0 - x0r);
                let x1r = x1 - x1c + 1.0;
                let am = 0.5 * s * x1r * x1r;
                self.a[ls + x0i] += d * a0;
                if x1i == x0i + 2 {
                    self.a[ls + x0i + 1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = s * (1.5 - x0r);
                    self.a[ls + x0i + 1] += d * (a1 - a0);
                    for xi in x0i + 2..x1i - 1 {
                        self.a[ls + xi] += d * s;
                    }
                    let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                    self.a[ls + x1i - 1] += d * (1.0 - a2 - am);
                }
                self.a[ls + x1i] += d * am;
            }
            x = xnext;
        }
    }

    fn poly(&mut self, pts: &[(f32, f32)]) {
        if pts.len() < 3 {
            return;
        }
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            self.edge((a.0 - self.x0 as f32, a.1 - self.y0 as f32), (b.0 - self.x0 as f32, b.1 - self.y0 as f32));
        }
    }

    /// Turn accumulated edges into coverage in place.
    fn resolve(&mut self, evenodd: bool) {
        let stride = self.w + 3;
        for y in 0..self.h {
            let mut acc = 0.0f32;
            for x in 0..self.w {
                acc += self.a[y * stride + x];
                let c = if evenodd {
                    let a = acc.abs() % 2.0;
                    if a > 1.0 {
                        2.0 - a
                    } else {
                        a
                    }
                } else {
                    acc.abs().min(1.0)
                };
                self.a[y * stride + x] = c;
            }
        }
    }

    fn cov(&self, x: usize, y: usize) -> f32 {
        self.a[y * (self.w + 3) + x]
    }
}

fn signed_area(p: &[(f32, f32)]) -> f32 {
    let mut a = 0.0;
    for i in 0..p.len() {
        let (x0, y0) = p[i];
        let (x1, y1) = p[(i + 1) % p.len()];
        a += x0 * y1 - x1 * y0;
    }
    a * 0.5
}

/// Polygons (positive orientation) covering a shape, in pixel coordinates.
fn shape_polys(prim: &Prim, tf: &dyn Fn(Pt) -> (f32, f32), scale: f64) -> (Vec<Vec<(f32, f32)>>, bool) {
    let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
    let circle = |c: (f32, f32), r: f32, out: &mut Vec<Vec<(f32, f32)>>| {
        let n = ((r * std::f32::consts::TAU / 1.5).ceil() as usize).clamp(8, 256);
        let pts: Vec<(f32, f32)> = (0..n)
            .map(|i| {
                let t = i as f32 / n as f32 * std::f32::consts::TAU;
                (c.0 + r * t.cos(), c.1 + r * t.sin())
            })
            .collect();
        out.push(pts);
    };
    let stroke = |pts: &[(f32, f32)], r: f32, out: &mut Vec<Vec<(f32, f32)>>| {
        let r = r.max(0.35);
        for i in 0..pts.len() {
            circle(pts[i], r, out);
            if i + 1 < pts.len() {
                let (a, b) = (pts[i], pts[i + 1]);
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let l = (dx * dx + dy * dy).sqrt();
                if l < 1e-6 {
                    continue;
                }
                let (nx, ny) = (-dy / l * r, dx / l * r);
                out.push(vec![(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)]);
            }
        }
    };
    match prim {
        Prim::Lines { pts, w } => {
            let p: Vec<(f32, f32)> = pts.iter().map(|&q| tf(q)).collect();
            stroke(&p, (*w * scale / 2.0) as f32, &mut out);
        }
        Prim::Fill { rings } => {
            for r in rings {
                out.push(r.iter().map(|&q| tf(q)).collect());
            }
            return (out, true);
        }
        Prim::Circle { c, r, fill, w } => {
            let cc = tf(*c);
            let rr = (*r * scale) as f32;
            if *fill {
                circle(cc, rr, &mut out);
            } else {
                // ring: outer circle plus reversed inner circle, even-odd
                let half = (*w * scale / 2.0) as f32;
                circle(cc, rr + half, &mut out);
                circle(cc, (rr - half).max(0.0), &mut out);
                return (out, true);
            }
        }
        Prim::Text { s, at, size, anchor, vertical, w } => {
            for st in text_strokes(s, at.0, at.1, *size, *anchor, *vertical) {
                let p: Vec<(f32, f32)> = st.iter().map(|&q| tf(q)).collect();
                stroke(&p, (*w * scale / 2.0) as f32, &mut out);
            }
        }
    }
    for p in out.iter_mut() {
        if signed_area(p) < 0.0 {
            p.reverse();
        }
    }
    (out, false)
}

fn bbox(polys: &[Vec<(f32, f32)>]) -> Option<(f32, f32, f32, f32)> {
    let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in polys {
        for &(x, y) in p {
            b.0 = b.0.min(x);
            b.1 = b.1.min(y);
            b.2 = b.2.max(x);
            b.3 = b.3.max(y);
        }
    }
    if b.0 > b.2 {
        None
    } else {
        Some(b)
    }
}

/// Rasterize a canvas at `scale` pixels per unit.
pub fn render(c: &Canvas, scale: f64) -> Image {
    let w = (c.w * scale).round().max(1.0) as usize;
    let h = (c.h * scale).round().max(1.0) as usize;
    let bg = c.bg.unwrap_or(Rgb(255, 255, 255));
    let mut img = Image { w, h, rgb: [bg.0, bg.1, bg.2].repeat(w * h) };
    let tf = |p: Pt| -> (f32, f32) { (((p.0 - c.x0) * scale) as f32, ((p.1 - c.y0) * scale) as f32) };
    for layer in &c.layers {
        if layer.items.is_empty() {
            continue;
        }
        if layer.opacity >= 1.0 {
            for it in &layer.items {
                let (polys, eo) = shape_polys(&it.prim, &tf, scale);
                if let Some(acc) = coverage(&polys, eo, w, h) {
                    blend(&mut img, &acc, it.color, 1.0);
                }
            }
        } else {
            // translucent layer: paint the items into their own premultiplied buffer (the
            // painting order inside the layer holds), then composite it once with the opacity
            let mut buf = vec![[0.0f32; 4]; w * h];
            for it in &layer.items {
                let (polys, eo) = shape_polys(&it.prim, &tf, scale);
                if let Some(acc) = coverage(&polys, eo, w, h) {
                    let col = [it.color.0 as f32, it.color.1 as f32, it.color.2 as f32];
                    for y in 0..acc.h {
                        for x in 0..acc.w {
                            let c = acc.cov(x, y);
                            if c <= 0.0 {
                                continue;
                            }
                            let px = &mut buf[(acc.y0 as usize + y) * w + acc.x0 as usize + x];
                            for k in 0..3 {
                                px[k] = px[k] * (1.0 - c) + col[k] * c;
                            }
                            px[3] = px[3] * (1.0 - c) + c;
                        }
                    }
                }
            }
            let a = layer.opacity as f32;
            for (i, px) in buf.iter().enumerate() {
                if px[3] > 0.0 {
                    let al = px[3] * a;
                    let o = &mut img.rgb[i * 3..i * 3 + 3];
                    for k in 0..3 {
                        // px[k] is premultiplied by px[3]
                        let v = o[k] as f32 * (1.0 - al) + px[k] * a;
                        o[k] = v.round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    img
}

fn coverage(polys: &[Vec<(f32, f32)>], evenodd: bool, w: usize, h: usize) -> Option<Acc> {
    let (bx0, by0, bx1, by1) = bbox(polys)?;
    let x0 = (bx0.floor() as i64 - 1).max(0);
    let y0 = (by0.floor() as i64 - 1).max(0);
    let x1 = (bx1.ceil() as i64 + 1).min(w as i64);
    let y1 = (by1.ceil() as i64 + 1).min(h as i64);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut acc = Acc::new(x0, y0, (x1 - x0) as usize, (y1 - y0) as usize);
    for p in polys {
        acc.poly(p);
    }
    acc.resolve(evenodd);
    Some(acc)
}

fn mix(d: u8, s: u8, a: f32) -> u8 {
    (d as f32 * (1.0 - a) + s as f32 * a).round().clamp(0.0, 255.0) as u8
}

fn blend(img: &mut Image, acc: &Acc, col: Rgb, alpha: f32) {
    for y in 0..acc.h {
        let gy = acc.y0 as usize + y;
        for x in 0..acc.w {
            let a = acc.cov(x, y) * alpha;
            if a <= 0.0 {
                continue;
            }
            let gx = acc.x0 as usize + x;
            let i = (gy * img.w + gx) * 3;
            img.rgb[i] = mix(img.rgb[i], col.0, a);
            img.rgb[i + 1] = mix(img.rgb[i + 1], col.1, a);
            img.rgb[i + 2] = mix(img.rgb[i + 2], col.2, a);
        }
    }
}

// ------------------------------------------------------------------ PNG

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[n] = c;
        n += 1;
    }
    t
}
static CRC: [u32; 256] = crc_table();

fn crc32(chunks: &[&[u8]]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for ch in chunks {
        for &b in ch.iter() {
            c = CRC[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    c ^ 0xFFFF_FFFF
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let pa = (p - a as i16).abs();
    let pb = (p - b as i16).abs();
    let pc = (p - c as i16).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Encode as an 8-bit RGB PNG with per-row adaptive filtering.
pub fn encode_png(img: &Image) -> Vec<u8> {
    let stride = img.w * 3;
    let mut raw = Vec::with_capacity((stride + 1) * img.h);
    let zero = vec![0u8; stride];
    let mut cand = [vec![0u8; stride], vec![0u8; stride], vec![0u8; stride], vec![0u8; stride], vec![0u8; stride]];
    for y in 0..img.h {
        let row = &img.rgb[y * stride..(y + 1) * stride];
        let prev = if y > 0 { &img.rgb[(y - 1) * stride..y * stride] } else { &zero[..] };
        for i in 0..stride {
            let a = if i >= 3 { row[i - 3] } else { 0 };
            let b = prev[i];
            let c = if i >= 3 { prev[i - 3] } else { 0 };
            cand[0][i] = row[i];
            cand[1][i] = row[i].wrapping_sub(a);
            cand[2][i] = row[i].wrapping_sub(b);
            cand[3][i] = row[i].wrapping_sub(((a as u16 + b as u16) / 2) as u8);
            cand[4][i] = row[i].wrapping_sub(paeth(a, b, c));
        }
        let mut best = 0;
        let mut best_score = u64::MAX;
        for (k, cnd) in cand.iter().enumerate() {
            let score: u64 = cnd.iter().map(|&v| (v as i8).unsigned_abs() as u64).sum();
            if score < best_score {
                best_score = score;
                best = k;
            }
        }
        raw.push(best as u8);
        raw.extend_from_slice(&cand[best]);
    }
    let z = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 7);
    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(img.w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(img.h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

pub fn canvas_png(c: &Canvas, scale: f64) -> Vec<u8> {
    encode_png(&render(c, scale))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::Canvas;

    #[test]
    fn fills_square_exactly() {
        let mut c = Canvas::new(0.0, 0.0, 10.0, 10.0, Some(Rgb(255, 255, 255)));
        c.layer("a", 1.0).rect(2.0, 2.0, 4.0, 4.0, Rgb(0, 0, 0));
        let img = render(&c, 1.0);
        assert_eq!(img.rgb[(3 * 10 + 3) * 3], 0);
        assert_eq!(img.rgb[(8 * 10 + 8) * 3], 255);
        // half-covered pixel edge
        let mut c = Canvas::new(0.0, 0.0, 10.0, 10.0, Some(Rgb(255, 255, 255)));
        c.layer("a", 1.0).rect(2.5, 2.0, 4.0, 4.0, Rgb(0, 0, 0));
        let img = render(&c, 1.0);
        let v = img.rgb[(3 * 10 + 2) * 3];
        assert!((120..=135).contains(&v), "{}", v);
    }

    #[test]
    fn shapes_crossing_the_border() {
        let mut c = Canvas::new(0.0, 0.0, 10.0, 10.0, None);
        c.layer("a", 1.0).rect(-5.0, -5.0, 8.0, 30.0, Rgb(0, 0, 0));
        let img = render(&c, 1.0);
        assert_eq!(img.rgb[(5 * 10) * 3], 0);
        assert_eq!(img.rgb[(5 * 10 + 5) * 3], 255);
    }

    #[test]
    fn png_has_valid_crc() {
        let img = Image { w: 2, h: 2, rgb: vec![0; 12] };
        let png = encode_png(&img);
        assert_eq!(&png[1..4], b"PNG");
        // IHDR crc
        let len = u32::from_be_bytes([png[8], png[9], png[10], png[11]]) as usize;
        let crc = u32::from_be_bytes([png[16 + len], png[17 + len], png[18 + len], png[19 + len]]);
        assert_eq!(crc, crc32(&[&png[12..16], &png[16..16 + len]]));
        assert_eq!(crc32(&[b"123456789"]), 0xCBF4_3926);
    }
}
