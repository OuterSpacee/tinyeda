//! What each small part is for: the IC pin a decoupling capacitor serves, the regulator a bulk
//! capacitor belongs to, the MCU pins a crystal and its load capacitors hang on, the part a series
//! resistor drives. Board placement and the schematic both use this to keep support parts next to
//! the part they serve.

use crate::library::{Category, PinKind};
use crate::model::Design;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// small capacitor from an IC supply pin to ground
    Decoupling,
    /// input or output capacitor of a regulator
    RegulatorCap,
    /// crystal between two IC pins
    Crystal,
    /// capacitor from a crystal pin to ground
    CrystalLoad,
    /// pull-up, pull-down, timing or filter part from one IC pin to a supply
    Support,
    /// series part between two signal nets, kept next to what it drives
    Series,
}

impl Role {
    /// Strong roles are layout rules (keep it within a few mm); the others are preferences.
    pub fn strong(self) -> bool {
        matches!(self, Role::Decoupling | Role::RegulatorCap | Role::Crystal | Role::CrystalLoad)
    }
    pub fn name(self) -> &'static str {
        match self {
            Role::Decoupling => "decoupling",
            Role::RegulatorCap => "regulator capacitor",
            Role::Crystal => "crystal",
            Role::CrystalLoad => "crystal load capacitor",
            Role::Support => "support",
            Role::Series => "series",
        }
    }
}

/// A support part and the pin it belongs next to.
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    pub part: usize,
    /// the part's own pin that connects toward the host pin
    pub own_pin: usize,
    pub host: usize,
    pub host_pin: usize,
    pub role: Role,
}

fn is_regulator(d: &Design, p: usize) -> bool {
    let part = &d.parts[p];
    part.ty.cat == Category::Ic && part.pins.iter().any(|x| x.kind == PinKind::PwrOut)
}

/// Host preference: transistors and diodes (what a series part drives), then ICs, then connectors.
fn host_score(d: &Design, p: usize) -> Option<u8> {
    let part = &d.parts[p];
    if part.is_virtual() {
        return None;
    }
    match part.ty.cat {
        Category::Discrete => Some(3),
        Category::Ic => Some(2),
        Category::Connector => Some(1),
        _ => None,
    }
}

/// Parts that can be satellites: two-terminal passives on the board.
fn satellite(d: &Design, p: usize) -> bool {
    let part = &d.parts[p];
    !part.is_virtual() && part.ty.cat == Category::Passive && part.ty.name != "Button" && part.pins.len() == 2
}

/// The anchor of every part (None for parts that place themselves).
pub fn anchors(d: &Design) -> Vec<Option<Anchor>> {
    let mut out: Vec<Option<Anchor>> = vec![None; d.parts.len()];
    // how many capacitors each supply pin already has
    let mut load: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (p, part) in d.parts.iter().enumerate() {
        if part.ty.name == "Crystal" && !part.is_virtual() {
            // a crystal (two or three terminal) belongs at the IC oscillator pins
            let host = (0..part.pins.len()).filter(|&k| part.pins[k].name != "GND").find_map(|k| {
                let n = d.pin_net[p][k]?;
                d.nets[n].pins.iter().find(|&&(q, _)| q != p && d.parts[q].ty.cat == Category::Ic && !d.parts[q].is_virtual()).map(|&(q, hk)| (k, q, hk))
            });
            if let Some((own, q, k)) = host {
                out[p] = Some(Anchor { part: p, own_pin: own, host: q, host_pin: k, role: Role::Crystal });
            }
            continue;
        }
        if !satellite(d, p) {
            continue;
        }
        let (na, nb) = match (d.pin_net[p][0], d.pin_net[p][1]) {
            (Some(a), Some(b)) if a != b => (a, b),
            _ => continue,
        };
        let is_cap = matches!(part.ty.name, "C" | "CP");
        let ground = |n: usize| d.nets[n].ground;
        let power = |n: usize| d.is_power_net(n);
        // 1. capacitor from a supply to ground
        if is_cap && (ground(na) ^ ground(nb)) && power(if ground(na) { nb } else { na }) {
            let (own, n) = if ground(na) { (1, nb) } else { (0, na) };
            let small = part.value.map(|v| v <= 0.47e-6).unwrap_or(true);
            let mut cands: Vec<(usize, usize, bool)> = Vec::new();
            for &(q, k) in &d.nets[n].pins {
                if d.parts[q].ty.cat == Category::Ic && !d.parts[q].is_virtual() && matches!(d.parts[q].pins[k].kind, PinKind::PwrIn | PinKind::PwrOut) {
                    cands.push((q, k, is_regulator(d, q)));
                }
            }
            // small capacitors decouple IC supply pins; bulk ones belong to the regulator
            let preferred: Vec<(usize, usize, bool)> = cands.iter().cloned().filter(|c| c.2 != small).collect();
            let pool = if preferred.is_empty() { cands } else { preferred };
            if let Some(&(q, k, reg)) = pool.iter().min_by_key(|c| (load.get(&(c.0, c.1)).cloned().unwrap_or(0), c.0, c.1)) {
                *load.entry((q, k)).or_insert(0) += 1;
                out[p] = Some(Anchor { part: p, own_pin: own, host: q, host_pin: k, role: if reg { Role::RegulatorCap } else { Role::Decoupling } });
            }
            continue;
        }
        let best_host = |nets: &[(usize, usize)]| -> Option<(usize, usize, usize)> {
            // (own pin, host, host pin) with the best host score
            let mut best: Option<(u8, usize, usize, usize)> = None;
            for &(own, n) in nets {
                for &(q, k) in &d.nets[n].pins {
                    if q == p {
                        continue;
                    }
                    if let Some(s) = host_score(d, q) {
                        if best.map(|b| s > b.0).unwrap_or(true) {
                            best = Some((s, own, q, k));
                        }
                    }
                }
            }
            best.map(|b| (b.1, b.2, b.3))
        };
        let crystal_on = |n: usize| d.nets[n].pins.iter().any(|&(q, _)| d.parts[q].ty.name == "Crystal");
        match (power(na), power(nb)) {
            (true, true) => {}
            (false, false) => {
                if let Some((own, q, k)) = best_host(&[(0, na), (1, nb)]) {
                    out[p] = Some(Anchor { part: p, own_pin: own, host: q, host_pin: k, role: Role::Series });
                }
            }
            (pa, _) => {
                let (own, s) = if pa { (1, nb) } else { (0, na) };
                if is_cap && crystal_on(s) {
                    if let Some(&(q, k)) = d.nets[s].pins.iter().find(|&&(q, _)| d.parts[q].ty.cat == Category::Ic) {
                        out[p] = Some(Anchor { part: p, own_pin: own, host: q, host_pin: k, role: Role::CrystalLoad });
                        continue;
                    }
                }
                if let Some((own, q, k)) = best_host(&[(own, s)]) {
                    out[p] = Some(Anchor { part: p, own_pin: own, host: q, host_pin: k, role: Role::Support });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoupling_goes_to_ic_and_bulk_to_regulator() {
        let src = "J1 = Header(1x2)\nJ1.1 ~ VIN\nJ1.2 ~ GND\nU1 = LDO(3.3)\nVIN ~ U1.VIN\nU1.GND ~ GND\nU1.VOUT ~ V3\nC1 = C(10u)\nC2 = C(10u)\nC3 = C(100n)\nVIN ~ C1 ~ GND\nV3 ~ C2 ~ GND\nV3 ~ C3 ~ GND\nU2 = ATtiny85()\nU2.VCC ~ V3\nU2.GND ~ GND\nR1 = R(330)\nD1 = LED(red)\nU2.PB1 ~ R1 ~ D1 ~ GND\nnc U2.PB0, U2.PB2, U2.PB3, U2.PB4, U2.PB5\n";
        let d = crate::elab::elaborate(src).unwrap();
        let a = anchors(&d);
        let idx = |r: &str| d.parts.iter().position(|p| p.refdes == r).unwrap();
        let get = |r: &str| a[idx(r)].clone().unwrap();
        assert_eq!((get("C1").host, get("C1").role), (idx("U1"), Role::RegulatorCap));
        assert_eq!((get("C2").host, get("C2").role), (idx("U1"), Role::RegulatorCap));
        assert_eq!((get("C3").host, get("C3").role), (idx("U2"), Role::Decoupling));
        // the LED resistor sits next to the LED it drives
        assert_eq!((get("R1").host, get("R1").role), (idx("D1"), Role::Series));
    }
}
