//! KiCad 7 file export: a board (.kicad_pcb, version 20221018) with footprints, tracks, vias and
//! zone outlines, and a schematic (.kicad_sch, version 20230121) with one generic box symbol per
//! part and net labels on every pin. The schematic is meant for netlist hand-off, not as a
//! drawing; zones are written unfilled (KiCad fills them with the B key).
//!
//! Field order follows the KiCad s-expression documentation (dev-docs.kicad.org, file formats).
//! Board items carry `tstamp` identifiers, as the board format page and the 20221018 version use
//! (later versions write `uuid`; their readers accept both). Each footprint's `path` points at
//! its schematic symbol, so the two files are linked.

use crate::board::{Board, BOTTOM, TOP};
use crate::footprint::{Shape, Silk};
use crate::model::Design;
use std::fmt::Write;

/// Board placement on the KiCad page (mm), so the board does not sit on the sheet corner.
const OX: f64 = 50.0;
const OY: f64 = 50.0;

fn n(v: f64) -> String {
    let s = format!("{:.6}", v);
    let s = s.trim_end_matches('0');
    let s = s.strip_suffix('.').unwrap_or(s);
    if s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

fn q(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Deterministic UUIDs: a fixed prefix plus a counter.
struct Ids(u64);

/// UUID of the schematic symbol of part `i` (also the footprint `path` on the board).
fn sym_uuid(i: usize) -> String {
    format!("7e1ade0a-0000-4000-9000-{:012x}", i + 1)
}

/// KiCad electrical pin type.
fn pin_type(k: crate::library::PinKind) -> &'static str {
    use crate::library::PinKind::*;
    match k {
        In => "input",
        Out => "output",
        Io => "bidirectional",
        PwrIn => "power_in",
        PwrOut => "power_out",
        Passive => "passive",
        OpenColl => "open_collector",
        Nc => "no_connect",
    }
}

impl Ids {
    fn next(&mut self) -> String {
        self.0 += 1;
        format!("7e1ade0a-0000-4000-8000-{:012x}", self.0)
    }
}

const LAYERS: &str = r#"  (layers
    (0 "F.Cu" signal)
    (31 "B.Cu" signal)
    (32 "B.Adhes" user "B.Adhesive")
    (33 "F.Adhes" user "F.Adhesive")
    (34 "B.Paste" user)
    (35 "F.Paste" user)
    (36 "B.SilkS" user "B.Silkscreen")
    (37 "F.SilkS" user "F.Silkscreen")
    (38 "B.Mask" user)
    (39 "F.Mask" user)
    (44 "Edge.Cuts" user)
    (46 "B.CrtYd" user "B.Courtyard")
    (47 "F.CrtYd" user "F.Courtyard")
    (48 "B.Fab" user)
    (49 "F.Fab" user)
  )
"#;

fn layer_name(l: u8) -> &'static str {
    if l == TOP {
        "F.Cu"
    } else {
        "B.Cu"
    }
}

/// Width of a KiCad silkscreen character as a fraction of its height, chosen so that KiCad's
/// text is no wider than the box the label placement reserved for it.
const KICAD_CHAR_WIDTH: f64 = 0.85;

/// KiCad net code of design net `i` (0 is the unconnected net).
fn code(i: usize) -> usize {
    i + 1
}

/// Outline, courtyard, body and pads of a footprint, as they are written both into a board
/// (`rot` is the part's rotation, `pad_extra` gives a pad's net and pin function) and into the
/// footprint library (rotation 0, no nets).
fn footprint_items(s: &mut String, ids: &mut Ids, fp: &crate::footprint::Footprint, rot: i32, pad_extra: &dyn Fn(&crate::footprint::Pad) -> (String, String)) {
    let cy = fp.courtyard;
    for sk in &fp.silk {
        match sk {
            Silk::Line(a, e) => {
                let _ = writeln!(
                    s,
                    "    (fp_line (start {} {}) (end {} {}) (layer \"F.SilkS\") (stroke (width 0.15) (type solid)) (tstamp {}))",
                    n(a.0),
                    n(a.1),
                    n(e.0),
                    n(e.1),
                    ids.next()
                );
            }
            Silk::Circle(c, r) => {
                let _ = writeln!(
                    s,
                    "    (fp_circle (center {} {}) (end {} {}) (layer \"F.SilkS\") (stroke (width 0.1) (type solid)) (fill yes) (tstamp {}))",
                    n(c.0),
                    n(c.1),
                    n(c.0 + r),
                    n(c.1),
                    ids.next()
                );
            }
        }
    }
    let _ = writeln!(
        s,
        "    (fp_rect (start {} {}) (end {} {}) (layer \"F.CrtYd\") (stroke (width 0.05) (type solid)) (tstamp {}))",
        n(cy.0),
        n(cy.1),
        n(cy.2),
        n(cy.3),
        ids.next()
    );
    let by = fp.body;
    let _ = writeln!(
        s,
        "    (fp_rect (start {} {}) (end {} {}) (layer \"F.Fab\") (stroke (width 0.1) (type solid)) (tstamp {}))",
        n(by.0),
        n(by.1),
        n(by.2),
        n(by.3),
        ids.next()
    );
    for pad in &fp.pads {
        let shape = match pad.shape {
            Shape::Rect => "rect",
            Shape::Circle => "circle",
        };
        let (kind, layers, drill) = if pad.drill > 0.0 {
            ("thru_hole", "\"*.Cu\" \"*.Mask\"", format!(" (drill {})", n(pad.drill)))
        } else {
            ("smd", "\"F.Cu\" \"F.Paste\" \"F.Mask\"", String::new())
        };
        let (net_s, pinfn) = pad_extra(pad);
        let _ = writeln!(
            s,
            "    (pad {} {} {} (at {} {} {}) (size {} {}){} (layers {}){} (tstamp {}){})",
            q(&pad.name),
            kind,
            shape,
            n(pad.at.0),
            n(pad.at.1),
            rot,
            n(pad.size.0),
            n(pad.size.1),
            drill,
            layers,
            net_s,
            ids.next(),
            pinfn
        );
    }
    for (c, dia) in &fp.holes {
        let _ = writeln!(
            s,
            "    (pad \"\" np_thru_hole circle (at {} {}) (size {} {}) (drill {}) (layers \"*.Cu\" \"*.Mask\") (tstamp {}))",
            n(c.0),
            n(c.1),
            n(*dia),
            n(*dia),
            n(*dia),
            ids.next()
        );
    }
}

pub fn pcb(d: &Design, b: &Board) -> String {
    let mut ids = Ids(0x1000);
    let mut s = String::new();
    s.push_str("(kicad_pcb (version 20221018) (generator tinyeda)\n");
    s.push_str("  (general (thickness 1.6))\n  (paper \"A4\")\n");
    let _ = writeln!(s, "  (title_block (title {}))", q(&d.title));
    s.push_str(LAYERS);
    let _ = writeln!(s, "  (setup (pad_to_mask_clearance {})\n    (pcbplotparams (outputdirectory \"gerber/\")))", n(crate::gerber::MASK_MARGIN));
    s.push_str("  (net 0 \"\")\n");
    for (i, net) in d.nets.iter().enumerate() {
        let _ = writeln!(s, "  (net {} {})", code(i), q(&net.name));
    }
    // KiCad gives every pad of an unconnected pin a net of its own; the board carries the same
    // names, so that it agrees with the netlist KiCad makes from the schematic.
    let mut loose: Vec<(usize, String, String)> = Vec::new(); // (part, pad, net name)
    for pp in &b.parts {
        let part = &d.parts[pp.part];
        for pad in &pp.fp.pads {
            if let Some(k) = part.pins.iter().position(|pin| pin.pads.iter().any(|x| x == &pad.name)) {
                if d.pin_net[pp.part][k].is_none() && part.pins[k].kind != crate::library::PinKind::Nc {
                    loose.push((pp.part, pad.name.clone(), format!("unconnected-({}-{}-Pad{})", part.refdes, part.pins[k].name, pad.name)));
                }
            }
        }
    }
    for (k, (_, _, name)) in loose.iter().enumerate() {
        let _ = writeln!(s, "  (net {} {})", code(d.nets.len() + k), q(name));
    }
    let labels = crate::pcb::ref_labels(d, b);
    for (pi, pp) in b.parts.iter().enumerate() {
        let part = &d.parts[pp.part];
        let fp = &pp.fp;
        let _ = writeln!(
            s,
            "  (footprint {} (layer \"F.Cu\") (tedit 0) (tstamp {}) (at {} {} {})",
            q(&format!("tinyeda:{}", fp.name)),
            ids.next(),
            n(OX + pp.at.0),
            n(OY + pp.at.1),
            pp.rot
        );
        let _ = writeln!(s, "    (path {})", q(&format!("/{}", sym_uuid(pp.part))));
        let smd = fp.pads.iter().all(|p| p.drill <= 0.0) && fp.holes.is_empty();
        // mounting holes and the like are not bought: the schematic symbol says the same
        let no_bom = if crate::fab::bought(d, pp.part) { "" } else { " exclude_from_bom" };
        let _ = writeln!(s, "    (attr {}{})", if smd { "smd" } else { "through_hole" }, no_bom);
        let cy = fp.courtyard;
        // The reference is where the Gerber silkscreen has it (upright, whatever the part's
        // rotation). Without a clear spot it is on the fabrication layer only, as in the Gerbers.
        match &labels[pi] {
            Some(l) => {
                let centre = ((l.rect.0 + l.rect.2) / 2.0 - pp.at.0, (l.rect.1 + l.rect.3) / 2.0 - pp.at.1);
                let local = crate::board::rotate(centre, -pp.rot);
                let _ = writeln!(
                    s,
                    "    (fp_text reference {} (at {} {}) (layer \"F.SilkS\") (effects (font (size {} {}) (thickness {}))) (tstamp {}))",
                    q(&part.refdes),
                    n(local.0),
                    n(local.1),
                    n(l.size),
                    n(l.size * KICAD_CHAR_WIDTH),
                    n(l.size * 0.13),
                    ids.next()
                );
            }
            None => {
                let _ = writeln!(
                    s,
                    "    (fp_text reference {} (at 0 0) (layer \"F.Fab\") (effects (font (size 0.8 0.8) (thickness 0.12))) (tstamp {}))",
                    q(&part.refdes),
                    ids.next()
                );
            }
        }
        let _ = writeln!(
            s,
            "    (fp_text value {} (at 0 {} {}) (layer \"F.Fab\") (effects (font (size 1 1) (thickness 0.15))) (tstamp {}))",
            q(&part.label_value()),
            n(cy.3 + 1.2),
            pp.rot,
            ids.next()
        );
        let pad_extra = |pad: &crate::footprint::Pad| -> (String, String) {
            let pin = part.pins.iter().position(|pin| pin.pads.iter().any(|x| x == &pad.name));
            let net_s = match pin.and_then(|k| d.pin_net[pp.part][k]) {
                Some(i) => format!(" (net {} {})", code(i), q(&d.nets[i].name)),
                None => match loose.iter().position(|(part, name, _)| *part == pp.part && name == &pad.name) {
                    Some(k) => format!(" (net {} {})", code(d.nets.len() + k), q(&loose[k].2)),
                    None => String::new(),
                },
            };
            let pinfn = pin.map(|k| format!(" (pinfunction {}) (pintype {})", q(&part.pins[k].name), q(pin_type(part.pins[k].kind)))).unwrap_or_default();
            (net_s, pinfn)
        };
        footprint_items(&mut s, &mut ids, fp, pp.rot, &pad_extra);
        s.push_str("  )\n");
    }
    // outline
    let o = b.outline();
    for i in 0..o.len() {
        let (a, e) = (o[i], o[(i + 1) % o.len()]);
        let _ = writeln!(
            s,
            "  (gr_line (start {} {}) (end {} {}) (layer \"Edge.Cuts\") (width 0.1) (tstamp {}))",
            n(OX + a.0),
            n(OY + a.1),
            n(OX + e.0),
            n(OY + e.1),
            ids.next()
        );
    }
    for t in &b.tracks {
        let _ = writeln!(
            s,
            "  (segment (start {} {}) (end {} {}) (width {}) (layer {}) (net {}) (tstamp {}))",
            n(OX + t.a.0),
            n(OY + t.a.1),
            n(OX + t.b.0),
            n(OY + t.b.1),
            n(t.w),
            q(layer_name(t.layer)),
            code(t.net),
            ids.next()
        );
    }
    for v in &b.vias {
        let _ = writeln!(
            s,
            "  (via (at {} {}) (size {}) (drill {}) (layers \"F.Cu\" \"B.Cu\") (net {}) (tstamp {}))",
            n(OX + v.at.0),
            n(OY + v.at.1),
            n(v.d),
            n(v.drill),
            code(v.net),
            ids.next()
        );
    }
    for p in &b.pours {
        let net = &d.nets[p.net];
        let clearance = d.rules.pour_clearance.max(Board::net_clearance(d, p.net));
        let _ = writeln!(
            s,
            "  (zone (net {}) (net_name {}) (layer {}) (tstamp {}) (hatch edge 0.5)\n    (connect_pads (clearance {}))\n    (min_thickness 0.25) (filled_areas_thickness no)\n    (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))",
            code(p.net),
            q(&net.name),
            q(layer_name(if p.layer == BOTTOM { BOTTOM } else { TOP })),
            ids.next(),
            n(clearance)
        );
        s.push_str("    (polygon (pts");
        for pt in &o {
            let _ = write!(s, " (xy {} {})", n(OX + pt.0), n(OY + pt.1));
        }
        s.push_str("))\n  )\n");
    }
    s.push_str(")\n");
    s
}

// ------------------------------------------------------------------ schematic

const G: f64 = 2.54;

struct SymDef {
    lib_id: String,
    /// (pad number, pin name, side: true = left, row)
    pins: Vec<(String, String, bool, usize)>,
    rows: usize,
}

fn sym_def(d: &Design, i: usize) -> SymDef {
    let p = &d.parts[i];
    let mut pads: Vec<(String, String)> = Vec::new();
    for pin in &p.pins {
        for pad in &pin.pads {
            pads.push((pad.clone(), pin.name.clone()));
        }
    }
    let left = pads.len().div_ceil(2);
    let mut pins = Vec::new();
    for (k, (pad, name)) in pads.iter().enumerate() {
        if k < left {
            pins.push((pad.clone(), name.clone(), true, k));
        } else {
            pins.push((pad.clone(), name.clone(), false, k - left));
        }
    }
    SymDef { lib_id: format!("tinyeda:{}_{}", clean(&p.type_name), clean(&p.pkg.name())), pins, rows: left.max(1) }
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect()
}

impl SymDef {
    /// Rows above the symbol origin. Counting in whole rows keeps every pin on the 2.54 mm grid
    /// and on a row of its own, also when the number of rows is even.
    fn above(&self) -> usize {
        (self.rows - 1) / 2
    }

    /// Pin connection point in symbol coordinates (y up, as KiCad symbol libraries use).
    fn pin_pos(&self, left: bool, row: usize) -> (f64, f64) {
        (if left { -4.0 * G } else { 4.0 * G }, (self.above() as f64 - row as f64) * G)
    }

    /// Top and bottom edge of the box (y up).
    fn edges(&self) -> (f64, f64) {
        ((self.above() + 1) as f64 * G, -((self.rows - self.above()) as f64) * G)
    }
}

/// KiCad pin types of a part's pads. KiCad's rule check reports two power outputs on one net,
/// so of several power output pins with one name (the VBUS pins of a USB-C socket, a
/// regulator's output pin and tab) only the first keeps the type; the others are passive.
fn pad_types(p: &crate::model::Part) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    let mut driving: Vec<&str> = Vec::new();
    for pin in &p.pins {
        for pad in &pin.pads {
            let mut kind = pin_type(pin.kind);
            if pin.kind == crate::library::PinKind::PwrOut {
                if driving.contains(&pin.name.as_str()) {
                    kind = "passive";
                } else {
                    driving.push(&pin.name);
                }
            }
            out.push((pad.clone(), kind));
        }
    }
    out
}

/// A net label. Global labels give the net the bare name (`VBUS`), as the board has it; a local
/// label would make it `/VBUS` and KiCad would report every pad as a net conflict.
fn label(out: &mut String, ids: &mut Ids, name: &str, x: f64, y: f64, rot: u32) {
    let justify = if rot == 180 || rot == 270 { "right" } else { "left" };
    let _ = writeln!(
        out,
        "  (global_label {} (shape passive) (at {} {} {})\n    (effects (font (size 1.27 1.27)) (justify {}))\n    (uuid {})\n    (property \"Intersheetrefs\" \"${{INTERSHEET_REFS}}\" (at {} {} 0) (effects (font (size 1.27 1.27)) hide))\n  )",
        q(name),
        n(x),
        n(y),
        rot,
        justify,
        ids.next(),
        n(x),
        n(y)
    );
}

/// Nets that a KiCad power flag must mark as driven: a power input sits on them and no power
/// output does. tinyeda's own check (E304) accepts exactly these when they are ground or have a
/// declared voltage, i.e. when the script says the supply comes in from outside.
fn flagged_nets(d: &Design) -> Vec<usize> {
    use crate::library::PinKind::{PwrIn, PwrOut};
    // a simulation source has no pads, so it has no pin in the KiCad schematic and drives nothing there
    let has = |i: usize, want| d.nets[i].pins.iter().any(|&(p, k)| d.parts[p].pins[k].kind == want && !d.parts[p].pins[k].pads.is_empty());
    (0..d.nets.len()).filter(|&i| has(i, PwrIn) && !has(i, PwrOut)).collect()
}

const FLAG_ID: &str = "tinyeda:PWR_FLAG";

const FLAG_SYMBOL: &str = r##"    (symbol "tinyeda:PWR_FLAG" (power) (pin_numbers hide) (pin_names (offset 0) hide) (in_bom yes) (on_board yes)
      (property "Reference" "#FLG" (id 0) (at 0 1.905 0) (effects (font (size 1.27 1.27)) hide))
      (property "Value" "PWR_FLAG" (id 1) (at 0 3.81 0) (effects (font (size 1.27 1.27))))
      (property "Footprint" "" (id 2) (at 0 0 0) (effects (font (size 1.27 1.27)) hide))
      (property "Datasheet" "" (id 3) (at 0 0 0) (effects (font (size 1.27 1.27)) hide))
      (symbol "PWR_FLAG_0_0" (pin power_out line (at 0 0 90) (length 0) (name "pwr" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27))))))
      (symbol "PWR_FLAG_0_1" (polyline (pts (xy 0 0) (xy 0 1.27) (xy -1.016 1.905) (xy 0 2.54) (xy 1.016 1.905) (xy 0 1.27)) (stroke (width 0) (type default)) (fill (type none))))
    )
"##;

/// The symbol definitions of a design: with `prefix` "tinyeda:" for the copy a schematic
/// carries, with "" for the symbol library file.
fn lib_symbols(d: &Design, defs: &[SymDef], flag: bool, prefix: &str) -> String {
    let mut s = String::new();
    let mut done: Vec<String> = Vec::new();
    for (i, def) in defs.iter().enumerate() {
        if done.contains(&def.lib_id) {
            continue;
        }
        done.push(def.lib_id.clone());
        let p = &d.parts[i];
        let short = def.lib_id.trim_start_matches("tinyeda:").to_string();
        let (top, bottom) = def.edges();
        let types = pad_types(p);
        let _ = writeln!(s, "    (symbol {} (pin_names (offset 0.508)) (in_bom yes) (on_board yes)", q(&format!("{}{}", prefix, short)));
        let _ = writeln!(s, "      (property \"Reference\" {} (id 0) (at 0 {} 0) (effects (font (size 1.27 1.27))))", q(p.ty.prefix), n(top + 1.27));
        let _ = writeln!(s, "      (property \"Value\" {} (id 1) (at 0 {} 0) (effects (font (size 1.27 1.27))))", q(&p.type_name), n(bottom - 1.27));
        s.push_str("      (property \"Footprint\" \"\" (id 2) (at 0 0 0) (effects (font (size 1.27 1.27)) hide))\n");
        s.push_str("      (property \"Datasheet\" \"\" (id 3) (at 0 0 0) (effects (font (size 1.27 1.27)) hide))\n");
        let _ = writeln!(
            s,
            "      (symbol {} (rectangle (start {} {}) (end {} {}) (stroke (width 0.254) (type default)) (fill (type background))))",
            q(&format!("{}_0_1", short)),
            n(-3.0 * G),
            n(top),
            n(3.0 * G),
            n(bottom)
        );
        let _ = writeln!(s, "      (symbol {}", q(&format!("{}_1_1", short)));
        for (pad, name, left, row) in &def.pins {
            let (x, y) = def.pin_pos(*left, *row);
            let kind = types.iter().find(|(x, _)| x == pad).map(|(_, k)| *k).unwrap_or("passive");
            let _ = writeln!(
                s,
                "        (pin {} line (at {} {} {}) (length {}) (name {} (effects (font (size 1.016 1.016)))) (number {} (effects (font (size 1.016 1.016)))))",
                kind,
                n(x),
                n(y),
                if *left { 0 } else { 180 },
                n(G),
                q(name),
                q(pad)
            );
        }
        s.push_str("      )\n    )\n");
    }
    if flag {
        s.push_str(&FLAG_SYMBOL.replace("tinyeda:", prefix));
    }
    s
}

/// The files that make a build directory a KiCad project with a library of its own: project
/// file, library tables, the symbol library and one footprint file per package. With them
/// KiCad finds every symbol and footprint the schematic and the board name (`tinyeda:...`);
/// without them it warns on each that the library is not configured.
pub fn project_files(d: &Design, b: &Board, base: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    out.push((
        format!("{}.kicad_pro", base),
        format!("{{\n  \"meta\": {{\n    \"filename\": {},\n    \"version\": 1\n  }}\n}}\n", q(&format!("{}.kicad_pro", base))),
    ));
    out.push(("sym-lib-table".into(), "(sym_lib_table\n  (lib (name \"tinyeda\")(type \"KiCad\")(uri \"${KIPRJMOD}/tinyeda.kicad_sym\")(options \"\")(descr \"Symbols of this design, written by tinyeda\"))\n)\n".into()));
    out.push(("fp-lib-table".into(), "(fp_lib_table\n  (lib (name \"tinyeda\")(type \"KiCad\")(uri \"${KIPRJMOD}/tinyeda.pretty\")(options \"\")(descr \"Footprints of this design, written by tinyeda\"))\n)\n".into()));
    let defs: Vec<SymDef> = (0..d.parts.len()).map(|i| sym_def(d, i)).collect();
    let mut sym = String::from("(kicad_symbol_lib (version 20220914) (generator tinyeda)\n");
    sym.push_str(&lib_symbols(d, &defs, !flagged_nets(d).is_empty(), ""));
    sym.push_str(")\n");
    out.push(("tinyeda.kicad_sym".into(), sym));
    let mut done: Vec<&str> = Vec::new();
    for pp in &b.parts {
        let fp = &pp.fp;
        if done.contains(&fp.name.as_str()) {
            continue;
        }
        done.push(&fp.name);
        let mut ids = Ids(0x2000);
        let mut s = String::new();
        let _ = writeln!(s, "(footprint {} (version 20221018) (generator tinyeda) (layer \"F.Cu\")", q(&fp.name));
        let smd = fp.pads.iter().all(|p| p.drill <= 0.0) && fp.holes.is_empty();
        let no_bom = if crate::fab::bought(d, pp.part) { "" } else { " exclude_from_bom" };
        let _ = writeln!(s, "    (attr {}{})", if smd { "smd" } else { "through_hole" }, no_bom);
        let cy = fp.courtyard;
        let _ = writeln!(
            s,
            "    (fp_text reference \"REF**\" (at 0 {}) (layer \"F.SilkS\") (effects (font (size 1 0.85) (thickness 0.13))) (tstamp {}))",
            n(cy.1 - 0.8),
            ids.next()
        );
        let _ = writeln!(
            s,
            "    (fp_text value {} (at 0 {}) (layer \"F.Fab\") (effects (font (size 1 1) (thickness 0.15))) (tstamp {}))",
            q(&fp.name),
            n(cy.3 + 1.2),
            ids.next()
        );
        footprint_items(&mut s, &mut ids, fp, 0, &|_| (String::new(), String::new()));
        s.push_str(")\n");
        out.push((format!("tinyeda.pretty/{}.kicad_mod", fp.name), s));
    }
    out
}

pub fn schematic(d: &Design, project: &str) -> String {
    let mut ids = Ids(0x1);
    let root = ids.next();
    let defs: Vec<SymDef> = (0..d.parts.len()).map(|i| sym_def(d, i)).collect();
    let flags = flagged_nets(d);
    let mut s = String::new();
    s.push_str("(kicad_sch (version 20230121) (generator tinyeda)\n");
    let _ = writeln!(s, "  (uuid {})", root);
    s.push_str("  (paper \"A2\")\n");
    let _ = writeln!(s, "  (title_block (title {}))", q(&d.title));
    s.push_str("  (lib_symbols\n");
    s.push_str(&lib_symbols(d, &defs, !flags.is_empty(), "tinyeda:"));
    s.push_str("  )\n");
    let mut labels = String::new();
    // power flags in a row above the parts, each with the label of its net hanging below it
    for (k, &ni) in flags.iter().enumerate() {
        let (x, y) = (10.0 * G + k as f64 * 8.0 * G, 8.0 * G);
        let reference = format!("#FLG{:02}", k + 1);
        let _ = writeln!(s, "  (symbol (lib_id {}) (at {} {} 0) (unit 1) (in_bom yes) (on_board yes)", q(FLAG_ID), n(x), n(y));
        let _ = writeln!(s, "    (uuid {})", ids.next());
        let _ = writeln!(s, "    (property \"Reference\" {} (id 0) (at {} {} 0) (effects (font (size 1.27 1.27)) hide))", q(&reference), n(x), n(y - 1.905));
        let _ = writeln!(s, "    (property \"Value\" \"PWR_FLAG\" (id 1) (at {} {} 0) (effects (font (size 1.27 1.27))))", n(x), n(y - 3.81));
        let _ = writeln!(s, "    (property \"Footprint\" \"\" (id 2) (at {} {} 0) (effects (font (size 1.27 1.27)) hide))", n(x), n(y));
        let _ = writeln!(s, "    (property \"Datasheet\" \"\" (id 3) (at {} {} 0) (effects (font (size 1.27 1.27)) hide))", n(x), n(y));
        let _ = writeln!(s, "    (pin \"1\" (uuid {}))", ids.next());
        let _ = writeln!(s, "    (instances (project {} (path {} (reference {}) (unit 1))))\n  )", q(project), q(&format!("/{}", root)), q(&reference));
        label(&mut labels, &mut ids, &d.nets[ni].name, x, y, 270);
    }
    // parts on a grid, a label on every connected pin and a no-connect mark on every other
    let cols = ((d.parts.len() as f64).sqrt().ceil() as usize).max(1);
    let col_w = 20.0 * G;
    let mut row_y = 20.0 * G;
    let mut row_h: f64 = 0.0;
    for (i, def) in defs.iter().enumerate() {
        let p = &d.parts[i];
        if i % cols == 0 && i > 0 {
            row_y += row_h + 4.0 * G;
            row_h = 0.0;
        }
        row_h = row_h.max((def.rows as f64 + 1.0) * G);
        let x = 10.0 * G + (i % cols) as f64 * col_w;
        let y = row_y + def.above() as f64 * G;
        let (top, bottom) = def.edges();
        // simulation sources and other parts without a footprint are not on the board
        let on_board = !p.is_virtual();
        let in_bom = crate::fab::bought(d, i);
        let yn = |v: bool| if v { "yes" } else { "no" };
        let _ = writeln!(s, "  (symbol (lib_id {}) (at {} {} 0) (unit 1) (in_bom {}) (on_board {})", q(&def.lib_id), n(x), n(y), yn(in_bom), yn(on_board));
        let _ = writeln!(s, "    (uuid {})", sym_uuid(i));
        let _ = writeln!(s, "    (property \"Reference\" {} (id 0) (at {} {} 0) (effects (font (size 1.27 1.27))))", q(&p.refdes), n(x), n(y - top - 1.27));
        let _ =
            writeln!(s, "    (property \"Value\" {} (id 1) (at {} {} 0) (effects (font (size 1.27 1.27))))", q(&p.label_value()), n(x), n(y - bottom + 1.27));
        let footprint = if on_board { format!("tinyeda:{}", p.pkg.name()) } else { String::new() };
        let _ = writeln!(s, "    (property \"Footprint\" {} (id 2) (at {} {} 0) (effects (font (size 1.27 1.27)) hide))", q(&footprint), n(x), n(y));
        let _ = writeln!(s, "    (property \"Datasheet\" \"\" (id 3) (at {} {} 0) (effects (font (size 1.27 1.27)) hide))", n(x), n(y));
        for (pad, _, _, _) in &def.pins {
            let _ = writeln!(s, "    (pin {} (uuid {}))", q(pad), ids.next());
        }
        let _ = writeln!(s, "    (instances (project {} (path {} (reference {}) (unit 1))))\n  )", q(project), q(&format!("/{}", root)), q(&p.refdes));
        for (pad, name, left, row) in &def.pins {
            let (px, py) = def.pin_pos(*left, *row);
            let (ax, ay) = (x + px, y - py);
            let k = p.pins.iter().position(|pin| &pin.name == name && pin.pads.contains(pad));
            match k.and_then(|k| d.pin_net[i][k]) {
                Some(ni) => label(&mut labels, &mut ids, &d.nets[ni].name, ax, ay, if *left { 180 } else { 0 }),
                None => {
                    let _ = writeln!(labels, "  (no_connect (at {} {}) (uuid {}))", n(ax), n(ay), ids.next());
                }
            }
        }
    }
    s.push_str(&labels);
    s.push_str("  (sheet_instances (path \"/\" (page \"1\")))\n");
    s.push_str(")\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_and_numbers() {
        assert_eq!(q("a\"b"), "\"a\\\"b\"");
        assert_eq!(n(1.5), "1.5");
        assert_eq!(n(-0.0), "0");
        let mut ids = Ids(0);
        assert_eq!(ids.next().len(), 36);
    }

    /// Found by KiCad's own check: with an even number of rows two pins shared one position, so
    /// KiCad joined their nets.
    #[test]
    fn every_pin_has_its_own_grid_point() {
        for rows in 1..=40usize {
            let def = SymDef { lib_id: String::new(), pins: Vec::new(), rows };
            let ys: Vec<i64> = (0..rows).map(|r| (def.pin_pos(true, r).1 / G * 1000.0).round() as i64).collect();
            assert!(ys.iter().all(|y| y % 1000 == 0), "rows={rows}: off the grid");
            assert!(ys.windows(2).all(|w| w[0] - w[1] == 1000), "rows={rows}: pins not one row apart");
            let (top, bottom) = def.edges();
            assert!(top > def.pin_pos(true, 0).1 && bottom < def.pin_pos(true, rows - 1).1);
        }
    }
}
