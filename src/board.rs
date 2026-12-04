//! Board data and automatic placement.
//!
//! Internal coordinates are millimetres with the origin at the top-left board corner and y
//! pointing down. Script coordinates (`place U1 at x y`) and the pick-and-place file use the
//! fabrication convention instead: origin at the bottom-left corner, y pointing up.

use crate::diag::{Diag, Span};
use crate::footprint::{footprint, Footprint, Shape};
use crate::geom::{Geo, P};
use crate::library::Category;
use crate::model::{Design, PlaceSpec};
use crate::roles::{anchors, Anchor, Role};
use std::collections::BTreeMap;

pub const TOP: u8 = 0;
pub const BOTTOM: u8 = 1;

#[derive(Clone, Debug)]
pub struct PlacedPart {
    pub part: usize,
    pub at: P,
    /// counter-clockwise degrees as seen from the top: 0, 90, 180 or 270
    pub rot: i32,
    pub fp: Footprint,
    pub fixed: bool,
}

impl PlacedPart {
    pub fn tf(&self, p: P) -> P {
        let (x, y) = rotate(p, self.rot);
        (self.at.0 + x, self.at.1 + y)
    }
    pub fn courtyard(&self) -> (f64, f64, f64, f64) {
        tf_rect(self.fp.courtyard, self.rot, self.at)
    }
    pub fn body(&self) -> (f64, f64, f64, f64) {
        tf_rect(self.fp.body, self.rot, self.at)
    }
}

pub fn rotate(p: P, rot: i32) -> P {
    match rot.rem_euclid(360) {
        90 => (p.1, -p.0),
        180 => (-p.0, -p.1),
        270 => (-p.1, p.0),
        _ => p,
    }
}

fn tf_rect(r: (f64, f64, f64, f64), rot: i32, at: P) -> (f64, f64, f64, f64) {
    let a = rotate((r.0, r.1), rot);
    let b = rotate((r.2, r.3), rot);
    (a.0.min(b.0) + at.0, a.1.min(b.1) + at.1, a.0.max(b.0) + at.0, a.1.max(b.1) + at.1)
}

#[derive(Clone, Debug)]
pub struct PadI {
    pub part: usize,
    /// pin index of the part this pad belongs to
    pub pin: Option<usize>,
    pub name: String,
    pub net: Option<usize>,
    pub at: P,
    pub size: P,
    pub shape: Shape,
    pub drill: f64,
}

impl PadI {
    pub fn th(&self) -> bool {
        self.drill > 0.0
    }
    pub fn on(&self, layer: u8) -> bool {
        self.th() || layer == TOP
    }
    pub fn geo(&self) -> Geo {
        match self.shape {
            Shape::Circle => Geo::circle(self.at, self.size.0 / 2.0),
            Shape::Rect => Geo::Rect { c: self.at, hw: self.size.0 / 2.0, hh: self.size.1 / 2.0 },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub net: usize,
    pub layer: u8,
    pub a: P,
    pub b: P,
    pub w: f64,
}

impl Track {
    pub fn geo(&self) -> Geo {
        Geo::Cap { a: self.a, b: self.b, r: self.w / 2.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Via {
    pub net: usize,
    pub at: P,
    pub d: f64,
    pub drill: f64,
}

/// A copper pour on one layer, stored as a bitmap plus traced outlines.
#[derive(Clone, Debug)]
pub struct Pour {
    pub net: usize,
    pub layer: u8,
    pub cell: f64,
    pub nx: usize,
    pub ny: usize,
    pub bits: Vec<bool>,
    /// outlines in drawing order: (dark, ring); dark rings add copper, clear rings remove it
    pub rings: Vec<(bool, Vec<P>)>,
    /// filled regions for SVG: each entry is an outer ring followed by its holes
    pub regions: Vec<Vec<Vec<P>>>,
}

impl Pour {
    pub fn at(&self, x: usize, y: usize) -> bool {
        self.bits[y * self.nx + x]
    }
}

#[derive(Clone, Debug)]
pub struct Unrouted {
    pub net: usize,
    pub pin: String,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct Board {
    pub w: f64,
    pub h: f64,
    pub corner: f64,
    pub parts: Vec<PlacedPart>,
    pub pads: Vec<PadI>,
    pub tracks: Vec<Track>,
    pub vias: Vec<Via>,
    pub pours: Vec<Pour>,
    /// non-plated holes: centre, diameter
    pub holes: Vec<(P, f64)>,
    pub unrouted: Vec<Unrouted>,
    pub diags: Vec<Diag>,
    /// number of point-to-point connections the router had to make
    pub connections: usize,
    /// connections of wide nets that had to use the default track width: (net, pad)
    pub narrowed: Vec<(usize, String)>,
}

impl Board {
    pub fn net_width(d: &Design, n: usize) -> f64 {
        d.nets[n].width.unwrap_or(d.rules.track).max(d.rules.min_track)
    }
    pub fn net_clearance(d: &Design, n: usize) -> f64 {
        d.nets[n].clearance.unwrap_or(d.rules.clearance).max(d.rules.clearance)
    }
    /// Script/fab coordinates (origin bottom-left, y up) of an internal point.
    pub fn to_fab(&self, p: P) -> P {
        (p.0, self.h - p.1)
    }
    /// Signed distance from a point to the board outline (positive inside).
    pub fn inside_dist(&self, p: P) -> f64 {
        let r = self.corner.min(self.w / 2.0).min(self.h / 2.0).max(0.0);
        let hw = self.w / 2.0 - r;
        let hh = self.h / 2.0 - r;
        let dx = (p.0 - self.w / 2.0).abs() - hw;
        let dy = (p.1 - self.h / 2.0).abs() - hh;
        let outside = if dx > 0.0 && dy > 0.0 { dx.hypot(dy) } else { dx.max(dy) };
        r - outside
    }
    /// Board outline as a closed polygon (rounded corners as 8-segment arcs).
    pub fn outline(&self) -> Vec<P> {
        let r = self.corner.min(self.w / 2.0).min(self.h / 2.0).max(0.0);
        if r <= 0.0 {
            return vec![(0.0, 0.0), (self.w, 0.0), (self.w, self.h), (0.0, self.h)];
        }
        let mut v = Vec::new();
        let centers = [(self.w - r, r, -90.0), (self.w - r, self.h - r, 0.0), (r, self.h - r, 90.0), (r, r, 180.0)];
        for (cx, cy, a0) in centers {
            for i in 0..=8 {
                let a = (a0 + 90.0 * i as f64 / 8.0_f64).to_radians();
                v.push((cx + r * a.cos(), cy + r * a.sin()));
            }
        }
        v
    }
}

/// Pads of a placed part with their nets.
pub fn pad_instances(d: &Design, pp: &PlacedPart) -> Vec<PadI> {
    let part = &d.parts[pp.part];
    let mut out = Vec::new();
    for pad in &pp.fp.pads {
        let pin = part.pins.iter().position(|pin| pin.pads.iter().any(|x| x == &pad.name));
        let net = pin.and_then(|k| d.pin_net[pp.part][k]);
        let size = if pp.rot.rem_euclid(180) == 90 { (pad.size.1, pad.size.0) } else { pad.size };
        out.push(PadI { part: pp.part, pin, name: pad.name.clone(), net, at: pp.tf(pad.at), size, shape: pad.shape, drill: pad.drill });
    }
    out
}

/// Gap kept between part courtyards so tracks can pass.
const GAP: f64 = 0.8;
/// Placement grid.
const STEP: f64 = 0.5;

struct Placer<'a> {
    d: &'a Design,
    w: f64,
    h: f64,
    placed: BTreeMap<usize, PlacedPart>,
    fps: Vec<Footprint>,
    /// per net: weight for wirelength (pour nets count less)
    weight: Vec<f64>,
    /// spacing between courtyards (wider on roomy boards to leave routing channels)
    gap: f64,
    corner: f64,
    /// support parts and the pin they belong next to
    anchor: Vec<Option<Anchor>>,
    /// parts anchored to each part
    clients: Vec<Vec<usize>>,
}

/// Pull of an anchor, per mm of distance (wirelength counts 1 per mm).
fn anchor_weight(r: Role) -> f64 {
    match r {
        Role::Decoupling | Role::RegulatorCap | Role::CrystalLoad => 8.0,
        Role::Crystal => 6.0,
        Role::Support => 3.0,
        Role::Series => 2.0,
    }
}

fn overlaps(a: &(f64, f64, f64, f64), b: &(f64, f64, f64, f64), gap: f64) -> bool {
    a.0 < b.2 + gap && b.0 < a.2 + gap && a.1 < b.3 + gap && b.1 < a.3 + gap
}

impl<'a> Placer<'a> {
    fn make(&self, p: usize, at: P, rot: i32) -> PlacedPart {
        PlacedPart { part: p, at, rot, fp: self.fps[p].clone(), fixed: false }
    }

    fn fits(&self, pp: &PlacedPart, margin: f64) -> bool {
        let c = pp.courtyard();
        if c.0 < margin - 1e-9 || c.1 < margin - 1e-9 || c.2 > self.w - margin + 1e-9 || c.3 > self.h - margin + 1e-9 {
            return false;
        }
        // rounded board corners
        let r = self.corner.min(self.w / 2.0).min(self.h / 2.0);
        if r > 0.0 {
            for (x, y) in [(c.0, c.1), (c.2, c.1), (c.2, c.3), (c.0, c.3)] {
                let cx = x.clamp(r, self.w - r);
                let cy = y.clamp(r, self.h - r);
                if (x - cx).hypot(y - cy) > r - margin + 1e-9 {
                    return false;
                }
            }
        }
        // support parts may sit closer: a decoupling capacitor belongs right at its pin
        let sat = self.anchor[pp.part].is_some();
        !self.placed.values().any(|o| {
            let gap = if sat || self.anchor[o.part].is_some() { GAP.min(self.gap) } else { self.gap };
            o.part != pp.part && overlaps(&c, &o.courtyard(), gap)
        })
    }

    /// Board positions of the pads of one pin of a placed part.
    fn pin_pads(&self, pp: &PlacedPart, pin: usize) -> Vec<P> {
        let names = &self.d.parts[pp.part].pins[pin].pads;
        pp.fp.pads.iter().filter(|pd| names.contains(&pd.name)).map(|pd| pp.tf(pd.at)).collect()
    }

    fn pin_dist(&self, a: &PlacedPart, ap: usize, b: &PlacedPart, bp: usize) -> Option<f64> {
        let mut best: Option<f64> = None;
        for x in self.pin_pads(a, ap) {
            for y in self.pin_pads(b, bp) {
                let dd = (x.0 - y.0).hypot(x.1 - y.1);
                best = Some(best.map(|v: f64| v.min(dd)).unwrap_or(dd));
            }
        }
        best
    }

    /// Distance penalty between a part and its anchor pin, and between it and its own clients.
    fn anchor_cost(&self, pp: &PlacedPart) -> f64 {
        let mut c = 0.0;
        if let Some(a) = &self.anchor[pp.part] {
            if let Some(h) = self.placed.get(&a.host) {
                c += anchor_weight(a.role) * self.pin_dist(pp, a.own_pin, h, a.host_pin).unwrap_or(0.0);
            }
        }
        for &k in &self.clients[pp.part] {
            if let (Some(a), Some(cp)) = (&self.anchor[k], self.placed.get(&k)) {
                c += anchor_weight(a.role) * self.pin_dist(cp, a.own_pin, pp, a.host_pin).unwrap_or(0.0);
            }
        }
        c
    }

    /// Pad positions of placed parts, per net (excluding part `skip`).
    fn net_pads(&self, skip: usize) -> Vec<Vec<P>> {
        let mut np: Vec<Vec<P>> = vec![Vec::new(); self.d.nets.len()];
        for o in self.placed.values() {
            if o.part == skip {
                continue;
            }
            for (pad, net) in self.pad_nets(o.part).iter().zip(o.fp.pads.iter()).map(|(n, pd)| (pd, *n)) {
                if let Some(n) = net {
                    np[n].push(o.tf(pad.at));
                }
            }
        }
        np
    }

    /// Net of each footprint pad of a part.
    fn pad_nets(&self, p: usize) -> Vec<Option<usize>> {
        let part = &self.d.parts[p];
        self.fps[p].pads.iter().map(|pad| part.pins.iter().position(|pin| pin.pads.iter().any(|x| x == &pad.name)).and_then(|k| self.d.pin_net[p][k])).collect()
    }

    /// Wirelength-style cost: each pad pulls toward the nearest placed pad on its net.
    fn cost_with(&self, pp: &PlacedPart, nets: &[Option<usize>], np: &[Vec<P>]) -> f64 {
        let mut c = 0.0;
        for (pad, net) in pp.fp.pads.iter().zip(nets) {
            let n = match net {
                Some(n) => *n,
                None => continue,
            };
            let at = pp.tf(pad.at);
            let mut best = f64::MAX;
            for q in &np[n] {
                best = best.min((at.0 - q.0).hypot(at.1 - q.1));
            }
            if best < f64::MAX {
                c += best * self.weight[n];
            }
        }
        c += self.anchor_cost(pp);
        // mild pull to the middle keeps the layout compact
        c += 0.02 * ((pp.at.0 - self.w / 2.0).abs() + (pp.at.1 - self.h / 2.0).abs());
        c + if pp.rot == 0 { 0.0 } else { 0.05 }
    }

    fn cost(&self, pp: &PlacedPart) -> f64 {
        let np = self.net_pads(pp.part);
        self.cost_with(pp, &self.pad_nets(pp.part), &np)
    }

    /// Best free spot for a part, searching the whole board.
    fn best(&self, p: usize, rots: &[i32], region: Option<(f64, f64, f64, f64)>, margin: f64) -> Option<PlacedPart> {
        let mut best: Option<(f64, PlacedPart)> = None;
        let np = self.net_pads(p);
        let nets = self.pad_nets(p);
        let nx = (self.w / STEP).floor() as i32;
        let ny = (self.h / STEP).floor() as i32;
        for &rot in rots {
            for iy in 0..=ny {
                for ix in 0..=nx {
                    let at = (ix as f64 * STEP, iy as f64 * STEP);
                    if let Some(r) = region {
                        if at.0 < r.0 || at.0 > r.2 || at.1 < r.1 || at.1 > r.3 {
                            continue;
                        }
                    }
                    let pp = self.make(p, at, rot);
                    if !self.fits(&pp, margin) {
                        continue;
                    }
                    let c = self.cost_with(&pp, &nets, &np);
                    if best.as_ref().map(|b| c < b.0 - 1e-9).unwrap_or(true) {
                        best = Some((c, pp));
                    }
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Place the support parts of `host` (those not placed yet and free to move) next to their pins.
    fn place_clients(&mut self, host: usize, margin: f64, free: &[bool]) {
        let hp = match self.placed.get(&host) {
            Some(h) => h.clone(),
            None => return,
        };
        for k in self.clients[host].clone() {
            if self.placed.contains_key(&k) || !free[k] {
                continue;
            }
            let a = self.anchor[k].clone().unwrap();
            let target = self.pin_pads(&hp, a.host_pin).first().cloned().unwrap_or(hp.at);
            let mut r = 4.0;
            let mut found = None;
            while found.is_none() && r < self.w.max(self.h) * 2.0 {
                found = self.best(k, &[0, 90, 180, 270], Some((target.0 - r, target.1 - r, target.0 + r, target.1 + r)), margin);
                r *= 1.6;
            }
            if let Some(pp) = found {
                self.placed.insert(k, pp);
            }
        }
    }
}

/// Which side of the board a connector goes to, and its rotation there.
fn edge_rot(fp: &Footprint, side: &str) -> i32 {
    let want = match side {
        "left" => (-1.0, 0.0),
        "right" => (1.0, 0.0),
        "top" => (0.0, -1.0),
        _ => (0.0, 1.0),
    };
    match fp.mouth {
        Some(m) => {
            for rot in [0, 90, 180, 270] {
                let v = rotate(m, rot);
                if (v.0 - want.0).abs() < 1e-9 && (v.1 - want.1).abs() < 1e-9 {
                    return rot;
                }
            }
            0
        }
        None => {
            // keep the long side of the connector along the edge
            let (w, h) = (fp.courtyard.2 - fp.courtyard.0, fp.courtyard.3 - fp.courtyard.1);
            let vertical_edge = side == "left" || side == "right";
            if (h >= w) == vertical_edge {
                0
            } else {
                90
            }
        }
    }
}

/// Place all parts. Returns the board with parts and pads, no copper yet.
/// `grow` enlarges an automatic board (used when routing needs more room).
pub fn place(d: &Design, grow: f64) -> Result<Board, Vec<Diag>> {
    let fps: Vec<Footprint> = d.parts.iter().map(|p| footprint(&p.pkg)).collect();
    let physical: Vec<usize> = (0..d.parts.len()).filter(|&p| !d.parts[p].pkg.is_virtual()).collect();
    let spec = d.board.clone();
    let auto = spec.as_ref().map(|b| b.auto).unwrap_or(true);
    let span = spec.as_ref().map(|b| b.span).unwrap_or(Span { line: 1, col: 1 });
    let (mut w, mut h) = match &spec {
        Some(b) if !b.auto => (b.w, b.h),
        _ => {
            let area: f64 = physical
                .iter()
                .map(|&p| {
                    let c = fps[p].courtyard;
                    (c.2 - c.0 + GAP) * (c.3 - c.1 + GAP)
                })
                .sum();
            let a = area * 2.4 * grow + 60.0;
            let w = (a * 1.4).sqrt().ceil();
            let h = (a / w).ceil();
            (w.max(10.0), h.max(10.0))
        }
    };
    if w < 2.0 || h < 2.0 {
        return Err(vec![Diag::error("E400", span, format!("board {}x{} mm is too small", w, h), "board 50x30")]);
    }
    let pour_net = pour_net(d);
    let weight: Vec<f64> = (0..d.nets.len()).map(|n| if Some(n) == pour_net { 0.35 } else { 1.0 }).collect();
    let parts_area: f64 = physical
        .iter()
        .map(|&p| {
            let c = fps[p].courtyard;
            (c.2 - c.0) * (c.3 - c.1)
        })
        .sum::<f64>()
        .max(1.0);
    let room = (w * h / parts_area - 2.0) / 4.0;
    let gap = GAP + 1.5 * room.clamp(0.0, 1.0);
    let corner0 = spec.as_ref().map(|b| b.corner).unwrap_or(1.0);
    let anchor = anchors(d);
    let mut clients: Vec<Vec<usize>> = vec![Vec::new(); d.parts.len()];
    for a in anchor.iter().flatten() {
        clients[a.host].push(a.part);
    }
    // strong roles claim the spots next to their pins first
    for c in clients.iter_mut() {
        c.sort_by_key(|&k| (anchor[k].as_ref().map(|a| a.role).unwrap(), k));
    }
    let mut pl = Placer { d, w, h, placed: BTreeMap::new(), fps: fps.clone(), weight, gap, corner: corner0, anchor, clients };
    let mut diags = Vec::new();
    let edge_margin = 0.1;

    // 1. explicit coordinates
    for pc in &d.places {
        if let PlaceSpec::At { x, y, rot } = &pc.spec {
            let mut pp = pl.make(pc.part, (*x, h - *y), *rot as i32);
            pp.fixed = true;
            let c = pp.courtyard();
            if c.0 < -1e-9 || c.1 < -1e-9 || c.2 > w + 1e-9 || c.3 > h + 1e-9 {
                diags.push(Diag::warn(
                    "W401",
                    pc.span,
                    format!("{} at ({}, {}) sticks out of the board", d.parts[pc.part].refdes, x, y),
                    "move it inside the board outline or make the board larger",
                ));
            }
            pl.placed.insert(pc.part, pp);
        }
    }
    // 2. connectors and holes on edges
    let spec_of = |p: usize| d.places.iter().find(|pc| pc.part == p).map(|pc| &pc.spec);
    let mut edge_parts: Vec<(usize, String)> = Vec::new();
    let mut side_i = 0;
    let sides = ["left", "right", "top", "bottom"];
    for &p in &physical {
        match spec_of(p) {
            Some(PlaceSpec::Edge { side }) => edge_parts.push((p, side.clone())),
            None if d.parts[p].ty.cat == Category::Connector => {
                edge_parts.push((p, sides[side_i % 4].to_string()));
                side_i += 1;
            }
            _ => {}
        }
    }
    // holes go to the corners
    let holes: Vec<usize> = physical.iter().cloned().filter(|&p| d.parts[p].ty.cat == Category::Mechanical && spec_of(p).is_none()).collect();
    for (i, &p) in holes.iter().enumerate() {
        let c = fps[p].courtyard;
        let r = (c.2 - c.0) / 2.0 + 0.3;
        let corners = [(r, r), (w - r, h - r), (w - r, r), (r, h - r)];
        let mut done = false;
        for k in 0..4 {
            let pp = pl.make(p, corners[(i + k) % 4], 0);
            if pl.fits(&pp, 0.0) {
                pl.placed.insert(p, pp);
                done = true;
                break;
            }
        }
        if !done {
            if let Some(pp) = pl.best(p, &[0], None, edge_margin) {
                pl.placed.insert(p, pp);
            }
        }
    }

    // 3. everything else: biggest part first in the middle, then by connectivity
    let mut order: Vec<usize> = physical.iter().cloned().filter(|p| !pl.placed.contains_key(p) && !holes.contains(p)).collect();
    order.sort_by_key(|&p| (std::cmp::Reverse(fps[p].pads.len()), p));
    let mut queue: Vec<usize> = Vec::new();
    let connected = |a: usize, b: usize| -> usize {
        let na: Vec<usize> = d.pin_net[a].iter().flatten().cloned().filter(|&n| Some(n) != pour_net).collect();
        d.pin_net[b].iter().flatten().filter(|n| na.contains(n)).count()
    };
    // BFS-like order: next part is the one most connected to those already queued
    let mut rest = order.clone();
    // support parts without a placement statement follow their host
    let free: Vec<bool> = (0..d.parts.len()).map(|p| spec_of(p).is_none() && !edge_parts.iter().any(|e| e.0 == p)).collect();
    let follow: Vec<bool> = (0..d.parts.len()).map(|p| free[p] && pl.anchor[p].as_ref().map(|a| !d.parts[a.host].is_virtual()).unwrap_or(false)).collect();
    let follows = |p: usize| follow[p];
    rest.retain(|p| {
        !edge_parts.iter().any(|e| e.0 == *p) && !matches!(spec_of(*p), Some(PlaceSpec::Rel { .. }) | Some(PlaceSpec::Near { .. })) && !follows(*p)
    });
    while !rest.is_empty() {
        let mut best_i = 0;
        let mut best_k = (0usize, 0usize);
        for (i, &p) in rest.iter().enumerate() {
            let k: usize = queue.iter().map(|&q| connected(p, q)).sum::<usize>() + pl.placed.keys().map(|&q| connected(p, q)).sum::<usize>();
            let key = (k, fps[p].pads.len());
            if i == 0 || key > best_k {
                best_k = key;
                best_i = i;
            }
        }
        queue.push(rest.remove(best_i));
    }

    let mut edge_done: Vec<usize> = Vec::new();
    let place_edge = |pl: &mut Placer, p: usize, side: &str, diags: &mut Vec<Diag>| {
        let rot = edge_rot(&fps[p], side);
        let probe = pl.make(p, (0.0, 0.0), rot);
        let c = probe.courtyard();
        let region = match side {
            "left" => (edge_margin - c.0, -1e9, edge_margin - c.0, 1e9),
            "right" => (w - edge_margin - c.2, -1e9, w - edge_margin - c.2, 1e9),
            "top" => (-1e9, edge_margin - c.1, 1e9, edge_margin - c.1),
            _ => (-1e9, h - edge_margin - c.3, 1e9, h - edge_margin - c.3),
        };
        // the fixed coordinate is searched in a band one grid step wide on the inner side
        let band = match side {
            "left" => (region.0, region.1, region.2 + STEP, region.3),
            "right" => (region.0 - STEP, region.1, region.2, region.3),
            "top" => (region.0, region.1, region.2, region.3 + STEP),
            _ => (region.0, region.1 - STEP, region.2, region.3),
        };
        if let Some(mut pp) = pl.best(p, &[rot], Some(band), 0.0) {
            // push it flush against the edge
            let keep = pp.clone();
            let c = pp.courtyard();
            match side {
                "left" => pp.at.0 -= c.0 - edge_margin,
                "right" => pp.at.0 += (w - edge_margin) - c.2,
                "top" => pp.at.1 -= c.1 - edge_margin,
                _ => pp.at.1 += (h - edge_margin) - c.3,
            }
            pl.placed.insert(p, if pl.fits(&pp, 0.0) { pp } else { keep });
        } else if let Some(pp) = pl.best(p, &[0, 90, 180, 270], None, edge_margin) {
            diags.push(Diag::warn(
                "W402",
                span,
                format!("no room for {} on the {} edge; placed inside the board", d.parts[p].refdes, side),
                "make the board larger",
            ));
            pl.placed.insert(p, pp);
        }
    };

    // seed: first queued part in the middle
    let mut first = true;
    let mut pending_edges = edge_parts.clone();
    for &p in &queue {
        if first && pl.placed.values().all(|pp| d.parts[pp.part].ty.cat == Category::Mechanical) {
            let pp = pl.make(p, ((w / 2.0 / STEP).round() * STEP, (h / 2.0 / STEP).round() * STEP), 0);
            if pl.fits(&pp, edge_margin) {
                pl.placed.insert(p, pp);
                pl.place_clients(p, edge_margin, &free);
                first = false;
                // edge connectors right after the seed so they pull the rest
                for (q, side) in std::mem::take(&mut pending_edges) {
                    place_edge(&mut pl, q, &side, &mut diags);
                    pl.place_clients(q, edge_margin, &free);
                    edge_done.push(q);
                }
                continue;
            }
        }
        first = false;
        if !pending_edges.is_empty() {
            for (q, side) in std::mem::take(&mut pending_edges) {
                place_edge(&mut pl, q, &side, &mut diags);
                pl.place_clients(q, edge_margin, &free);
                edge_done.push(q);
            }
        }
        if let Some(pp) = pl.best(p, &[0, 90, 180, 270], None, edge_margin) {
            pl.placed.insert(p, pp);
            pl.place_clients(p, edge_margin, &free);
        }
    }
    for (q, side) in pending_edges {
        place_edge(&mut pl, q, &side, &mut diags);
        pl.place_clients(q, edge_margin, &free);
    }
    // support parts whose host was placed by a statement or is not on the board
    let hosts: Vec<usize> = pl.placed.keys().cloned().collect();
    for hst in hosts {
        pl.place_clients(hst, edge_margin, &free);
    }
    let mut sats: Vec<usize> = physical.iter().cloned().filter(|&p| follows(p)).collect();
    sats.sort_by_key(|&p| (pl.anchor[p].as_ref().map(|a| a.role).unwrap(), p));
    for &p in &sats {
        if !pl.placed.contains_key(&p) {
            if let Some(pp) = pl.best(p, &[0, 90, 180, 270], None, edge_margin) {
                pl.placed.insert(p, pp);
            }
        }
    }
    // relative placements
    for pc in &d.places {
        match &pc.spec {
            PlaceSpec::Rel { rel, other, gap } => {
                let o = match pl.placed.get(other) {
                    Some(o) => o.courtyard(),
                    None => continue,
                };
                let probe = pl.make(pc.part, (0.0, 0.0), 0);
                let c = probe.courtyard();
                let (cx, cy) = ((o.0 + o.2) / 2.0, (o.1 + o.3) / 2.0);
                let at = match rel.as_str() {
                    "right_of" => (o.2 + gap - c.0, cy - (c.1 + c.3) / 2.0),
                    "left_of" => (o.0 - gap - c.2, cy - (c.1 + c.3) / 2.0),
                    "above" => (cx - (c.0 + c.2) / 2.0, o.1 - gap - c.3),
                    _ => (cx - (c.0 + c.2) / 2.0, o.3 + gap - c.1),
                };
                let mut pp = pl.make(pc.part, at, 0);
                pp.fixed = true;
                pl.placed.insert(pc.part, pp);
            }
            PlaceSpec::Near { other, pin } => {
                let target = match (pl.placed.get(other), pin) {
                    (Some(o), Some(k)) => {
                        let pads: Vec<P> = o.fp.pads.iter().filter(|pd| d.parts[*other].pins[*k].pads.contains(&pd.name)).map(|pd| o.tf(pd.at)).collect();
                        pads.first().cloned().unwrap_or(o.at)
                    }
                    (Some(o), None) => o.at,
                    _ => continue,
                };
                let r = 6.0;
                let mut found = None;
                let mut rr = r;
                while found.is_none() && rr < w.max(h) * 2.0 {
                    found = pl.best(pc.part, &[0, 90, 180, 270], Some((target.0 - rr, target.1 - rr, target.0 + rr, target.1 + rr)), edge_margin);
                    rr *= 1.6;
                }
                if let Some(mut pp) = found {
                    pp.fixed = true;
                    pl.placed.insert(pc.part, pp);
                }
            }
            _ => {}
        }
    }
    // improvement passes: re-place each movable part with all others fixed
    let movable: Vec<usize> = queue.iter().chain(sats.iter()).cloned().collect();
    for _ in 0..2 {
        for &p in &movable {
            let cur = match pl.placed.get(&p) {
                Some(c) if !c.fixed => c.clone(),
                _ => continue,
            };
            let cur_cost = pl.cost(&cur);
            pl.placed.remove(&p);
            match pl.best(p, &[0, 90, 180, 270], None, edge_margin) {
                Some(pp) if pl.cost(&pp) < cur_cost - 0.01 => {
                    pl.placed.insert(p, pp);
                }
                _ => {
                    pl.placed.insert(p, cur);
                }
            }
        }
    }
    for &p in &physical {
        if !pl.placed.contains_key(&p) {
            diags.push(Diag::error(
                "E402",
                d.parts[p].span,
                format!("no room for {} ({}) on a {}x{} mm board", d.parts[p].refdes, fps[p].name, w, h),
                if auto { "this should not happen with board auto; please report it" } else { "make the board larger: board 60x40" },
            ));
        }
    }
    if diags.iter().any(|x| x.sev == crate::diag::Severity::Error) {
        return Err(diags);
    }
    // automatic boards shrink to fit the parts
    if auto {
        let mut bb = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for pp in pl.placed.values() {
            let c = pp.courtyard();
            bb = (bb.0.min(c.0), bb.1.min(c.1), bb.2.max(c.2), bb.3.max(c.3));
        }
        let m = 1.0;
        let dx = m - bb.0;
        let dy = m - bb.1;
        for pp in pl.placed.values_mut() {
            pp.at = (pp.at.0 + dx, pp.at.1 + dy);
        }
        w = ((bb.2 - bb.0 + 2.0 * m) * 2.0).ceil() / 2.0;
        h = ((bb.3 - bb.1 + 2.0 * m) * 2.0).ceil() / 2.0;
        // edge connectors stay flush with the new edges
        for pp in pl.placed.values_mut() {
            if let Some((_, side)) = edge_parts.iter().find(|e| e.0 == pp.part) {
                let c = pp.courtyard();
                match side.as_str() {
                    "left" => pp.at.0 -= c.0 - edge_margin,
                    "right" => pp.at.0 += (w - edge_margin) - c.2,
                    "top" => pp.at.1 -= c.1 - edge_margin,
                    _ => pp.at.1 += (h - edge_margin) - c.3,
                }
            }
        }
    }
    let corner = spec.as_ref().map(|b| b.corner).unwrap_or(1.0);
    let parts: Vec<PlacedPart> = pl.placed.into_values().collect();
    let mut pads = Vec::new();
    let mut holes = Vec::new();
    for pp in &parts {
        pads.extend(pad_instances(d, pp));
        for (c, dia) in &pp.fp.holes {
            holes.push((pp.tf(*c), *dia));
        }
    }
    Ok(Board {
        w,
        h,
        corner,
        parts,
        pads,
        tracks: Vec::new(),
        vias: Vec::new(),
        pours: Vec::new(),
        holes,
        unrouted: Vec::new(),
        diags,
        connections: 0,
        narrowed: Vec::new(),
    })
}

/// The net that gets a copper pour, if any.
pub fn pour_net(d: &Design) -> Option<usize> {
    match &d.pour.net {
        Some(name) => d.nets.iter().position(|n| &n.name == name),
        None => None,
    }
}
