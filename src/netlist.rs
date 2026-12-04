//! Netlist output and the compact `inspect` description.

use crate::diag::Diag;
use crate::json::Json;
use crate::library::PinKind;
use crate::model::Design;
use crate::units::fmt_si;

fn pin_ref(d: &Design, p: usize, k: usize) -> String {
    let part = &d.parts[p];
    let pin = &part.pins[k];
    // show the pad number when it differs from the pin name: U1.VCC(8)
    if pin.pads.len() == 1 && pin.pads[0] != pin.name {
        format!("{}.{}({})", part.refdes, pin.name, pin.pads[0])
    } else {
        format!("{}.{}", part.refdes, pin.name)
    }
}

/// Plain text netlist: one line per part, one line per net.
pub fn netlist_text(d: &Design) -> String {
    let mut s = String::new();
    s.push_str(&format!("# netlist{}\n", if d.title.is_empty() { String::new() } else { format!(": {}", d.title) }));
    for p in &d.parts {
        s.push_str(&format!("part {} {} {} {}\n", p.refdes, p.type_name, if p.value_text.is_empty() { "-" } else { &p.value_text }, p.pkg.name()));
    }
    for n in &d.nets {
        let pins: Vec<String> = n.pins.iter().map(|&(p, k)| pin_ref(d, p, k)).collect();
        s.push_str(&format!("net {}: {}\n", n.name, pins.join(" ")));
    }
    s
}

pub fn netlist_json(d: &Design) -> Json {
    let parts: Vec<Json> = d
        .parts
        .iter()
        .map(|p| {
            Json::obj().with("ref", p.refdes.as_str()).with("type", p.type_name.as_str()).with("value", p.value_text.as_str()).with("package", p.pkg.name())
        })
        .collect();
    let nets: Vec<Json> = d
        .nets
        .iter()
        .map(|n| {
            let mut j = Json::obj()
                .with("name", n.name.as_str())
                .with("pins", Json::Arr(n.pins.iter().map(|&(p, k)| Json::Str(format!("{}.{}", d.parts[p].refdes, d.parts[p].pins[k].name))).collect()));
            if n.ground {
                j.push("ground", true);
            }
            if let Some(v) = n.volt {
                j.push("volt", v);
            }
            j
        })
        .collect();
    Json::obj().with("title", d.title.as_str()).with("parts", Json::Arr(parts)).with("nets", Json::Arr(nets))
}

fn net_tags(d: &Design, n: usize) -> String {
    let net = &d.nets[n];
    let mut tags = Vec::new();
    if net.ground {
        tags.push("ground".to_string());
    }
    if let Some(v) = net.volt {
        tags.push(fmt_si(v, "V"));
    }
    if let Some(w) = net.width {
        tags.push(format!("w{}", w));
    }
    let drivers: Vec<String> = net
        .pins
        .iter()
        .filter(|&&(p, k)| matches!(d.parts[p].pins[k].kind, PinKind::Out | PinKind::PwrOut))
        .map(|&(p, k)| format!("driven by {}.{}", d.parts[p].refdes, d.parts[p].pins[k].name))
        .collect();
    if let Some(dr) = drivers.first() {
        tags.push(dr.clone());
    }
    if tags.is_empty() {
        String::new()
    } else {
        format!(" ({})", tags.join(", "))
    }
}

/// Compact text description so an agent can review a design without looking at pictures.
pub fn inspect_text(d: &Design, erc: &[Diag]) -> String {
    let mut s = String::new();
    if !d.title.is_empty() {
        s.push_str(&format!("design: {}\n", d.title));
    }
    let real = d.parts.iter().filter(|p| !p.is_virtual()).count();
    s.push_str(&format!("parts: {} ({} on the board)\n", d.parts.len(), real));
    for p in &d.parts {
        let conns: Vec<String> = p
            .pins
            .iter()
            .enumerate()
            .map(|(k, pin)| {
                let pi = d.part_index(&p.refdes).unwrap();
                let net = match d.pin_net[pi][k] {
                    Some(n) => d.nets[n].name.clone(),
                    None if d.pin_nc[pi][k] || pin.kind == PinKind::Nc => "nc".into(),
                    None => "-".into(),
                };
                format!("{}={}", pin.name, net)
            })
            .collect();
        let val = if p.value_text.is_empty() { String::new() } else { format!(" {}", p.value_text) };
        s.push_str(&format!("  {} {}{} [{}]{}{}\n", p.refdes, p.type_name, val, p.pkg.name(), if conns.is_empty() { "" } else { " " }, conns.join(" ")));
    }
    s.push_str(&format!("nets: {}\n", d.nets.len()));
    for (i, n) in d.nets.iter().enumerate() {
        let pins: Vec<String> = n.pins.iter().map(|&(p, k)| format!("{}.{}", d.parts[p].refdes, d.parts[p].pins[k].name)).collect();
        s.push_str(&format!("  {}{}: {}\n", n.name, net_tags(d, i), pins.join(" ")));
    }
    if let Some(b) = &d.board {
        if b.auto {
            s.push_str("board: auto size, 2 layers");
        } else {
            s.push_str(&format!("board: {}x{} mm, 2 layers", fmt_mm(b.w), fmt_mm(b.h)));
        }
        if let Some(p) = &d.pour.net {
            let layers = match (d.pour.top, d.pour.bottom) {
                (true, true) => "both layers",
                (true, false) => "top",
                _ => "bottom",
            };
            s.push_str(&format!(", {} pour on {}", p, layers));
        }
        s.push('\n');
    }
    for sim in &d.sims {
        match sim.kind {
            crate::model::SimKind::Op => s.push_str("sim: op\n"),
            crate::model::SimKind::Tran { stop, step, .. } => s.push_str(&format!("sim: tran {} step {}\n", fmt_si(stop, "s"), fmt_si(step, "s"))),
            crate::model::SimKind::Ac { start, stop, points } => {
                s.push_str(&format!("sim: ac {} to {}, {} points per decade\n", fmt_si(start, "Hz"), fmt_si(stop, "Hz"), points))
            }
        }
    }
    s.push_str(&format!("erc: {}\n", crate::erc::summary(erc)));
    for e in erc {
        s.push_str(&format!("  {}\n", e.render().replace('\n', "\n  ")));
    }
    s
}

fn fmt_mm(x: f64) -> String {
    crate::units::fmt_mm(x)
}
