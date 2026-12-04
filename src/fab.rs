//! Assembly files: bill of materials and pick-and-place (centroid) CSV.

use crate::board::Board;
use crate::library::Category;
use crate::model::Design;
use crate::units::fmt_mm;

/// Natural sort key so R2 comes before R10.
pub fn natural_key(s: &str) -> (String, u64, String) {
    let p = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
    let rest = &s[p..];
    let q = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    let n = rest[..q].parse::<u64>().unwrap_or(0);
    (s[..p].to_string(), n, rest[q..].to_string())
}

fn csv(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Parts that end up on the board and need buying (no simulation sources, no mounting holes).
pub(crate) fn bought(d: &Design, i: usize) -> bool {
    let p = &d.parts[i];
    !p.is_virtual() && p.ty.cat != Category::Mechanical && p.ty.cat != Category::Source
}

/// Bill of materials, one line per (type, value, package).
pub fn bom(d: &Design) -> String {
    let mut groups: Vec<((String, String, String), Vec<String>)> = Vec::new();
    for (i, p) in d.parts.iter().enumerate() {
        if !bought(d, i) {
            continue;
        }
        let key = (p.type_name.clone(), p.label_value(), p.pkg.name());
        match groups.iter_mut().find(|g| g.0 == key) {
            Some(g) => g.1.push(p.refdes.clone()),
            None => groups.push((key, vec![p.refdes.clone()])),
        }
    }
    for g in &mut groups {
        g.1.sort_by_key(|r| natural_key(r));
    }
    groups.sort_by(|a, b| natural_key(&a.1[0]).cmp(&natural_key(&b.1[0])));
    let mut out = String::from("Item,Qty,Reference,Value,Type,Package,Description\n");
    for (k, ((ty, value, pkg), refs)) in groups.iter().enumerate() {
        let desc = d.parts.iter().find(|p| p.refdes == refs[0]).map(|p| p.ty.desc).unwrap_or("");
        out.push_str(&format!("{},{},{},{},{},{},{}\n", k + 1, refs.len(), csv(&refs.join(" ")), csv(value), csv(ty), csv(pkg), csv(desc)));
    }
    out
}

/// Comment lines at the top of the pick-and-place file: the coordinate and rotation convention.
pub const PNP_HEADER: &str = "# tinyeda pick-and-place, units mm, all parts on the top side
# origin: bottom-left corner of the board outline; X to the right, Y up (as in the Gerber files)
# Mid X, Mid Y: centre of the footprint; Rotation: degrees counter-clockwise, seen from the top
# Rotation 0 is the footprint as tinyeda draws it: 2-pad chips pad 1 on the left; SOIC, TSSOP,
# SOT, QFN and QFP pin 1 at the top of the left pad column; headers and terminals pin 1 at top
# assemblers use their own zero orientations: compare with their preview before ordering
# lines starting with # are comments; delete them if an upload form does not accept them
";

/// Pick-and-place file: part centre in board coordinates (origin bottom-left, y up, mm) and
/// rotation (counter-clockwise degrees seen from the top, relative to the footprint as drawn by
/// tinyeda), after the comment lines in [`PNP_HEADER`]. Through-hole parts are listed too,
/// marked in the Type column.
pub fn pnp(d: &Design, b: &Board) -> String {
    let mut rows: Vec<(String, String)> = Vec::new();
    for pp in &b.parts {
        if !bought(d, pp.part) {
            continue;
        }
        let p = &d.parts[pp.part];
        let at = b.to_fab(pp.at);
        let kind = if p.pkg.is_smd() { "SMD" } else { "THT" };
        rows.push((
            p.refdes.clone(),
            format!(
                "{},{},{},{},{},{},top,{}\n",
                csv(&p.refdes),
                csv(&p.label_value()),
                csv(&p.pkg.name()),
                fmt_mm(round4(at.0)),
                fmt_mm(round4(at.1)),
                pp.rot,
                kind
            ),
        ));
    }
    rows.sort_by_key(|r| natural_key(&r.0));
    let mut out = String::from(PNP_HEADER);
    out.push_str("Designator,Value,Package,Mid X,Mid Y,Rotation,Layer,Type\n");
    for r in rows {
        out.push_str(&r.1);
    }
    out
}

fn round4(x: f64) -> f64 {
    let v = (x * 1e4).round() / 1e4;
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec!["R10", "R2", "C1", "R1"];
        v.sort_by_key(|s| natural_key(s));
        assert_eq!(v, vec!["C1", "R1", "R2", "R10"]);
        assert_eq!(csv("a,b"), "\"a,b\"");
    }

    #[test]
    fn simulation_only_parts_stay_out_of_the_bom() {
        let d = crate::elab::elaborate(
            "J1 = Header(1x2)
J1.1 ~ VCC
J1.2 ~ GND
R1 = R(1k)
RL = R(10, VIRTUAL)
V1 = V(5)
VCC ~ R1 ~ GND
VCC ~ RL ~ GND
VCC ~ V1 ~ GND
",
        )
        .unwrap();
        let b = bom(&d);
        assert!(b.contains("R1") && b.contains("J1"), "{}", b);
        assert!(!b.contains("RL") && !b.contains("V1"), "{}", b);
    }

    #[test]
    fn pnp_states_its_convention_and_rotates_counter_clockwise() {
        // R1 at rot 90: pad 1 (drawn on the left) must end up below pad 2 in y-up coordinates
        let src = "board 20x10\nJ1 = Header(1x2)\nJ1.1 ~ A\nJ1.2 ~ GND\nR1 = R(1k, 0805)\nA ~ R1 ~ GND\nplace R1 at 10 5 rot 90\n";
        let d = crate::elab::elaborate(src).unwrap();
        let l = crate::pcb::layout(&d).unwrap();
        let p = pnp(&d, &l.board);
        assert!(p.starts_with("# tinyeda pick-and-place") && p.contains("counter-clockwise") && p.contains("bottom-left"));
        let row = p.lines().find(|r| r.starts_with("R1,")).unwrap();
        let f: Vec<&str> = row.split(',').collect();
        assert_eq!(f[5], "90", "{}", row);
        let r1 = d.parts.iter().position(|x| x.refdes == "R1").unwrap();
        let fab = |k: usize| l.board.to_fab(l.board.pads.iter().find(|x| x.part == r1 && x.pin == Some(k)).unwrap().at);
        // the reported centre is the middle of the pads
        let (a, b) = (fab(0), fab(1));
        assert_eq!((f[3].parse::<f64>().unwrap(), f[4].parse::<f64>().unwrap()), ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0));
        // counter-clockwise by 90 degrees takes "left" to "down"
        assert!(a.1 < b.1 && (a.0 - b.0).abs() < 1e-9, "{:?} {:?}", a, b);
        // the data rows read as CSV once the comment lines are skipped
        let data: Vec<&str> = p.lines().filter(|l| !l.starts_with('#')).collect();
        assert!(data[0].starts_with("Designator,") && data.iter().all(|l| l.split(',').count() == 8));
    }
}
