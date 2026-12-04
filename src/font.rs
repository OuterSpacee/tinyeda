//! Vector stroke font (Hershey Roman Simplex). Text renders identically in SVG and PNG.

use crate::font_data::GLYPHS;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

/// Hershey cap height in font units (baseline y=9, cap top y=-12).
const CAP: f64 = 21.0;

fn glyph(c: char) -> &'static str {
    let i = match c {
        ' '..='~' => c as usize - 32,
        '°' => 95,
        'µ' | 'μ' => 'u' as usize - 32,
        'Ω' => 'O' as usize - 32,
        _ => '?' as usize - 32,
    };
    GLYPHS[i]
}

fn advance_units(c: char) -> f64 {
    let g = glyph(c).as_bytes();
    (g[1] as f64 - b'R' as f64) - (g[0] as f64 - b'R' as f64)
}

/// Width of a string at cap height `size`.
pub fn text_width(s: &str, size: f64) -> f64 {
    let k = size / CAP;
    s.chars().map(advance_units).sum::<f64>() * k
}

/// Polylines for a string. (x, y) is the baseline anchor point; y grows downward.
/// `vertical` rotates the text 90 degrees counter-clockwise (reads bottom to top).
pub fn text_strokes(s: &str, x: f64, y: f64, size: f64, anchor: Anchor, vertical: bool) -> Vec<Vec<(f64, f64)>> {
    let k = size / CAP;
    let w = text_width(s, size);
    let start = match anchor {
        Anchor::Start => 0.0,
        Anchor::Middle => -w / 2.0,
        Anchor::End => -w,
    };
    let mut out = Vec::new();
    let mut pen = start;
    for c in s.chars() {
        let g = glyph(c).as_bytes();
        let left = g[0] as f64 - b'R' as f64;
        let right = g[1] as f64 - b'R' as f64;
        let mut cur: Vec<(f64, f64)> = Vec::new();
        let mut i = 2;
        while i + 1 < g.len() {
            if g[i] == b' ' && g[i + 1] == b'R' {
                if cur.len() > 1 {
                    out.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
                i += 2;
                continue;
            }
            let gx = g[i] as f64 - b'R' as f64;
            let gy = g[i + 1] as f64 - b'R' as f64;
            let lx = pen + (gx - left) * k;
            let ly = (gy - 9.0) * k;
            let (px, py) = if vertical { (x + ly, y - lx) } else { (x + lx, y + ly) };
            cur.push((px, py));
            i += 2;
        }
        if cur.len() > 1 {
            out.push(cur);
        }
        pen += (right - left) * k;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn widths_are_positive() {
        assert!(text_width("R1", 1.27) > 1.0);
        assert_eq!(text_width("", 1.0), 0.0);
        let s = text_strokes("A", 0.0, 0.0, 2.1, Anchor::Start, false);
        assert!(!s.is_empty());
        // cap top of 'A' is at -size
        let miny = s.iter().flatten().map(|p| p.1).fold(f64::MAX, f64::min);
        assert!((miny + 2.1).abs() < 1e-9);
    }
}
