//! Built-in part library, generated in code: part types, pins per package, symbols and simulation models.

use crate::pkg::Pkg;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinKind {
    In,
    Out,
    Io,
    PwrIn,
    PwrOut,
    Passive,
    OpenColl,
    Nc,
}

impl PinKind {
    pub fn code(self) -> &'static str {
        match self {
            PinKind::In => "i",
            PinKind::Out => "o",
            PinKind::Io => "io",
            PinKind::PwrIn => "p",
            PinKind::PwrOut => "po",
            PinKind::Passive => "pas",
            PinKind::OpenColl => "oc",
            PinKind::Nc => "nc",
        }
    }
    pub fn kicad(self) -> &'static str {
        match self {
            PinKind::In => "input",
            PinKind::Out => "output",
            PinKind::Io => "bidirectional",
            PinKind::PwrIn => "power_in",
            PinKind::PwrOut => "power_out",
            PinKind::Passive => "passive",
            PinKind::OpenColl => "open_collector",
            PinKind::Nc => "no_connect",
        }
    }
    fn from_code(s: &str) -> Option<PinKind> {
        Some(match s {
            "i" | "in" => PinKind::In,
            "o" | "out" => PinKind::Out,
            "io" | "b" => PinKind::Io,
            "p" | "pwr" => PinKind::PwrIn,
            "po" => PinKind::PwrOut,
            "pas" | "x" => PinKind::Passive,
            "oc" | "od" => PinKind::OpenColl,
            "nc" => PinKind::Nc,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PinDef {
    pub name: String,
    pub pads: Vec<String>,
    pub kind: PinKind,
    /// may be left unconnected without a warning
    pub optional: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sym {
    Resistor,
    Capacitor,
    CapPol,
    Inductor,
    Diode,
    Zener,
    Led,
    Npn,
    Pnp,
    Nmos,
    Pmos,
    Opamp,
    Box,
    Connector,
    Crystal,
    Switch,
    VSource,
    ISource,
    Hole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Ohm,
    Farad,
    Henry,
    Volt,
    Hertz,
    Text,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Passive,
    Discrete,
    Ic,
    Connector,
    Mechanical,
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimKind {
    None,
    R,
    C,
    L,
    Diode,
    Led,
    Npn,
    Pnp,
    Nmos,
    Pmos,
    Opamp,
    DualOpamp,
    Ne555,
    Ldo,
    VSrc,
    ISrc,
    Switch,
}

#[derive(Debug)]
pub struct TypeInfo {
    pub name: &'static str,
    pub prefix: &'static str,
    pub desc: &'static str,
    pub sym: Sym,
    pub value: ValueKind,
    pub cat: Category,
    pub default_pkg: &'static str,
    pub pkgs: &'static str,
    pub sim: SimKind,
    /// pin names for chains `a ~ PART ~ b` (left, right)
    pub chain: Option<(&'static str, &'static str)>,
}

macro_rules! t {
    ($n:expr, $p:expr, $d:expr, $s:ident, $v:ident, $c:ident, $dp:expr, $pk:expr, $sim:ident, $ch:expr) => {
        TypeInfo {
            name: $n,
            prefix: $p,
            desc: $d,
            sym: Sym::$s,
            value: ValueKind::$v,
            cat: Category::$c,
            default_pkg: $dp,
            pkgs: $pk,
            sim: SimKind::$sim,
            chain: $ch,
        }
    };
}

pub static TYPES: &[TypeInfo] = &[
    t!("R", "R", "resistor", Resistor, Ohm, Passive, "0603", "0402 0603 0805 1206 AXIAL", R, Some(("1", "2"))),
    t!("C", "C", "capacitor", Capacitor, Farad, Passive, "0603", "0402 0603 0805 1206 RADIAL-2.5 RADIAL-5", C, Some(("1", "2"))),
    t!("CP", "C", "polarized capacitor (+,-)", CapPol, Farad, Passive, "RADIAL-2.5", "RADIAL-2.5 RADIAL-5 1206 SMA", C, Some(("+", "-"))),
    t!("L", "L", "inductor", Inductor, Henry, Passive, "0805", "0402 0603 0805 1206 AXIAL", L, Some(("1", "2"))),
    t!("D", "D", "diode (A,K); zener=V for a zener", Diode, Text, Discrete, "SOD-123", "SOD-123 SMA 0805 1206 AXIAL AXIAL-7.62", Diode, Some(("A", "K"))),
    t!("LED", "D", "LED (A,K); value is the color", Led, Text, Discrete, "0805", "0603 0805 1206 LED-3MM LED-5MM", Led, Some(("A", "K"))),
    t!("NPN", "Q", "NPN transistor (B,E,C)", Npn, Text, Discrete, "SOT-23", "SOT-23", Npn, None),
    t!("PNP", "Q", "PNP transistor (B,E,C)", Pnp, Text, Discrete, "SOT-23", "SOT-23", Pnp, None),
    t!("NMOS", "Q", "N-channel MOSFET (G,S,D)", Nmos, Text, Discrete, "SOT-23", "SOT-23 TO-220", Nmos, None),
    t!("PMOS", "Q", "P-channel MOSFET (G,S,D)", Pmos, Text, Discrete, "SOT-23", "SOT-23 TO-220", Pmos, None),
    t!("Opamp", "U", "single op-amp (OUT,IN+,IN-,V+,V-)", Opamp, Text, Ic, "SOT-23-5", "SOT-23-5 SOIC-8 DIP-8", Opamp, None),
    t!("LM358", "U", "dual op-amp", Box, None, Ic, "SOIC-8", "SOIC-8 DIP-8 TSSOP-8", DualOpamp, None),
    t!("NE555", "U", "555 timer", Box, None, Ic, "SOIC-8", "SOIC-8 DIP-8", Ne555, None),
    t!("LDO", "U", "linear regulator; value is Vout (VIN,VOUT,GND[,EN])", Box, Volt, Ic, "SOT-223", "SOT-223 SOT-23-5 TO-220", Ldo, None),
    t!("ATtiny85", "U", "8-bit MCU", Box, None, Ic, "SOIC-8", "SOIC-8 DIP-8", None, None),
    t!("ATmega328P", "U", "8-bit MCU", Box, None, Ic, "TQFP-32", "TQFP-32", None, None),
    t!("HC595", "U", "74HC595 shift register", Box, None, Ic, "SOIC-16", "SOIC-16 TSSOP-16 DIP-16", None, None),
    t!("IC", "U", "generic IC: IC(PKG, pins=\"NAME/type ...\")", Box, Text, Ic, "", "*", None, None),
    t!("Crystal", "Y", "crystal; value is the frequency", Crystal, Hertz, Passive, "HC49", "HC49 XTAL-3225", None, Some(("1", "2"))),
    t!("Button", "SW", "push button (1,2)", Switch, None, Passive, "SW-6MM", "SW-6MM", Switch, Some(("1", "2"))),
    t!("Header", "J", "pin header: Header(1x4) or Header(2x5)", Connector, Text, Connector, "1x2", "1xN 2xN", None, None),
    t!("Terminal", "J", "5.08mm screw terminal: Terminal(2)", Connector, Text, Connector, "TERM-2", "TERM-N", None, None),
    t!("USBC", "J", "USB-C power-only receptacle (VBUS,GND,CC1,CC2)", Connector, None, Connector, "USB-C", "USB-C", None, None),
    t!("Barrel", "J", "DC barrel jack (VIN,GND,SW)", Connector, None, Connector, "BARREL", "BARREL", None, None),
    t!("Hole", "H", "mounting hole: Hole(M3)", Hole, Text, Mechanical, "MH-M3", "MH-M2 MH-M2.5 MH-M3", None, None),
    t!(
        "V",
        "V",
        "voltage source (+,-), simulation only: V(5), V(pulse=\"0 5 1m\"), V(sin=\"0 1 1k\")",
        VSource,
        Volt,
        Source,
        "VIRTUAL",
        "VIRTUAL",
        VSrc,
        Some(("+", "-"))
    ),
    t!("I", "I", "current source (+,-), simulation only", ISource, Text, Source, "VIRTUAL", "VIRTUAL", ISrc, Some(("+", "-"))),
];

pub fn type_info(name: &str) -> Option<&'static TypeInfo> {
    TYPES.iter().find(|t| t.name == name).or_else(|| {
        let l = name.to_ascii_lowercase();
        TYPES.iter().find(|t| t.name.to_ascii_lowercase() == l)
    })
}

fn infer_kind(name: &str) -> PinKind {
    let u = name.to_ascii_uppercase();
    let gnd = ["GND", "VSS", "AGND", "DGND", "PGND", "GNDA", "GNDD", "V-", "VEE"];
    let pwr = ["VCC", "VDD", "AVCC", "AVDD", "DVDD", "VDDA", "VDDIO", "VBAT", "V+", "VIN", "3V3", "5V"];
    if gnd.contains(&u.as_str()) || pwr.contains(&u.as_str()) {
        PinKind::PwrIn
    } else if u == "NC" || u == "DNC" {
        PinKind::Nc
    } else {
        PinKind::Io
    }
}

/// Parse a pin table like `"GND/p TRIG/i OUT/o RESET/i CTRL/i? THR/i DIS/oc VCC/p"`.
/// Entries map to pads in order; repeated names join pads into one pin.
pub fn parse_pin_table(table: &str, pads: &[String]) -> Result<Vec<PinDef>, String> {
    let entries: Vec<&str> = table.split_whitespace().collect();
    let has_ep = pads.last().map(|p| p == "EP").unwrap_or(false);
    let n_pads = pads.len();
    if entries.len() != n_pads && !(has_ep && entries.len() == n_pads - 1) {
        return Err(format!(
            "the pin table has {} entries but the package has {} pads{}",
            entries.len(),
            n_pads,
            if has_ep { " (the last one, EP, may be omitted)" } else { "" }
        ));
    }
    let mut pins: Vec<PinDef> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let (mut body, optional) = match e.strip_suffix('?') {
            Some(b) => (b, true),
            None => (*e, false),
        };
        let mut kind = None;
        if let Some((n, k)) = body.rsplit_once('/') {
            if !n.is_empty() {
                kind = Some(PinKind::from_code(k).ok_or_else(|| format!("unknown pin type '{}' in '{}'; use i o io p po pas oc nc", k, e))?);
                body = n;
            }
        }
        if body.is_empty() {
            return Err(format!("empty pin name in '{}'", e));
        }
        let kind = kind.unwrap_or_else(|| infer_kind(body));
        let pad = pads[i].clone();
        if let Some(p) = pins.iter_mut().find(|p| p.name == body) {
            if p.kind != kind {
                return Err(format!("pin '{}' is listed twice with different types", body));
            }
            p.pads.push(pad);
        } else {
            pins.push(PinDef { name: body.to_string(), pads: vec![pad], kind, optional: optional || kind == PinKind::Nc });
        }
    }
    if has_ep && entries.len() == n_pads - 1 {
        pins.push(PinDef { name: "EP".into(), pads: vec!["EP".into()], kind: PinKind::Passive, optional: true });
    }
    Ok(pins)
}

fn p(name: &str, pads: &[&str], kind: PinKind) -> PinDef {
    PinDef { name: name.into(), pads: pads.iter().map(|s| s.to_string()).collect(), kind, optional: kind == PinKind::Nc }
}

fn table(t: &str, pkg: &Pkg) -> Vec<PinDef> {
    parse_pin_table(t, &pkg.pads()).expect("built-in pin table")
}

/// Does `pkg` belong to the allowed family list of a type (`"0402 0603 1xN SOIC-8"`)?
pub fn pkg_allowed(ti: &TypeInfo, pkg: &Pkg) -> bool {
    // simulation-only loads: R, C and L with package VIRTUAL stay off the board and the BOM
    if pkg.is_virtual() && matches!(ti.name, "R" | "C" | "L") {
        return true;
    }
    if ti.pkgs == "*" {
        return !pkg.is_virtual();
    }
    let name = pkg.name();
    ti.pkgs.split_whitespace().any(|f| match f {
        "1xN" => matches!(pkg, Pkg::Header { rows: 1, .. }),
        "2xN" => matches!(pkg, Pkg::Header { rows: 2, .. }),
        "TERM-N" => matches!(pkg, Pkg::Terminal { .. }),
        _ => f == name,
    })
}

/// Pins for a built-in type in a given package. `table_arg` is the `pins=` argument for IC.
pub fn pins_for(ti: &TypeInfo, pkg: &Pkg, table_arg: Option<&str>) -> Result<Vec<PinDef>, String> {
    use PinKind::*;
    let two = |a: &str, b: &str| vec![p(a, &["1"], Passive), p(b, &["2"], Passive)];
    Ok(match ti.name {
        "R" | "C" | "L" => two("1", "2"),
        "CP" => two("+", "-"),
        // KiCad convention: pad 1 = cathode
        "D" | "LED" => vec![p("A", &["2"], Passive), p("K", &["1"], Passive)],
        "NPN" | "PNP" => vec![p("B", &["1"], Passive), p("E", &["2"], Passive), p("C", &["3"], Passive)],
        "NMOS" | "PMOS" => match pkg {
            Pkg::To220 => vec![p("G", &["1"], Passive), p("D", &["2"], Passive), p("S", &["3"], Passive)],
            _ => vec![p("G", &["1"], Passive), p("S", &["2"], Passive), p("D", &["3"], Passive)],
        },
        "Opamp" => match pkg {
            Pkg::Sot23 { pins: 5 } => table("OUT/o V-/p IN+/i IN-/i V+/p", pkg),
            _ => table("NC/nc IN-/i IN+/i V-/p NC/nc OUT/o V+/p NC/nc", pkg),
        },
        "LM358" => table("OUTA/o INA-/i INA+/i V-/p INB+/i INB-/i OUTB/o V+/p", pkg),
        "NE555" => table("GND/p TRIG/i OUT/o RESET/i CTRL/i? THR/i DIS/oc VCC/p", pkg),
        "LDO" => match pkg {
            Pkg::Sot223 => table("GND/p VOUT/po VIN/p VOUT/po", pkg),
            Pkg::Sot23 { pins: 5 } => table("VIN/p GND/p EN/i NC/nc VOUT/po", pkg),
            _ => table("VIN/p GND/p VOUT/po", pkg),
        },
        "ATtiny85" => table("PB5/io PB3/io PB4/io GND/p PB0/io PB1/io PB2/io VCC/p", pkg),
        "ATmega328P" => table(
            "PD3/io PD4/io VCC/p GND/p VCC/p GND/p PB6/io PB7/io PD5/io PD6/io PD7/io PB0/io PB1/io PB2/io PB3/io PB4/io \
             PB5/io AVCC/p ADC6/i? AREF/i? GND/p ADC7/i? PC0/io PC1/io PC2/io PC3/io PC4/io PC5/io PC6/io PD0/io PD1/io PD2/io",
            pkg,
        ),
        "HC595" => table("QB/o QC/o QD/o QE/o QF/o QG/o QH/o GND/p QHS/o SRCLR/i SRCLK/i RCLK/i OE/i SER/i QA/o VCC/p", pkg),
        "IC" => {
            let t = table_arg.ok_or("IC needs a pin table: IC(SOIC-8, pins=\"VCC GND SDA/io SCL/i ...\")")?;
            parse_pin_table(t, &pkg.pads())?
        }
        "Crystal" => match pkg {
            Pkg::Xtal3225 => {
                let mut g = p("GND", &["2", "4"], Passive);
                g.optional = true;
                vec![p("1", &["1"], Passive), g, p("2", &["3"], Passive)]
            }
            _ => two("1", "2"),
        },
        // Both pads of each contact get a track: the board does not rely on the connection
        // inside the switch (KiCad's check counts such a pad as unconnected otherwise).
        "Button" => vec![p("1", &["1", "2"], Passive), p("2", &["3", "4"], Passive)],
        "Header" | "Terminal" => pkg.pads().iter().map(|n| p(n, &[n.as_str()], Passive)).collect(),
        "USBC" => {
            let mut s = p("SHIELD", &["S1"], Passive);
            s.optional = true;
            vec![p("VBUS", &["A9", "B9"], PwrOut), p("GND", &["A12", "B12"], PwrOut), p("CC1", &["A5"], Passive), p("CC2", &["B5"], Passive), s]
        }
        "Barrel" => {
            let mut s = p("SW", &["3"], Passive);
            s.optional = true;
            vec![p("VIN", &["1"], PwrOut), p("GND", &["2"], PwrOut), s]
        }
        "Hole" => Vec::new(),
        "V" => vec![p("+", &[], PwrOut), p("-", &[], Passive)],
        "I" => vec![p("+", &[], Passive), p("-", &[], Passive)],
        _ => return Err(format!("no pin map for {}", ti.name)),
    })
}

/// One line per part type for `tinyeda parts`.
pub fn catalog() -> String {
    let mut s = String::new();
    for t in TYPES {
        s.push_str(&format!("{:<11}{:<3} {:<60} pkg: {}\n", t.name, t.prefix, t.desc, t.pkgs));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ne555_pins() {
        let ti = type_info("NE555").unwrap();
        let pins = pins_for(ti, &Pkg::Soic { pins: 8 }, None).unwrap();
        assert_eq!(pins.len(), 8);
        assert_eq!(pins[7].name, "VCC");
        assert!(pins.iter().find(|p| p.name == "CTRL").unwrap().optional);
    }
    #[test]
    fn duplicate_names_merge_pads() {
        let ti = type_info("ATmega328P").unwrap();
        let pins = pins_for(ti, &Pkg::parse("TQFP-32").unwrap(), None).unwrap();
        let gnd = pins.iter().find(|p| p.name == "GND").unwrap();
        assert_eq!(gnd.pads, vec!["4", "6", "21"]);
        assert_eq!(pins.len(), 32 - 3);
    }
    #[test]
    fn table_errors() {
        let pads: Vec<String> = (1..=8).map(|i| i.to_string()).collect();
        assert!(parse_pin_table("A B C", &pads).is_err());
        assert!(parse_pin_table("A/zz B C D E F G H", &pads).is_err());
        let pins = parse_pin_table("VCC GND SDA SCL A0 A1 A2 NC", &pads).unwrap();
        assert_eq!(pins[0].kind, PinKind::PwrIn);
        assert_eq!(pins[7].kind, PinKind::Nc);
    }
    #[test]
    fn ep_pad_optional() {
        let pkg = Pkg::parse("QFN-16").unwrap();
        let t = (1..=16).map(|i| format!("P{}", i)).collect::<Vec<_>>().join(" ");
        let pins = parse_pin_table(&t, &pkg.pads()).unwrap();
        assert_eq!(pins.len(), 17);
        assert!(pins[16].optional);
    }
}
