//! The elaborated design: parts, pins, nets, board settings and analysis requests.

use crate::diag::{Diag, Span};
use crate::library::{Category, PinDef, PinKind, TypeInfo};
use crate::pkg::Pkg;
use crate::units::fmt_si;

#[derive(Clone, Debug)]
pub struct Part {
    pub refdes: String,
    pub ty: &'static TypeInfo,
    /// user-facing type name (a `def` name or the built-in name)
    pub type_name: String,
    pub value: Option<f64>,
    pub value_text: String,
    pub pkg: Pkg,
    pub pins: Vec<PinDef>,
    pub params: Vec<(String, String)>,
    pub span: Span,
}

impl Part {
    pub fn param(&self, k: &str) -> Option<&str> {
        self.params.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.as_str())
    }
    pub fn param_f64(&self, k: &str) -> Option<f64> {
        self.param(k).and_then(|v| crate::units::parse_value(v).map(|x| x.0))
    }
    pub fn pin_index(&self, name: &str) -> Option<usize> {
        if let Some(i) = self.pins.iter().position(|p| p.name == name) {
            return Some(i);
        }
        if let Some(i) = self.pins.iter().position(|p| p.name.eq_ignore_ascii_case(name)) {
            return Some(i);
        }
        // fall back to a pad number: U1.8
        self.pins.iter().position(|p| p.pads.iter().any(|pad| pad == name))
    }
    pub fn is_virtual(&self) -> bool {
        self.pkg.is_virtual()
    }
    pub fn is_mechanical(&self) -> bool {
        self.ty.cat == Category::Mechanical
    }
    /// Short value for labels: "10k", "100n", "red", "NE555".
    pub fn label_value(&self) -> String {
        if !self.value_text.is_empty() {
            return self.value_text.clone();
        }
        self.type_name.clone()
    }
}

#[derive(Clone, Debug)]
pub struct Net {
    pub name: String,
    /// (part index, pin index)
    pub pins: Vec<(usize, usize)>,
    pub volt: Option<f64>,
    pub width: Option<f64>,
    pub clearance: Option<f64>,
    pub ground: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct BoardSpec {
    pub w: f64,
    pub h: f64,
    pub auto: bool,
    pub corner: f64,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Rules {
    pub track: f64,
    pub clearance: f64,
    pub via_d: f64,
    pub via_drill: f64,
    pub edge: f64,
    pub min_drill: f64,
    pub min_annular: f64,
    pub hole_clearance: f64,
    pub min_track: f64,
    pub pour_clearance: f64,
    pub grid: f64,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules {
            track: 0.25,
            clearance: 0.2,
            via_d: 0.6,
            via_drill: 0.3,
            edge: 0.3,
            min_drill: 0.3,
            min_annular: 0.13,
            hole_clearance: 0.25,
            min_track: 0.15,
            pour_clearance: 0.3,
            grid: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlaceSpec {
    At { x: f64, y: f64, rot: f64 },
    Rel { rel: String, other: usize, gap: f64 },
    Near { other: usize, pin: Option<usize> },
    Edge { side: String },
}

#[derive(Clone, Debug)]
pub struct Placement {
    pub part: usize,
    pub spec: PlaceSpec,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct PourSpec {
    pub net: Option<String>,
    pub top: bool,
    pub bottom: bool,
    pub explicit: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SimKind {
    Op,
    Tran {
        stop: f64,
        step: f64,
        ic_zero: bool,
    },
    /// small-signal sweep from `start` to `stop` Hz, `points` per decade
    Ac {
        start: f64,
        stop: f64,
        points: usize,
    },
}

#[derive(Clone, Debug)]
pub struct SimCmd {
    pub kind: SimKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Probe {
    V(usize),
    I(usize),
}

#[derive(Clone, Debug)]
pub struct Design {
    pub title: String,
    pub parts: Vec<Part>,
    pub nets: Vec<Net>,
    /// part -> pin -> net index
    pub pin_net: Vec<Vec<Option<usize>>>,
    /// part -> pin -> explicitly marked no-connect
    pub pin_nc: Vec<Vec<bool>>,
    /// where each pin was first connected (for diagnostics)
    pub pin_span: Vec<Vec<Span>>,
    pub board: Option<BoardSpec>,
    pub rules: Rules,
    pub places: Vec<Placement>,
    pub pour: PourSpec,
    pub sims: Vec<SimCmd>,
    pub probes: Vec<(Probe, Span)>,
    pub diags: Vec<Diag>,
}

impl Design {
    pub fn part_index(&self, refdes: &str) -> Option<usize> {
        self.parts.iter().position(|p| p.refdes == refdes)
    }
    pub fn net_index(&self, name: &str) -> Option<usize> {
        self.nets.iter().position(|n| n.name == name)
    }
    pub fn pin_label(&self, part: usize, pin: usize) -> String {
        format!("{}.{}", self.parts[part].refdes, self.parts[part].pins[pin].name)
    }
    pub fn pin_kind(&self, part: usize, pin: usize) -> PinKind {
        self.parts[part].pins[pin].kind
    }
    pub fn net_of(&self, part: usize, pin_name: &str) -> Option<usize> {
        let p = &self.parts[part];
        let i = p.pin_index(pin_name)?;
        self.pin_net[part][i]
    }
    /// Physical (non-virtual) parts that go on the board.
    pub fn board_parts(&self) -> Vec<usize> {
        (0..self.parts.len()).filter(|&i| !self.parts[i].is_virtual()).collect()
    }
    pub fn ground_net(&self) -> Option<usize> {
        self.nets.iter().position(|n| n.ground)
    }
    /// A net is "power" for drawing and checks: ground, has a declared voltage, or is driven by a power output.
    pub fn is_power_net(&self, n: usize) -> bool {
        let net = &self.nets[n];
        if net.ground || net.volt.is_some() {
            return true;
        }
        net.pins.iter().any(|&(pi, pn)| {
            let part = &self.parts[pi];
            if part.pins[pn].kind != PinKind::PwrOut || part.ty.cat == crate::library::Category::Connector {
                return false;
            }
            // only steady DC sources count as supplies
            if part.ty.name == "V" {
                return part.param("pulse").is_none() && part.param("sin").is_none() && part.value.map(|v| v != 0.0).unwrap_or(false);
            }
            true
        }) || is_power_name(&net.name)
    }
}

pub fn is_ground_name(n: &str) -> bool {
    matches!(n.to_ascii_uppercase().as_str(), "GND" | "AGND" | "DGND" | "PGND" | "GNDA" | "GNDD" | "VSS" | "0")
}

pub fn is_power_name(n: &str) -> bool {
    let u = n.to_ascii_uppercase();
    let u = u.as_str();
    matches!(u, "VCC" | "VDD" | "VBUS" | "VIN" | "VBAT" | "VSYS" | "VEE" | "VPP" | "V+" | "V-" | "AVCC" | "AVDD" | "VMOT" | "VM")
        || u.starts_with("+")
        || (u.starts_with('V') && u[1..].chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false))
        || (u.ends_with('V') && u.len() <= 5 && u.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false))
        || u.starts_with("3V3")
        || u.starts_with("5V")
}

pub fn fmt_value(v: f64, unit: &str) -> String {
    fmt_si(v, unit)
}
