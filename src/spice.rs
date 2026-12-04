//! SPICE netlist export (ngspice dialect). Parts without a simple model (MCUs, timers,
//! connectors) are listed as comments so the file says what it left out.

use crate::library::SimKind;
use crate::model::{Design, Part, SimKind as Analysis};
use std::fmt::Write;

/// Number in a form every SPICE reads (no suffixes: "M" would mean milli).
pub fn num(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if v.fract() == 0.0 && v.abs() < 1e9 {
        return format!("{}", v as i64);
    }
    let s = format!("{:.6e}", v);
    match s.split_once('e') {
        Some((m, e)) => {
            let m = m.trim_end_matches('0').trim_end_matches('.');
            format!("{}e{}", m, e)
        }
        None => s,
    }
}

fn node(d: &Design, p: usize, pin: &str) -> String {
    let part = &d.parts[p];
    let k = match part.pin_index(pin) {
        Some(k) => k,
        None => return format!("NC_{}_{}", part.refdes, clean(pin)),
    };
    match d.pin_net[p][k] {
        Some(n) => net_name(d, n),
        None => format!("NC_{}_{}", part.refdes, clean(pin)),
    }
}

/// SPICE element name: the type letter, then the reference unless it already starts with it.
fn ename(letter: char, refdes: &str) -> String {
    let r = clean(refdes);
    if r.starts_with(letter) || r.starts_with(letter.to_ascii_lowercase()) {
        r
    } else {
        format!("{}{}", letter, r)
    }
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}

/// Ground nets become node 0.
pub fn net_name(d: &Design, n: usize) -> String {
    let net = &d.nets[n];
    if net.ground || net.name == "GND" {
        "0".into()
    } else {
        clean(&net.name)
    }
}

/// LED saturation current for a forward voltage of `vf` at 10 mA with N = 2.
pub fn led_is(vf: f64) -> f64 {
    0.01 * (-vf / (2.0 * 0.025852)).exp()
}

/// Typical forward voltage by colour name.
pub fn led_vf(color: &str) -> f64 {
    match color.to_ascii_lowercase().as_str() {
        "red" => 1.8,
        "orange" | "yellow" | "amber" => 2.0,
        "green" => 2.1,
        "ir" | "infrared" => 1.3,
        "blue" | "white" | "uv" | "pink" | "purple" => 3.0,
        _ => 2.0,
    }
}

fn value_or(p: &Part, default: f64) -> f64 {
    p.value.unwrap_or(default)
}

/// Write the netlist. Returns the text.
pub fn netlist(d: &Design) -> String {
    let mut s = String::new();
    let title = if d.title.is_empty() { "circuit" } else { d.title.as_str() };
    let _ = writeln!(s, "* {}", title);
    let _ = writeln!(s, "* SPICE netlist written by {} {}", crate::NAME, crate::VERSION);
    let mut models: Vec<String> = Vec::new();
    let mut add_model = |m: String| {
        if !models.contains(&m) {
            models.push(m);
        }
    };
    let mut skipped: Vec<String> = Vec::new();
    for (i, p) in d.parts.iter().enumerate() {
        let n = |pin: &str| node(d, i, pin);
        let r = &p.refdes;
        match p.ty.sim {
            SimKind::R => {
                let _ = writeln!(s, "{} {} {} {}", ename('R', r), n("1"), n("2"), num(value_or(p, 1e3)));
            }
            SimKind::C => {
                let (a, b) = if p.ty.name == "CP" { ("+", "-") } else { ("1", "2") };
                let _ = writeln!(s, "{} {} {} {}", ename('C', r), n(a), n(b), num(value_or(p, 1e-9)));
            }
            SimKind::L => {
                let _ = writeln!(s, "{} {} {} {}", ename('L', r), n("1"), n("2"), num(value_or(p, 1e-6)));
            }
            SimKind::Diode => match p.param_f64("zener") {
                Some(z) => {
                    let m = format!("DZ{}", clean(&num(z)));
                    let _ = writeln!(s, "{} {} {} {}", ename('D', r), n("A"), n("K"), m);
                    add_model(format!(".model {} D(IS=1e-14 N=1 BV={} IBV=1m)", m, num(z)));
                }
                None => {
                    let _ = writeln!(s, "{} {} {} DSI", ename('D', r), n("A"), n("K"));
                    add_model(".model DSI D(IS=1e-14 N=1)".into());
                }
            },
            SimKind::Led => {
                let color = if p.value_text.is_empty() { "red".to_string() } else { p.value_text.clone() };
                let m = format!("LED_{}", clean(&color));
                let _ = writeln!(s, "{} {} {} {}", ename('D', r), n("A"), n("K"), m);
                add_model(format!(".model {} D(IS={} N=2)", m, num(led_is(led_vf(&color)))));
            }
            SimKind::Npn | SimKind::Pnp => {
                let m = if p.ty.sim == SimKind::Npn { "QN" } else { "QP" };
                let _ = writeln!(s, "{} {} {} {} {}", ename('Q', r), n("C"), n("B"), n("E"), m);
                add_model(format!(".model {} {}(IS=1e-14 BF=100)", m, if m == "QN" { "NPN" } else { "PNP" }));
            }
            SimKind::Nmos | SimKind::Pmos => {
                let nmos = p.ty.sim == SimKind::Nmos;
                let m = if nmos { "MN" } else { "MP" };
                let _ = writeln!(s, "{} {} {} {} {} {}", ename('M', r), n("D"), n("G"), n("S"), n("S"), m);
                add_model(format!(".model {} {}(LEVEL=1 VTO={} KP=1)", m, if nmos { "NMOS" } else { "PMOS" }, if nmos { "1.5" } else { "-1.5" }));
            }
            SimKind::Opamp => {
                let _ = writeln!(s, "{} {} {} {} {} {} OPAMP", ename('X', r), n("IN+"), n("IN-"), n("V+"), n("V-"), n("OUT"));
                add_model(OPAMP.into());
            }
            SimKind::DualOpamp => {
                let _ = writeln!(s, "{}A {} {} {} {} {} OPAMP", ename('X', r), n("INA+"), n("INA-"), n("V+"), n("V-"), n("OUTA"));
                let _ = writeln!(s, "{}B {} {} {} {} {} OPAMP", ename('X', r), n("INB+"), n("INB-"), n("V+"), n("V-"), n("OUTB"));
                add_model(OPAMP.into());
            }
            SimKind::Ldo => {
                let vout = value_or(p, 3.3);
                let _ = writeln!(s, "{} {}_int {} V=min(max(V({},{})-0.3,0),{})", ename('B', r), clean(r), n("GND"), n("VIN"), n("GND"), num(vout));
                let _ = writeln!(s, "R{}_out {}_int {} 0.1", clean(r), clean(r), n("VOUT"));
                let _ = writeln!(s, "R{}_q {} {} 1e6", clean(r), n("VIN"), n("GND"));
            }
            SimKind::VSrc => {
                let spec = if let Some(pl) = p.param("pulse") {
                    format!("PULSE({})", pl.trim_matches('"'))
                } else if let Some(sn) = p.param("sin") {
                    format!("SIN({})", sn.trim_matches('"'))
                } else {
                    format!("DC {}", num(value_or(p, 0.0)))
                };
                let ac = p.param_f64("ac").map(|a| format!(" AC {}", num(a))).unwrap_or_default();
                let _ = writeln!(s, "{} {} {} {}{}", ename('V', r), n("+"), n("-"), spec, ac);
            }
            SimKind::ISrc => {
                let ac = p.param_f64("ac").map(|a| format!(" AC {}", num(a))).unwrap_or_default();
                let _ = writeln!(s, "{} {} {} DC {}{}", ename('I', r), n("+"), n("-"), num(value_or(p, 0.0)), ac);
            }
            SimKind::Switch => {
                let _ = writeln!(s, "* {} button: left open", r);
            }
            SimKind::Ne555 | SimKind::None => {
                if !p.is_mechanical() {
                    skipped.push(format!("{} ({})", r, p.type_name));
                }
            }
        }
    }
    if !skipped.is_empty() {
        let _ = writeln!(s, "* no SPICE model, left out: {}", skipped.join(", "));
    }
    for m in &models {
        s.push_str(m);
        s.push('\n');
    }
    for sim in &d.sims {
        match &sim.kind {
            Analysis::Op => s.push_str(".op\n"),
            Analysis::Tran { stop, step, ic_zero } => {
                let _ = writeln!(s, ".tran {} {}{}", num(*step), num(*stop), if *ic_zero { " uic" } else { "" });
            }
            Analysis::Ac { start, stop, points } => {
                let _ = writeln!(s, ".ac dec {} {} {}", points, num(*start), num(*stop));
            }
        }
    }
    s.push_str(".end\n");
    s
}

const OPAMP: &str = ".subckt OPAMP inp inn vp vn out
* single-pole op-amp: gain 1e5, 10 Hz pole, output limited to the rails
E1 a 0 inp inn 1e5
R1 a b 1k
C1 b 0 15.9u
B1 out 0 V=min(max(V(b),V(vn)),V(vp))
.ends OPAMP";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(num(10000.0), "10000");
        assert_eq!(num(1e-9), "1e-9");
        assert_eq!(num(4.7e-6), "4.7e-6");
        assert_eq!(num(10e-6), "1e-5");
        assert_eq!(num(0.0), "0");
    }

    #[test]
    fn led_model_hits_forward_voltage() {
        let is = led_is(1.8);
        let v = 2.0 * 0.025852 * (0.01 / is).ln();
        assert!((v - 1.8).abs() < 1e-9);
    }
}
