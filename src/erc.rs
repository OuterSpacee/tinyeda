//! Electrical rule check.

use std::collections::HashSet;

use crate::diag::{Diag, Severity, Span};
use crate::library::{Category, PinKind};
use crate::model::Design;
use crate::units::fmt_si;

pub fn check(d: &Design) -> Vec<Diag> {
    let mut out = Vec::new();
    unconnected(d, &mut out);
    single_pin_nets(d, &mut out);
    shorted_outputs(d, &mut out);
    undriven_power(d, &mut out);
    decoupling(d, &mut out);
    led_limit(d, &mut out);
    values(d, &mut out);
    i2c_pullups(d, &mut out);
    out.sort_by(|a, b| (a.span, a.sev, a.code, &a.msg).cmp(&(b.span, b.sev, b.code, &b.msg)));
    out
}

fn type_is(d: &Design, p: usize, names: &[&str]) -> bool {
    names.contains(&d.parts[p].ty.name)
}

fn net_volt(d: &Design, n: usize) -> Option<f64> {
    let net = &d.nets[n];
    if net.ground {
        return Some(0.0);
    }
    if let Some(v) = net.volt {
        return Some(v);
    }
    // regulator outputs define their net voltage
    for &(p, k) in &net.pins {
        let part = &d.parts[p];
        if part.ty.name == "LDO" && part.pins[k].name == "VOUT" {
            return part.value;
        }
        if part.ty.name == "V" && part.pins[k].name == "+" {
            if let Some(m) = d.parts[p].pins.iter().position(|x| x.name == "-") {
                if d.pin_net[p][m].map(|g| d.nets[g].ground).unwrap_or(false) {
                    return part.value;
                }
            }
        }
    }
    None
}

fn unconnected(d: &Design, out: &mut Vec<Diag>) {
    for (pi, p) in d.parts.iter().enumerate() {
        for (k, pin) in p.pins.iter().enumerate() {
            if d.pin_net[pi][k].is_some() || d.pin_nc[pi][k] || pin.optional || pin.kind == PinKind::Nc {
                continue;
            }
            let soft = p.ty.cat == Category::Connector
                || (p.ty.cat == Category::Ic && matches!(pin.kind, PinKind::Io | PinKind::Out | PinKind::OpenColl | PinKind::Passive));
            let msg = format!("{}.{} ({} pin of {} {}) is not connected", p.refdes, pin.name, kind_word(pin.kind), p.refdes, p.type_name);
            let hint = format!("connect it, e.g. `{}.{} ~ NET`, or mark it unused with `nc {}.{}`", p.refdes, pin.name, p.refdes, pin.name);
            if soft {
                out.push(Diag::warn("W300", p.span, msg, hint));
            } else {
                out.push(Diag::error("E300", p.span, msg, hint));
            }
        }
    }
}

fn kind_word(k: PinKind) -> &'static str {
    match k {
        PinKind::In => "input",
        PinKind::Out => "output",
        PinKind::Io => "I/O",
        PinKind::PwrIn => "power",
        PinKind::PwrOut => "power output",
        PinKind::Passive => "passive",
        PinKind::OpenColl => "open-collector",
        PinKind::Nc => "unused",
    }
}

fn single_pin_nets(d: &Design, out: &mut Vec<Diag>) {
    for n in &d.nets {
        if n.pins.len() == 1 && n.volt.is_none() {
            let (p, k) = n.pins[0];
            out.push(Diag::warn(
                "W301",
                d.pin_span[p][k],
                format!("net {} has only one pin ({})", n.name, d.pin_label(p, k)),
                format!("connect another pin to {} or mark the pin `nc {}`", n.name, d.pin_label(p, k)),
            ));
        }
        if n.pins.is_empty() && !n.ground && n.volt.is_none() {
            out.push(Diag::warn("W302", n.span, format!("net {} has no pins", n.name), "remove it or connect pins to it"));
        }
    }
}

fn shorted_outputs(d: &Design, out: &mut Vec<Diag>) {
    for n in &d.nets {
        let drivers: Vec<String> = n
            .pins
            .iter()
            .filter(|&&(p, k)| {
                let kind = d.parts[p].pins[k].kind;
                kind == PinKind::Out || (kind == PinKind::PwrOut && !n.ground)
            })
            .map(|&(p, k)| d.pin_label(p, k))
            .collect();
        // the two outputs of a single multi-pad pin are one driver; dedupe by label
        let uniq: Vec<&String> = {
            let mut s = HashSet::new();
            drivers.iter().filter(|x| s.insert(x.as_str())).collect()
        };
        if uniq.len() >= 2 {
            let (p, k) = n.pins[0];
            out.push(Diag::error(
                "E303",
                d.pin_span[p][k],
                format!("outputs {} drive the same net {}", uniq.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" and "), n.name),
                "give each output its own net; join them through resistors or a diode if they must share a load",
            ));
        }
    }
}

fn undriven_power(d: &Design, out: &mut Vec<Diag>) {
    for n in &d.nets {
        if n.ground || n.volt.is_some() {
            continue;
        }
        let has_driver = n.pins.iter().any(|&(p, k)| d.parts[p].pins[k].kind == PinKind::PwrOut);
        if has_driver {
            continue;
        }
        if let Some(&(p, k)) = n.pins.iter().find(|&&(p, k)| d.parts[p].pins[k].kind == PinKind::PwrIn) {
            out.push(Diag::error(
                "E304",
                d.pin_span[p][k],
                format!("power pin {} is on net {}, which nothing drives", d.pin_label(p, k), n.name),
                format!("if {} comes in through a connector, declare it: `net {} volt=5`; otherwise connect a regulator output or a supply", n.name, n.name),
            ));
        }
    }
}

fn decoupling(d: &Design, out: &mut Vec<Diag>) {
    let gnds: HashSet<usize> = (0..d.nets.len()).filter(|&n| d.nets[n].ground).collect();
    if gnds.is_empty() {
        return;
    }
    // nets that have a capacitor to ground
    let mut decoupled: HashSet<usize> = HashSet::new();
    for (pi, p) in d.parts.iter().enumerate() {
        if !(p.ty.name == "C" || p.ty.name == "CP") || p.pins.len() != 2 {
            continue;
        }
        let (a, b) = (d.pin_net[pi][0], d.pin_net[pi][1]);
        if let (Some(a), Some(b)) = (a, b) {
            if gnds.contains(&a) {
                decoupled.insert(b);
            }
            if gnds.contains(&b) {
                decoupled.insert(a);
            }
        }
    }
    for (pi, p) in d.parts.iter().enumerate() {
        if p.ty.cat != Category::Ic {
            continue;
        }
        let mut seen = HashSet::new();
        for (k, pin) in p.pins.iter().enumerate() {
            if !matches!(pin.kind, PinKind::PwrIn | PinKind::PwrOut) {
                continue;
            }
            let n = match d.pin_net[pi][k] {
                Some(n) => n,
                None => continue,
            };
            if gnds.contains(&n) || decoupled.contains(&n) || !seen.insert(n) {
                continue;
            }
            let what = if pin.kind == PinKind::PwrOut { "output capacitor" } else { "decoupling capacitor" };
            out.push(Diag::warn(
                "W305",
                p.span,
                format!("{}.{} (net {}) has no {} to ground", p.refdes, pin.name, d.nets[n].name, what),
                format!("add one close to {}: `CX = C(100n)` and `{} ~ CX ~ {}`", p.refdes, d.nets[n].name, d.nets[*gnds.iter().min().unwrap()].name),
            ));
        }
    }
}

/// A net that holds a fixed voltage or is driven hard.
fn stiff(d: &Design, n: usize) -> bool {
    let net = &d.nets[n];
    net.ground || net.volt.is_some() || net.pins.iter().any(|&(p, k)| matches!(d.parts[p].pins[k].kind, PinKind::PwrOut | PinKind::Out))
}

fn limiting(d: &Design, n: usize) -> bool {
    d.nets[n].pins.iter().any(|&(p, k)| {
        let part = &d.parts[p];
        type_is(d, p, &["R", "L", "NPN", "PNP", "NMOS", "PMOS", "I"])
            || (part.ty.cat == Category::Ic && !matches!(part.pins[k].kind, PinKind::Out | PinKind::PwrOut))
            || part.ty.cat == Category::Connector && part.pins[k].kind == PinKind::Passive
    })
}

fn led_limit(d: &Design, out: &mut Vec<Diag>) {
    for (pi, p) in d.parts.iter().enumerate() {
        if p.ty.name != "LED" {
            continue;
        }
        let ia = p.pin_index("A").unwrap();
        let ik = p.pin_index("K").unwrap();
        let (a, k) = match (d.pin_net[pi][ia], d.pin_net[pi][ik]) {
            (Some(a), Some(k)) => (a, k),
            _ => continue,
        };
        let mut visited = vec![a, k];
        let mut ends = Vec::new();
        for start in [a, k] {
            let mut net = start;
            let mut from = pi;
            for _ in 0..32 {
                let n = &d.nets[net];
                if n.pins.len() == 2 {
                    let &(op, ok) = n.pins.iter().find(|&&(pp, _)| pp != from).unwrap_or(&n.pins[0]);
                    if op != from && type_is(d, op, &["LED", "D"]) && d.parts[op].pins.len() == 2 {
                        let other = 1 - ok;
                        if let Some(nn) = d.pin_net[op][other] {
                            from = op;
                            net = nn;
                            visited.push(net);
                            continue;
                        }
                    }
                }
                break;
            }
            ends.push(net);
        }
        let limited = visited.iter().any(|&n| limiting(d, n));
        if !limited && stiff(d, ends[0]) && stiff(d, ends[1]) {
            out.push(Diag::error(
                "E306",
                d.pin_span[pi][ia],
                format!("LED {} has no current limiting: it sits directly between {} and {}", p.refdes, d.nets[ends[0]].name, d.nets[ends[1]].name),
                format!("add a series resistor, e.g. `RX = R(330)` and `{} ~ RX ~ {} ~ {}`", d.nets[ends[0]].name, p.refdes, d.nets[ends[1]].name),
            ));
        }
    }
}

fn values(d: &Design, out: &mut Vec<Diag>) {
    for (pi, p) in d.parts.iter().enumerate() {
        let name = p.ty.name;
        if matches!(name, "R" | "C" | "CP" | "L") {
            match p.value {
                None => out.push(Diag::error(
                    "E307",
                    p.span,
                    format!("{} has no value", p.refdes),
                    format!(
                        "give it one: {} = {}({})",
                        p.refdes,
                        name,
                        if name == "R" {
                            "10k"
                        } else if name == "L" {
                            "10u"
                        } else {
                            "100n"
                        }
                    ),
                )),
                Some(v) if v <= 0.0 => out.push(Diag::error("E308", p.span, format!("{} value must be positive", p.refdes), "use a positive value")),
                Some(v) => {
                    let (lo, hi, unit) = match name {
                        "R" => (1e-3, 1e9, ""),
                        "L" => (1e-10, 10.0, "H"),
                        _ => (1e-13, 1.0, "F"),
                    };
                    if v < lo || v > hi {
                        out.push(Diag::warn(
                            "W309",
                            p.span,
                            format!("{} = {} is outside the usual range for a {}", p.refdes, fmt_si(v, unit), p.ty.desc),
                            "check the SI prefix: 10u is 10 micro, 10M is 10 mega, 10m is 10 milli",
                        ));
                    }
                }
            }
        }
        // shorted two-pin parts
        if p.pins.len() == 2 && p.ty.chain.is_some() {
            if let (Some(a), Some(b)) = (d.pin_net[pi][0], d.pin_net[pi][1]) {
                if a == b {
                    out.push(Diag::warn(
                        "W310",
                        p.span,
                        format!("{} is shorted: both pins are on net {}", p.refdes, d.nets[a].name),
                        "connect its pins to different nets",
                    ));
                }
            }
        }
        if name == "LDO" {
            let vout = p.value.unwrap_or(0.0);
            if let Some(k) = p.pin_index("VIN") {
                if let Some(vin) = d.pin_net[pi][k].and_then(|n| net_volt(d, n)) {
                    if vin < vout + 0.25 {
                        out.push(Diag::warn(
                            "W311",
                            p.span,
                            format!("{} regulates to {} but its input is only {}", p.refdes, fmt_si(vout, "V"), fmt_si(vin, "V")),
                            "a linear regulator needs its input above the output plus its dropout voltage",
                        ));
                    }
                }
            }
            if let Some(k) = p.pin_index("VOUT") {
                if let Some(n) = d.pin_net[pi][k] {
                    if let Some(v) = d.nets[n].volt {
                        if (v - vout).abs() > 0.05 {
                            out.push(Diag::warn(
                                "W312",
                                p.span,
                                format!("net {} is declared {} but {} outputs {}", d.nets[n].name, fmt_si(v, "V"), p.refdes, fmt_si(vout, "V")),
                                "make the net voltage match the regulator",
                            ));
                        }
                    }
                }
            }
        }
        if name == "CP" {
            let (a, b) = (d.pin_net[pi][0].and_then(|n| net_volt(d, n)), d.pin_net[pi][1].and_then(|n| net_volt(d, n)));
            if let (Some(va), Some(vb)) = (a, b) {
                if va < vb {
                    out.push(Diag::error(
                        "E313",
                        p.span,
                        format!("{} is reversed: + is at {} and - at {}", p.refdes, fmt_si(va, "V"), fmt_si(vb, "V")),
                        "swap its connections; + goes to the higher voltage",
                    ));
                }
            }
        }
    }
}

fn i2c_pullups(d: &Design, out: &mut Vec<Diag>) {
    for (ni, n) in d.nets.iter().enumerate() {
        let u = n.name.to_ascii_uppercase();
        let is_i2c = u == "SDA" || u == "SCL" || u.ends_with("_SDA") || u.ends_with("_SCL");
        if !is_i2c || n.pins.len() < 2 {
            continue;
        }
        let has_pullup = n.pins.iter().any(|&(p, k)| {
            if d.parts[p].ty.name != "R" {
                return false;
            }
            let other = d.pin_net[p][1 - k];
            other.map(|o| o != ni && !d.nets[o].ground && d.is_power_net(o)).unwrap_or(false)
        });
        if !has_pullup {
            out.push(Diag::warn(
                "W314",
                n.span,
                format!("I2C net {} has no pull-up resistor", n.name),
                format!("add one to the bus supply: `RX = R(4k7)` and `VCC ~ RX ~ {}`", n.name),
            ));
        }
    }
}

pub fn summary(diags: &[Diag]) -> String {
    let e = diags.iter().filter(|d| d.sev == Severity::Error).count();
    let w = diags.iter().filter(|d| d.sev == Severity::Warning).count();
    format!("{} error{}, {} warning{}", e, if e == 1 { "" } else { "s" }, w, if w == 1 { "" } else { "s" })
}

#[allow(dead_code)]
fn _span() -> Span {
    Span::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elab::elaborate;

    fn erc(src: &str) -> Vec<Diag> {
        let d = elaborate(src).unwrap_or_else(|e| panic!("{:?}", e));
        check(&d)
    }
    fn codes(v: &[Diag]) -> Vec<&str> {
        v.iter().map(|d| d.code).collect()
    }

    #[test]
    fn clean_divider() {
        let v = erc("net VCC volt=5\nR1 = R(10k)\nR2 = R(10k)\nVCC ~ R1 ~ MID ~ R2 ~ GND\nJ1 = Header(1x3)\nJ1.1 ~ VCC\nJ1.2 ~ MID\nJ1.3 ~ GND");
        assert!(v.is_empty(), "{:?}", v);
    }

    #[test]
    fn unconnected_and_single_pin() {
        let v = erc("R1 = R(10k)\nR1.1 ~ A");
        assert!(codes(&v).contains(&"E300"));
        assert!(codes(&v).contains(&"W301"));
    }

    #[test]
    fn led_without_resistor() {
        let v = erc("net VCC volt=5\nD1 = LED(red)\nVCC ~ D1 ~ GND");
        assert!(codes(&v).contains(&"E306"), "{:?}", v);
        let v = erc("net VCC volt=5\nD1 = LED(red)\nR1 = R(330)\nVCC ~ R1 ~ D1 ~ GND");
        assert!(!codes(&v).contains(&"E306"));
        // two LEDs in series, still no resistor
        let v = erc("net VCC volt=5\nD1 = LED()\nD2 = LED()\nVCC ~ D1 ~ D2 ~ GND");
        assert!(codes(&v).contains(&"E306"));
    }

    #[test]
    fn power_not_driven_and_decoupling() {
        let v = erc("U1 = NE555()\nVCC ~ U1.VCC, U1.RESET\nU1.GND ~ GND\nU1.TRIG ~ U1.THR\nnc U1.OUT, U1.DIS");
        assert!(codes(&v).contains(&"E304"), "{:?}", v);
        assert!(codes(&v).contains(&"W305"));
        let v = erc("net VCC volt=5\nU1 = NE555()\nC1 = C(100n)\nVCC ~ U1.VCC, U1.RESET, C1.1\nC1.2 ~ GND\nU1.GND ~ GND\nU1.TRIG ~ U1.THR\nnc U1.OUT, U1.DIS");
        assert!(!codes(&v).contains(&"E304"));
        assert!(!codes(&v).contains(&"W305"), "{:?}", v);
    }

    #[test]
    fn shorted_outputs_detected() {
        let v = erc("net VCC volt=5\nU1 = LM358()\nU1.OUTA ~ U1.OUTB ~ X\nU1.V+ ~ VCC\nU1.V- ~ GND");
        assert!(codes(&v).contains(&"E303"));
    }

    #[test]
    fn i2c_needs_pullups() {
        let src = "net VCC volt=3.3\ndef S = IC(SOIC-8, pins=\"VDD GND SDA SCL NC NC NC NC\")\nU1 = S()\nU2 = S()\nC1 = C(100n)\nC2 = C(100n)\nVCC ~ U1.VDD, U2.VDD, C1.1, C2.1\nGND ~ U1.GND, U2.GND, C1.2, C2.2\nSDA ~ U1.SDA, U2.SDA\nSCL ~ U1.SCL, U2.SCL";
        let v = erc(src);
        assert_eq!(v.iter().filter(|d| d.code == "W314").count(), 2);
        let v = erc(&format!("{}\nR1 = R(4k7)\nR2 = R(4k7)\nVCC ~ R1 ~ SDA\nVCC ~ R2 ~ SCL", src));
        assert_eq!(v.iter().filter(|d| d.code == "W314").count(), 0, "{:?}", v);
    }

    #[test]
    fn value_sanity() {
        let v = erc("C1 = C(10)\nVCC ~ C1 ~ GND\nnet VCC volt=5");
        assert!(codes(&v).contains(&"W309"));
        let v = erc("net VIN volt=3.3\nU1 = LDO(3.3)\nC1 = C(1u)\nC2 = C(1u)\nVIN ~ U1.VIN, C1.1\nU1.VOUT ~ OUT ~ C2.1\nGND ~ U1.GND, C1.2, C2.2");
        assert!(codes(&v).contains(&"W311"));
        let v = erc("net VCC volt=5\nC1 = CP(100u)\nGND ~ C1 ~ VCC");
        assert!(codes(&v).contains(&"E313"));
    }
}
