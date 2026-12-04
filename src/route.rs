//! Two-layer grid router (A* with bends, vias and per-net width/clearance) and copper pours.
//!
//! The grid is only a search aid: every obstacle is inflated by a safety margin of half a cell,
//! and the exact geometric DRC in `drc.rs` has the final word.

use crate::board::{pour_net, Board, PadI, Pour, Track, Unrouted, Via, BOTTOM, TOP};
use crate::geom::{Geo, P};
use crate::model::Design;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

pub const CELL: f64 = 0.1;
const FREE: i32 = -1;
const BLOCKED: i32 = -2;

const DIRS: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
const NODIR: usize = 8;

struct Grid {
    nx: usize,
    ny: usize,
    owner: [Vec<i32>; 2],
    /// cells where no new via may go (inside pads, near holes and other vias)
    novia: Vec<bool>,
    /// cells inside copper of the net being routed (targets), per layer, by generation
    tree: [Vec<u32>; 2],
    gen: u32,
    /// heuristic weight in quarters (4 = plain A*)
    hweight: u32,
    base: f64,
    clearance: f64,
    track: f64,
}

impl Grid {
    fn idx(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x as usize >= self.nx || y as usize >= self.ny {
            None
        } else {
            Some(y as usize * self.nx + x as usize)
        }
    }
    fn pt(&self, i: usize) -> P {
        ((i % self.nx) as f64 * CELL, (i / self.nx) as f64 * CELL)
    }
    /// Cells whose centre lies within `r` of the shape.
    fn cells_near(&self, g: &Geo, r: f64) -> Vec<usize> {
        let b = g.bbox();
        let x0 = ((b.0 - r) / CELL).floor().max(0.0) as i32;
        let y0 = ((b.1 - r) / CELL).floor().max(0.0) as i32;
        let x1 = (((b.2 + r) / CELL).ceil() as i32).min(self.nx as i32 - 1);
        let y1 = (((b.3 + r) / CELL).ceil() as i32).min(self.ny as i32 - 1);
        let mut v = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let i = y as usize * self.nx + x as usize;
                if g.dist_point(self.pt(i)) <= r {
                    v.push(i);
                }
            }
        }
        v
    }
    fn stamp(&mut self, layer: u8, g: &Geo, net: i32, extra: f64) {
        let r = self.base + extra;
        for i in self.cells_near(g, r) {
            let o = &mut self.owner[layer as usize][i];
            *o = match *o {
                FREE => net,
                x if x == net => net,
                _ => BLOCKED,
            };
        }
    }
    fn mark_tree(&mut self, layer: u8, g: &Geo) {
        let gen = self.gen;
        for i in self.cells_near(g, 0.0) {
            self.tree[layer as usize][i] = gen;
        }
    }
}

/// Offsets of all cells within radius `r` (in mm) of the origin cell.
fn disc(r: f64) -> Vec<(i32, i32)> {
    let k = (r / CELL).ceil() as i32;
    let mut v = Vec::new();
    for dy in -k..=k {
        for dx in -k..=k {
            if ((dx * dx + dy * dy) as f64).sqrt() * CELL <= r + 1e-9 && (dx, dy) != (0, 0) {
                v.push((dx, dy));
            }
        }
    }
    v
}

struct NetRule {
    w: f64,
    extra: Vec<(i32, i32)>,
    via_extra: Vec<(i32, i32)>,
    /// neck-down: inside the masked cells (close to the net's own pads) the track may be narrower
    neck: Option<Neck>,
}

struct Neck {
    mask: Vec<bool>,
    w: f64,
    extra: Vec<(i32, i32)>,
}

impl NetRule {
    /// Clearance offsets for a track centred on cell (x, y).
    fn ex(&self, g: &Grid, x: i32, y: i32) -> &[(i32, i32)] {
        match (&self.neck, g.idx(x, y)) {
            (Some(nk), Some(i)) if nk.mask[i] => &nk.extra,
            _ => &self.extra,
        }
    }
}

/// How far from its own pads a power track may stay narrow to get out of a fine-pitch pad row.
const NECK_LEN: f64 = 0.8;

pub struct RouteStats {
    pub passes: usize,
}

/// Route every net, then pour. Modifies the board in place.
pub fn route(d: &Design, b: &mut Board) -> RouteStats {
    let pour = pour_net(d);
    // nets to route and their pads
    let mut net_pads: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, p) in b.pads.iter().enumerate() {
        if let Some(n) = p.net {
            net_pads.entry(n).or_default().push(i);
        }
    }
    let mut nets: Vec<usize> = net_pads.iter().filter(|(_, v)| v.len() >= 2).map(|(n, _)| *n).collect();
    let hpwl = |n: usize| -> f64 {
        let ps: Vec<P> = net_pads[&n].iter().map(|&i| b.pads[i].at).collect();
        let (x0, x1) = ps.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
        let (y0, y1) = ps.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
        (x1 - x0) + (y1 - y0)
    };
    nets.sort_by(|&a, &c| {
        let ka = hpwl(a) + 2.0 * net_pads[&a].len() as f64;
        let kc = hpwl(c) + 2.0 * net_pads[&c].len() as f64;
        ka.partial_cmp(&kc).unwrap().then(a.cmp(&c))
    });
    b.connections = nets.iter().map(|n| net_pads[n].len() - 1).sum();
    let pour_layers: Vec<u8> = match pour {
        Some(_) => [(d.pour.top, TOP), (d.pour.bottom, BOTTOM)].iter().filter(|x| x.0).map(|x| x.1).collect(),
        None => Vec::new(),
    };
    // with a pour, its net is connected last by fan-out vias, the pour itself and stitching tracks
    let poured = |n: usize| Some(n) == pour && !pour_layers.is_empty();
    let signal: Vec<usize> = nets.iter().cloned().filter(|&n| !poured(n)).collect();

    // pour net fan-outs come first so every SMD pad of the pour net keeps its escape
    if let Some(pn) = pour {
        if pour_layers.contains(&BOTTOM) && net_pads.contains_key(&pn) {
            fanout(d, b, pn, &net_pads[&pn]);
        }
    }
    // a few deterministic strategies; keep the first complete result or the best one
    let mut best: Option<(usize, f64, AllResult)> = None;
    let mut rev = signal.clone();
    rev.reverse();
    for (order, hw) in [(&signal, 6), (&rev, 6), (&signal, 4), (&rev, 4)] {
        let res = route_all(d, b, order, &net_pads, pour, hw);
        let fails = res.2.len();
        let len: f64 = res.0.iter().map(|t| (t.a.0 - t.b.0).hypot(t.a.1 - t.b.1)).sum::<f64>() + res.1.len() as f64 * 2.0;
        if best.as_ref().map(|x| (fails, len) < (x.0, x.1)).unwrap_or(true) {
            best = Some((fails, len, res));
        }
        if fails == 0 {
            break;
        }
    }
    let (tracks, vias, failed, narrowed, passes) = best.unwrap().2;
    b.tracks = tracks;
    b.vias = vias;
    b.unrouted = failed;
    b.narrowed = narrowed;
    if let Some(pn) = pour {
        if !pour_layers.is_empty() && net_pads.contains_key(&pn) {
            connect_pour_net(d, b, pn, &pour_layers, &net_pads[&pn]);
        }
    }
    RouteStats { passes }
}

/// Grid with every pad, track and via of the board stamped in.
fn grid_with_copper(d: &Design, b: &Board) -> Grid {
    let mut g = new_grid(d, b);
    for t in &b.tracks {
        let extra = Board::net_clearance(d, t.net) - d.rules.clearance;
        g.stamp(t.layer, &t.geo(), t.net as i32, extra);
    }
    for v in &b.vias {
        let extra = Board::net_clearance(d, v.net) - d.rules.clearance;
        let geo = Geo::circle(v.at, v.d / 2.0);
        for l in [TOP, BOTTOM] {
            g.stamp(l, &geo, v.net as i32, extra);
        }
        for i in g.cells_near(&Geo::circle(v.at, v.drill / 2.0), d.rules.hole_clearance + d.rules.via_drill / 2.0 + CELL) {
            g.novia[i] = true;
        }
    }
    g
}

fn add_copper(g: &mut Grid, d: &Design, b: &mut Board, ts: Vec<Track>, vs: Vec<Via>, net: usize) {
    let extra = Board::net_clearance(d, net) - d.rules.clearance;
    for t in &ts {
        g.stamp(t.layer, &t.geo(), net as i32, extra);
        g.mark_tree(t.layer, &t.geo());
    }
    for v in &vs {
        let geo = Geo::circle(v.at, v.d / 2.0);
        for l in [TOP, BOTTOM] {
            g.stamp(l, &geo, net as i32, extra);
            g.mark_tree(l, &geo);
        }
        for i in g.cells_near(&Geo::circle(v.at, v.drill / 2.0), d.rules.hole_clearance + d.rules.via_drill / 2.0 + CELL) {
            g.novia[i] = true;
        }
    }
    b.tracks.extend(ts);
    b.vias.extend(vs);
}

/// SMD pads of the pour net drop a short track and a via into the bottom pour.
fn fanout(d: &Design, b: &mut Board, pn: usize, pads: &[usize]) {
    let rule_g = new_grid(d, b);
    let rule = rule_for(d, pn, &rule_g);
    drop(rule_g);
    let mut g = grid_with_copper(d, b);
    let mut search = Search::new(g.nx * g.ny);
    for &pi in pads {
        let pad = b.pads[pi].clone();
        if pad.th() {
            continue;
        }
        if let Ok(path) = astar(&g, &mut search, d, &pad, pn as i32, &rule, Goal::Via, &[]) {
            let (ts, mut vs) = to_copper(&path, pn, rule.w, d);
            let end = path[path.len() - 1];
            vs.push(Via { net: pn, at: (end.0 as f64 * CELL, end.1 as f64 * CELL), d: d.rules.via_d, drill: d.rules.via_drill });
            add_copper(&mut g, d, b, ts, vs, pn);
        }
    }
}

/// Grid for stitching the pour net: all copper stamped, the main group marked as the tree.
fn stitch_grid(d: &Design, b: &Board, conn: &crate::drc::NetConn) -> Grid {
    let mut g = grid_with_copper(d, b);
    g.gen = 1;
    let nt = conn.pad_nodes.len();
    for (k, pi) in conn.pad_nodes.iter().enumerate() {
        if conn.node_group[k] == 0 {
            mark_pad(&mut g, &b.pads[*pi]);
        }
    }
    for (k, ti) in conn.track_nodes.iter().enumerate() {
        if conn.node_group[nt + k] == 0 {
            let t = b.tracks[*ti].clone();
            g.mark_tree(t.layer, &t.geo());
        }
    }
    for (k, vi) in conn.via_nodes.iter().enumerate() {
        if conn.node_group[nt + conn.track_nodes.len() + k] == 0 {
            let v = b.vias[*vi].clone();
            for l in [TOP, BOTTOM] {
                g.mark_tree(l, &Geo::circle(v.at, v.d / 2.0));
            }
        }
    }
    for (pi, cells) in conn.pour_cells.iter().enumerate() {
        if cells.is_empty() {
            continue;
        }
        let p = &b.pours[pi];
        let main = |x: usize, y: usize| x < p.nx && y < p.ny && cells[y * p.nx + x] == 0;
        for y in 1..g.ny.min(p.ny) {
            for x in 1..g.nx.min(p.nx) {
                if main(x - 1, y - 1) && main(x, y - 1) && main(x - 1, y) && main(x, y) {
                    g.tree[p.layer as usize][y * g.nx + x] = 1;
                }
            }
        }
    }
    g
}

/// Start cells for stitching group `gi`: all of its copper, not only the pad.
fn island_cells(g: &Grid, b: &Board, conn: &crate::drc::NetConn, gi: usize) -> Vec<(u8, usize)> {
    let mut more: Vec<(u8, usize)> = Vec::new();
    let nt = conn.pad_nodes.len();
    for (k, ti) in conn.track_nodes.iter().enumerate() {
        if conn.node_group[nt + k] == gi {
            let t = &b.tracks[*ti];
            more.extend(g.cells_near(&t.geo(), 0.0).into_iter().map(|i| (t.layer, i)));
        }
    }
    for (k, vi) in conn.via_nodes.iter().enumerate() {
        if conn.node_group[nt + conn.track_nodes.len() + k] == gi {
            let v = &b.vias[*vi];
            for l in [TOP, BOTTOM] {
                more.extend(g.cells_near(&Geo::circle(v.at, v.d / 2.0), 0.0).into_iter().map(|i| (l, i)));
            }
        }
    }
    for (pi, cells) in conn.pour_cells.iter().enumerate() {
        if cells.is_empty() {
            continue;
        }
        let p = &b.pours[pi];
        let isl = |x: usize, y: usize| x < p.nx && y < p.ny && cells[y * p.nx + x] == gi;
        for y in 1..g.ny.min(p.ny) {
            for x in 1..g.nx.min(p.nx) {
                if isl(x - 1, y - 1) && isl(x, y - 1) && isl(x - 1, y) && isl(x, y) {
                    more.push((p.layer, y * g.nx + x));
                }
            }
        }
    }
    more
}

fn pads_of_net(b: &Board, n: usize) -> Vec<usize> {
    let mut v = Vec::new();
    for (i, p) in b.pads.iter().enumerate() {
        if p.net != Some(n) {
            continue;
        }
        v.push(i);
    }
    v
}

fn connect_pour_net(d: &Design, b: &mut Board, pn: usize, layers: &[u8], _pads: &[usize]) {
    let rule_g = new_grid(d, b);
    let rule = rule_for(d, pn, &rule_g);
    let mut search = Search::new(rule_g.nx * rule_g.ny);
    drop(rule_g);
    // pour, then stitch whatever is still separate with tracks, and pour again
    let mut skip = 0;
    for round in 0..8 {
        b.pours = layers.iter().map(|&l| make_pour(d, b, pn, l)).collect();
        let conn = crate::drc::net_conn(b, pn);
        if conn.groups.len() <= 1 || round == 7 {
            break;
        }
        let mut g2 = stitch_grid(d, b, &conn);
        let mut progress = false;
        let mut stuck: Vec<(usize, BTreeMap<i32, usize>)> = Vec::new();
        for (gi, grp) in conn.groups.iter().enumerate().skip(1) {
            let pad = b.pads[grp[0]].clone();
            let more = island_cells(&g2, b, &conn, gi);
            match astar(&g2, &mut search, d, &pad, pn as i32, &rule, Goal::Tree, &more) {
                Ok(path) => {
                    let (ts, vs) = to_copper(&path, pn, rule.w, d);
                    add_copper(&mut g2, d, b, ts, vs, pn);
                    progress = true;
                }
                Err((_, bl)) => stuck.push((gi, bl)),
            }
        }
        if progress {
            continue;
        }
        // nothing moved: rip up the signal nets in the way, stitch, and route them again
        let (gi, bl) = match stuck.into_iter().next() {
            Some(x) => x,
            None => continue,
        };
        let mut victims: Vec<(usize, usize)> = bl.iter().filter(|(k, _)| **k >= 0 && **k as usize != pn).map(|(k, c)| (*c, *k as usize)).collect();
        victims.sort_by(|a, c| c.cmp(a));
        let victims: Vec<(usize, usize)> = victims.into_iter().skip(skip).take(2).collect();
        if victims.is_empty() {
            break;
        }
        let saved = (b.tracks.clone(), b.vias.clone(), b.unrouted.clone(), b.narrowed.clone());
        let vn: Vec<usize> = victims.iter().map(|v| v.1).collect();
        b.tracks.retain(|t| !vn.contains(&t.net));
        b.vias.retain(|v| !vn.contains(&v.net));
        let conn2 = crate::drc::net_conn(b, pn);
        let mut g3 = stitch_grid(d, b, &conn2);
        let pad = b.pads[conn2.groups[gi.min(conn2.groups.len() - 1)][0]].clone();
        let more = island_cells(&g3, b, &conn2, gi.min(conn2.groups.len() - 1));
        let mut ok = false;
        if let Ok(path) = astar(&g3, &mut search, d, &pad, pn as i32, &rule, Goal::Tree, &more) {
            let (ts, vs) = to_copper(&path, pn, rule.w, d);
            add_copper(&mut g3, d, b, ts, vs, pn);
            ok = true;
            for &v in &vn {
                let vp = pads_of_net(b, v);
                match route_net(&mut g3, &mut search, d, b, v, &vp) {
                    Ok((t, vv, nw)) => {
                        b.tracks.extend(t);
                        b.vias.extend(vv);
                        b.narrowed.retain(|x| x.0 != v);
                        b.narrowed.extend(nw);
                    }
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
        }
        if !ok {
            // put everything back and try the next blockers
            b.tracks = saved.0;
            b.vias = saved.1;
            b.unrouted = saved.2;
            b.narrowed = saved.3;
            skip += 1;
        }
    }
    // every exit above leaves the pours in step with the copper
    let conn = crate::drc::net_conn(b, pn);
    b.unrouted.retain(|u| u.net != pn);
    for grp in conn.groups.iter().skip(1) {
        let pad = &b.pads[grp[0]];
        b.unrouted.push(Unrouted {
            net: pn,
            pin: pad_label(d, pad),
            reason: "neither tracks nor the pour reach it; give it more room or route it by hand".into(),
        });
    }
}

pub fn pad_label(d: &Design, p: &PadI) -> String {
    format!("{}.{}", d.parts[p.part].refdes, p.name)
}

fn new_grid(d: &Design, b: &Board) -> Grid {
    let nx = (b.w / CELL).round() as usize + 1;
    let ny = (b.h / CELL).round() as usize + 1;
    let base = d.rules.clearance + d.rules.track / 2.0 + CELL * 0.5;
    let mut g = Grid {
        nx,
        ny,
        owner: [vec![FREE; nx * ny], vec![FREE; nx * ny]],
        novia: vec![false; nx * ny],
        tree: [vec![0; nx * ny], vec![0; nx * ny]],
        gen: 0,
        hweight: 6,
        base,
        clearance: d.rules.clearance,
        track: d.rules.track,
    };
    // board edge
    let edge = d.rules.edge + d.rules.track / 2.0 + CELL * 0.5;
    let via_edge = d.rules.edge + d.rules.via_d / 2.0 + CELL * 0.5;
    for i in 0..nx * ny {
        let p = g.pt(i);
        let din = b.inside_dist(p);
        if din < edge {
            g.owner[0][i] = BLOCKED;
            g.owner[1][i] = BLOCKED;
        }
        if din < via_edge {
            g.novia[i] = true;
        }
    }
    // non-plated holes
    for (c, dia) in &b.holes {
        let geo = Geo::circle(*c, dia / 2.0);
        for l in 0..2 {
            g.stamp(l, &geo, BLOCKED, d.rules.hole_clearance.max(d.rules.clearance) - d.rules.clearance);
        }
        for i in g.cells_near(&geo, d.rules.hole_clearance + d.rules.via_d / 2.0 + CELL) {
            g.novia[i] = true;
        }
    }
    // pads
    for p in &b.pads {
        let geo = p.geo();
        let (net, extra) = match p.net {
            Some(n) => (n as i32, Board::net_clearance(d, n) - d.rules.clearance),
            None => (BLOCKED, 0.0),
        };
        for l in [TOP, BOTTOM] {
            if p.on(l) {
                g.stamp(l, &geo, net, extra);
            }
        }
        for i in g.cells_near(&geo, d.rules.via_d / 2.0 + d.rules.clearance) {
            g.novia[i] = true;
        }
        if p.th() {
            for i in g.cells_near(&Geo::circle(p.at, p.drill / 2.0), d.rules.hole_clearance + d.rules.via_drill / 2.0 + CELL) {
                g.novia[i] = true;
            }
        }
    }
    g
}

fn rule_for(d: &Design, n: usize, g: &Grid) -> NetRule {
    rule_w(d, n, g, Board::net_width(d, n))
}

fn rule_w(d: &Design, n: usize, g: &Grid, w: f64) -> NetRule {
    let c = Board::net_clearance(d, n);
    let extra = (c - g.clearance) + (w - g.track) / 2.0;
    let via_extra = (c - g.clearance) + (d.rules.via_d - g.track) / 2.0;
    // the extra discs get half a cell of margin for the grid's discretisation
    NetRule { w, extra: if extra > 1e-9 { disc(extra + CELL * 0.6) } else { Vec::new() }, via_extra: disc(via_extra.max(0.0) + CELL * 0.6), neck: None }
}

fn free(g: &Grid, layer: usize, x: i32, y: i32, net: i32, extra: &[(i32, i32)]) -> Result<(), i32> {
    let i = match g.idx(x, y) {
        Some(i) => i,
        None => return Err(BLOCKED),
    };
    let o = g.owner[layer][i];
    if o != FREE && o != net {
        return Err(o);
    }
    for (dx, dy) in extra {
        if let Some(j) = g.idx(x + dx, y + dy) {
            let o = g.owner[layer][j];
            if o != FREE && o != net {
                return Err(o);
            }
        } else {
            return Err(BLOCKED);
        }
    }
    Ok(())
}

type Path = Vec<(i32, i32, u8)>;

type Routed = (Vec<Track>, Vec<Via>, Vec<(usize, String)>);

/// Route one net on the grid (stamping its copper). On failure returns the copper that did
/// route, the failed pads and the nets that blocked the search.
#[allow(clippy::type_complexity)]
fn route_net(
    g: &mut Grid,
    search: &mut Search,
    d: &Design,
    b: &Board,
    n: usize,
    pads: &[usize],
) -> Result<Routed, (Routed, Vec<Unrouted>, BTreeMap<i32, usize>)> {
    let mut order = pads.to_vec();
    let mut res = route_net_from(g, search, d, b, n, &order);
    // a boxed-in first pad leaves nothing to connect to: start from another pad instead
    for seed in 1..pads.len().min(3) {
        match &res {
            Err((r, fails, _)) if r.0.is_empty() && r.1.is_empty() && fails.len() + 1 == pads.len() && pads.len() > 2 => {
                order.swap(0, seed);
                res = route_net_from(g, search, d, b, n, &order);
            }
            _ => break,
        }
    }
    res
}

#[allow(clippy::type_complexity)]
fn route_net_from(
    g: &mut Grid,
    search: &mut Search,
    d: &Design,
    b: &Board,
    n: usize,
    pads: &[usize],
) -> Result<Routed, (Routed, Vec<Unrouted>, BTreeMap<i32, usize>)> {
    let rule = rule_for(d, n, g);
    let narrow = rule_w(d, n, g, d.rules.track.min(rule.w));
    // wide tracks may neck down right at the net's own pads (fine-pitch pins)
    let necked = if narrow.w < rule.w - 1e-9 {
        let mut mask = vec![false; g.nx * g.ny];
        for &pi in pads {
            for i in g.cells_near(&b.pads[pi].geo(), NECK_LEN) {
                mask[i] = true;
            }
        }
        let mut r = rule_for(d, n, g);
        r.neck = Some(Neck { mask, w: narrow.w, extra: narrow.extra.clone() });
        Some(r)
    } else {
        None
    };
    let mut tracks: Vec<Track> = Vec::new();
    let mut vias: Vec<Via> = Vec::new();
    let mut narrowed = Vec::new();
    let mut failed = Vec::new();
    let mut blockers: BTreeMap<i32, usize> = BTreeMap::new();
    g.gen += 1;
    let first = pads[0];
    mark_pad(g, &b.pads[first]);
    let mut tree_pts: Vec<P> = vec![b.pads[first].at];
    let mut remaining: Vec<usize> = pads[1..].to_vec();
    let extra_c = Board::net_clearance(d, n) - d.rules.clearance;
    while !remaining.is_empty() {
        // nearest remaining pad to the tree
        remaining.sort_by(|&a, &c| {
            let da = tree_pts.iter().map(|t| (t.0 - b.pads[a].at.0).hypot(t.1 - b.pads[a].at.1)).fold(f64::MAX, f64::min);
            let dc = tree_pts.iter().map(|t| (t.0 - b.pads[c].at.0).hypot(t.1 - b.pads[c].at.1)).fold(f64::MAX, f64::min);
            da.partial_cmp(&dc).unwrap().then(a.cmp(&c))
        });
        let src = remaining.remove(0);
        let pad = &b.pads[src];
        let mut res = astar(g, search, d, pad, n as i32, &rule, Goal::Tree, &[]).map(|p| (p, rule.w, false));
        if res.is_err() {
            if let Some(nr) = &necked {
                if let Ok(p) = astar(g, search, d, pad, n as i32, nr, Goal::Tree, &[]) {
                    res = Ok((p, rule.w, true));
                }
            }
        }
        if res.is_err() && narrow.w < rule.w - 1e-9 {
            // a wide net uses the default width all the way where even the neck-down does not fit
            if let Ok(p) = astar(g, search, d, pad, n as i32, &narrow, Goal::Tree, &[]) {
                narrowed.push((n, pad_label(d, pad)));
                res = Ok((p, narrow.w, false));
            }
        }
        match res {
            Ok((path, w, neck)) => {
                let nk = if neck { necked.as_ref().and_then(|r| r.neck.as_ref()).map(|x| (&*g, x)) } else { None };
                let (ts, vs) = to_copper_neck(&path, n, w, d, nk);
                for t in &ts {
                    g.stamp(t.layer, &t.geo(), n as i32, extra_c);
                    g.mark_tree(t.layer, &t.geo());
                    tree_pts.push(t.a);
                    tree_pts.push(t.b);
                }
                for v in &vs {
                    let geo = Geo::circle(v.at, v.d / 2.0);
                    for l in [TOP, BOTTOM] {
                        g.stamp(l, &geo, n as i32, extra_c);
                        g.mark_tree(l, &geo);
                    }
                    for i in g.cells_near(&Geo::circle(v.at, v.drill / 2.0), d.rules.hole_clearance + d.rules.via_drill / 2.0 + CELL) {
                        g.novia[i] = true;
                    }
                }
                tracks.extend(ts);
                vias.extend(vs);
                mark_pad(g, pad);
                tree_pts.push(pad.at);
            }
            Err((reason, bl)) => {
                for (k, v) in bl {
                    *blockers.entry(k).or_default() += v;
                }
                failed.push(Unrouted { net: n, pin: pad_label(d, pad), reason });
            }
        }
    }
    if failed.is_empty() {
        Ok((tracks, vias, narrowed))
    } else {
        Err(((tracks, vias, narrowed), failed, blockers))
    }
}

type AllResult = (Vec<Track>, Vec<Via>, Vec<Unrouted>, Vec<(usize, String)>, usize);

/// Route all nets with rip-up and reroute: when a net fails, the nets that blocked it are
/// removed and queued again behind it.
fn route_all(d: &Design, b: &Board, order: &[usize], net_pads: &BTreeMap<usize, Vec<usize>>, pour: Option<usize>, hweight: u32) -> AllResult {
    let pre_t = b.tracks.clone();
    let pre_v = b.vias.clone();
    let mut routed: BTreeMap<usize, Routed> = BTreeMap::new();
    let mut failed: BTreeMap<usize, Vec<Unrouted>> = BTreeMap::new();
    let mut attempts: BTreeMap<usize, usize> = BTreeMap::new();
    let mut queue: std::collections::VecDeque<usize> = order.iter().cloned().collect();
    let max_ripups = order.len() + 10;
    let mut ripups = 0;
    let build = |routed: &BTreeMap<usize, Routed>| -> Grid {
        let mut bb = b.clone();
        bb.tracks = pre_t.clone();
        bb.vias = pre_v.clone();
        for (t, v, _) in routed.values() {
            bb.tracks.extend(t.iter().cloned());
            bb.vias.extend(v.iter().cloned());
        }
        let mut g = grid_with_copper(d, &bb);
        g.hweight = hweight;
        g
    };
    let mut g = build(&routed);
    // pads, holes and copper laid before routing: what a rip-up search may not cross
    let fixed = build(&BTreeMap::new());
    let mut search = Search::new(g.nx * g.ny);
    while let Some(n) = queue.pop_front() {
        let rn = route_net(&mut g, &mut search, d, b, n, &net_pads[&n]);
        match rn {
            Ok(r) => {
                routed.insert(n, r);
                failed.remove(&n);
            }
            Err((partial, fails, blockers)) => {
                let att = attempts.entry(n).or_insert(0);
                *att += 1;
                let att = *att;
                // search again through other nets' copper: the nets on the cheapest such path
                // are ripped up and routed again after this one
                let mut victims: Vec<(usize, usize)> = if att <= MAX_ATTEMPTS && ripups < max_ripups {
                    rip_candidates(&g, &fixed, &mut search, d, b, n, &net_pads[&n], &fails, &routed, pour)
                } else {
                    Vec::new()
                };
                if victims.is_empty() {
                    victims = blockers
                        .iter()
                        .filter(|(k, _)| **k >= 0 && **k as usize != n && Some(**k as usize) != pour && routed.contains_key(&(**k as usize)))
                        .map(|(k, c)| (*c, *k as usize))
                        .collect();
                    victims.sort_by(|a, c| c.cmp(a));
                    victims.truncate(2);
                }
                if att <= MAX_ATTEMPTS && ripups < max_ripups && !victims.is_empty() {
                    for (_, v) in &victims {
                        routed.remove(v);
                        queue.push_back(*v);
                        ripups += 1;
                    }
                    queue.push_front(n);
                    g = build(&routed);
                    continue;
                }
                routed.insert(n, partial);
                failed.insert(n, fails);
            }
        }
    }
    let mut tracks = pre_t;
    let mut vias = pre_v;
    let mut narrowed = Vec::new();
    for (t, v, nw) in routed.into_values() {
        tracks.extend(t);
        vias.extend(v);
        narrowed.extend(nw);
    }
    (tracks, vias, failed.into_values().flatten().collect(), narrowed, ripups)
}

const MAX_ATTEMPTS: usize = 4;

/// Nets whose copper lies on the cheapest path for the failed pads of net `n` when other nets'
/// copper may be crossed at a cost. Sorted by how much of it is in the way.
#[allow(clippy::too_many_arguments)]
fn rip_candidates(
    g: &Grid,
    fixed: &Grid,
    search: &mut Search,
    d: &Design,
    b: &Board,
    n: usize,
    pads: &[usize],
    fails: &[Unrouted],
    routed: &BTreeMap<usize, Routed>,
    pour: Option<usize>,
) -> Vec<(usize, usize)> {
    let rule = rule_for(d, n, g);
    let mut hits: BTreeMap<usize, usize> = BTreeMap::new();
    for f in fails {
        let pad = match pads.iter().find(|&&i| pad_label(d, &b.pads[i]) == f.pin) {
            Some(&i) => &b.pads[i],
            None => continue,
        };
        let path = match astar_soft(g, Some(fixed), search, d, pad, n as i32, &rule, Goal::Tree, &[]) {
            Ok(p) => p,
            Err(_) => continue,
        };
        let (ts, vs) = to_copper(&path, n, rule.w, d);
        let mine: Vec<(Option<u8>, Geo)> = ts.iter().map(|t| (Some(t.layer), t.geo())).chain(vs.iter().map(|v| (None, Geo::circle(v.at, v.d / 2.0)))).collect();
        for (&m, (mt, mv, _)) in routed {
            if m == n || Some(m) == pour {
                continue;
            }
            let clr = Board::net_clearance(d, n).max(Board::net_clearance(d, m)) + CELL * 0.5;
            let theirs = mt.iter().map(|t| (Some(t.layer), t.geo())).chain(mv.iter().map(|v| (None, Geo::circle(v.at, v.d / 2.0))));
            let mut count = 0;
            for (tl, tg) in theirs {
                for (ml, mg) in &mine {
                    let same = match (tl, ml) {
                        (Some(a), Some(c)) => a == *c,
                        _ => true,
                    };
                    if same && crate::geom::dist(&tg, mg) < clr {
                        count += 1;
                    }
                }
            }
            if count > 0 {
                *hits.entry(m).or_default() += count;
            }
        }
    }
    let mut v: Vec<(usize, usize)> = hits.into_iter().map(|(m, c)| (c, m)).collect();
    v.sort_by(|a, c| c.cmp(a));
    v
}

fn mark_pad(g: &mut Grid, p: &PadI) {
    for l in [TOP, BOTTOM] {
        if p.on(l) {
            g.mark_tree(l, &p.geo());
        }
    }
}

struct Search {
    cost: Vec<u32>,
    from: Vec<u8>,
    seen: Vec<u32>,
    stamp: u32,
    dist: Vec<u32>,
    flood: Vec<bool>,
}

impl Search {
    fn new(cells: usize) -> Search {
        let n = cells * 2;
        Search { cost: vec![0; n], from: vec![0; n], seen: vec![0; n], stamp: 0, dist: Vec::new(), flood: Vec::new() }
    }
}

const STEP: u32 = 10;
const DIAG: u32 = 14;
const VIA_COST: u32 = 180;
/// cost of a step through another net's copper in a rip-up search
const SOFT_COST: u32 = 60;

#[derive(Clone, Copy, PartialEq)]
enum Goal {
    /// reach copper already connected to the net (cells marked with the current generation)
    Tree,
    /// reach any top-layer cell where a via fits (fan-out to an inner pour)
    Via,
}

fn via_ok(g: &Grid, i: usize, net: i32, rule: &NetRule) -> bool {
    let (x, y) = ((i % g.nx) as i32, (i / g.nx) as i32);
    !g.novia[i] && free(g, 0, x, y, net, &rule.via_extra).is_ok() && free(g, 1, x, y, net, &rule.via_extra).is_ok()
}

type Fail = (String, BTreeMap<i32, usize>);

#[allow(clippy::too_many_arguments)]
fn astar(g: &Grid, s: &mut Search, d: &Design, pad: &PadI, net: i32, rule: &NetRule, goal: Goal, more: &[(u8, usize)]) -> Result<Path, Fail> {
    astar_soft(g, None, s, d, pad, net, rule, goal, more)
}

/// A* search. With `fixed` (a grid holding only pads, holes and copper that may not move), the
/// copper of other routed nets becomes passable at a high cost: the path then names the nets to
/// rip up.
#[allow(clippy::too_many_arguments)]
fn astar_soft(
    g: &Grid,
    fixed: Option<&Grid>,
    s: &mut Search,
    d: &Design,
    pad: &PadI,
    net: i32,
    rule: &NetRule,
    goal: Goal,
    more: &[(u8, usize)],
) -> Result<Path, Fail> {
    s.stamp += 1;
    let stamp = s.stamp;
    // heuristic: octile distance to the nearest tree cell, ignoring obstacles (chamfer transform)
    if goal == Goal::Tree && !tree_distance(g, &mut s.dist) {
        return Err(("internal: empty routing tree".into(), BTreeMap::new()));
    }
    let hw = g.hweight;
    let dist = std::mem::take(&mut s.dist);
    let h = |x: i32, y: i32| -> u32 {
        if goal == Goal::Via {
            return 0;
        }
        // inflated heuristic: a little longer paths for far fewer expansions
        dist[y as usize * g.nx + x as usize] * hw / 4
    };
    let res = astar_inner(g, fixed, s, d, pad, net, rule, goal, more, &h, stamp);
    s.dist = dist;
    res
}

/// Flood fill over free cells (both layers, vias where allowed) from the start states.
fn reachable(g: &Grid, s: &mut Search, net: i32, rule: &NetRule, starts: &[usize], blockers: &mut BTreeMap<i32, usize>) -> bool {
    let n = g.nx * g.ny;
    s.flood.clear();
    s.flood.resize(2 * n, false);
    let mut stack: Vec<usize> = Vec::new();
    for &c in starts {
        if !s.flood[c] {
            s.flood[c] = true;
            stack.push(c);
        }
    }
    while let Some(c) = stack.pop() {
        let l = c / n;
        let ci = c % n;
        if g.tree[l][ci] == g.gen {
            return true;
        }
        let (x, y) = ((ci % g.nx) as i32, (ci / g.nx) as i32);
        for dv in DIRS.iter() {
            let (qx, qy) = (x + dv.0, y + dv.1);
            let q = match g.idx(qx, qy) {
                Some(q) => l * n + q,
                None => continue,
            };
            if s.flood[q] {
                continue;
            }
            if let Err(o) = free(g, l, qx, qy, net, rule.ex(g, qx, qy)) {
                *blockers.entry(o).or_default() += 1;
                continue;
            }
            if dv.0 != 0 && dv.1 != 0 && (free(g, l, x + dv.0, y, net, &[]).is_err() || free(g, l, x, y + dv.1, net, &[]).is_err()) {
                continue;
            }
            s.flood[q] = true;
            stack.push(q);
        }
        let q = (1 - l) * n + ci;
        if !s.flood[q]
            && !g.novia[ci]
            && free(g, l, x, y, net, &rule.via_extra).is_ok()
            && free(g, 1 - l, x, y, net, &rule.via_extra).is_ok()
            && free(g, 1 - l, x, y, net, rule.ex(g, x, y)).is_ok()
        {
            s.flood[q] = true;
            stack.push(q);
        }
    }
    false
}

/// Chamfer distance (STEP/DIAG units) from every cell to the nearest cell of the current tree.
fn tree_distance(g: &Grid, dist: &mut Vec<u32>) -> bool {
    let (nx, ny) = (g.nx, g.ny);
    dist.clear();
    dist.resize(nx * ny, u32::MAX / 4);
    let mut any = false;
    for l in 0..2 {
        for (i, &t) in g.tree[l].iter().enumerate() {
            if t == g.gen {
                dist[i] = 0;
                any = true;
            }
        }
    }
    if !any {
        return false;
    }
    for y in 0..ny {
        for x in 0..nx {
            let i = y * nx + x;
            let mut v = dist[i];
            if x > 0 {
                v = v.min(dist[i - 1] + STEP);
            }
            if y > 0 {
                v = v.min(dist[i - nx] + STEP);
                if x > 0 {
                    v = v.min(dist[i - nx - 1] + DIAG);
                }
                if x + 1 < nx {
                    v = v.min(dist[i - nx + 1] + DIAG);
                }
            }
            dist[i] = v;
        }
    }
    for y in (0..ny).rev() {
        for x in (0..nx).rev() {
            let i = y * nx + x;
            let mut v = dist[i];
            if x + 1 < nx {
                v = v.min(dist[i + 1] + STEP);
            }
            if y + 1 < ny {
                v = v.min(dist[i + nx] + STEP);
                if x + 1 < nx {
                    v = v.min(dist[i + nx + 1] + DIAG);
                }
                if x > 0 {
                    v = v.min(dist[i + nx - 1] + DIAG);
                }
            }
            dist[i] = v;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn astar_inner(
    g: &Grid,
    fixed: Option<&Grid>,
    s: &mut Search,
    d: &Design,
    pad: &PadI,
    net: i32,
    rule: &NetRule,
    goal: Goal,
    more: &[(u8, usize)],
    h: &dyn Fn(i32, i32) -> u32,
    stamp: u32,
) -> Result<Path, Fail> {
    let nx = g.nx as i32;
    let ny = g.ny as i32;
    // one search state per cell and layer; the direction of arrival is kept for bend costs
    let key = |x: i32, y: i32, l: usize| -> usize { (l * g.ny + y as usize) * g.nx + x as usize };
    let gen = g.gen;
    let is_goal = |l: usize, i: usize| -> bool {
        match goal {
            Goal::Tree => g.tree[l][i] == gen,
            Goal::Via => l == 0 && via_ok(g, i, net, rule),
        }
    };
    // Ok(extra cost) or Err(owner of the blocking cell)
    let pass = |l: usize, x: i32, y: i32, extra: &[(i32, i32)]| -> Result<u32, i32> {
        match fixed {
            None => free(g, l, x, y, net, extra).map(|_| 0),
            Some(f) => {
                free(f, l, x, y, net, extra)?;
                Ok(if free(g, l, x, y, net, extra).is_ok() { 0 } else { SOFT_COST })
            }
        }
    };
    let base = fixed.unwrap_or(g);
    let geo = pad.geo();
    let half = rule.w / 2.0;
    let mut heap: BinaryHeap<Reverse<(u32, u32, u32)>> = BinaryHeap::new();
    let mut starts = 0;
    let mut start_blockers: BTreeMap<i32, usize> = BTreeMap::new();
    for l in [TOP, BOTTOM] {
        if !pad.on(l) {
            continue;
        }
        for i in g.cells_near(&geo, 0.0) {
            let (x, y) = ((i % g.nx) as i32, (i / g.nx) as i32);
            let deep = geo.dist_point(g.pt(i)) <= -half + 1e-9;
            let ok = match pass(l as usize, x, y, rule.ex(g, x, y)) {
                Ok(_) => true,
                Err(o) => {
                    *start_blockers.entry(o).or_default() += 1;
                    deep
                }
            };
            if !ok {
                continue;
            }
            if goal == Goal::Tree && g.tree[l as usize][i] == gen {
                // already touching the tree (e.g. overlapping pads)
                return Ok(vec![(x, y, l)]);
            }
            let k = key(x, y, l as usize);
            s.cost[k] = 0;
            s.seen[k] = stamp;
            s.from[k] = NODIR as u8;
            heap.push(Reverse((h(x, y), 0, k as u32)));
            starts += 1;
        }
    }
    // further start cells: other copper already joined to the pad
    for &(l, i) in more {
        let (x, y) = ((i % g.nx) as i32, (i / g.nx) as i32);
        if free(g, l as usize, x, y, net, rule.ex(g, x, y)).is_err() {
            continue;
        }
        let k = key(x, y, l as usize);
        if s.seen[k] == stamp {
            continue;
        }
        s.cost[k] = 0;
        s.seen[k] = stamp;
        s.from[k] = NODIR as u8;
        heap.push(Reverse((h(x, y), 0, k as u32)));
        starts += 1;
    }
    if starts == 0 {
        let names = blocker_names(d, &start_blockers);
        return Err((
            format!(
                "pad is boxed in{}: track {} mm plus clearance {} mm does not fit; use a narrower track or clearance for this net",
                names,
                rule.w,
                Board::net_clearance(d, net as usize)
            ),
            start_blockers,
        ));
    }
    let mut blockers: BTreeMap<i32, usize> = BTreeMap::new();
    if goal == Goal::Tree && fixed.is_none() {
        // cheap flood fill first: an unreachable tree fails fast instead of exhausting A*
        let starts: Vec<usize> = heap.iter().map(|Reverse((_, _, k))| *k as usize).collect();
        if !reachable(g, s, net, rule, &starts, &mut blockers) {
            let names = blocker_names(d, &blockers);
            return Err((format!("no free path on either layer{}; give the board more room, move parts apart or use narrower tracks", names), blockers));
        }
        blockers.clear();
    }
    let mut expanded = 0usize;
    let limit = if goal == Goal::Via { 40_000 } else { g.nx * g.ny * 3 };
    while let Some(Reverse((_, cost, k))) = heap.pop() {
        let k = k as usize;
        if s.cost[k] < cost {
            continue;
        }
        expanded += 1;
        if expanded > limit {
            break;
        }
        let dir = (s.from[k] & 0x0f) as usize;
        let x = (k % g.nx) as i32;
        let y = ((k / g.nx) % g.ny) as i32;
        let l = k / (g.nx * g.ny);
        let ci = y as usize * g.nx + x as usize;
        if s.from[k] != NODIR as u8 && is_goal(l, ci) {
            // reached: walk back
            let mut path = vec![(x, y, l as u8)];
            let mut kk = k;
            loop {
                let f = s.from[kk];
                if f == NODIR as u8 {
                    break;
                }
                let (mut px, mut py) = ((kk % g.nx) as i32, ((kk / g.nx) % g.ny) as i32);
                let mut pl = kk / (g.nx * g.ny);
                if f & 0x80 != 0 {
                    pl = 1 - pl;
                } else {
                    let dv = DIRS[f as usize];
                    px -= dv.0;
                    py -= dv.1;
                }
                kk = key(px, py, pl);
                path.push((px, py, pl as u8));
            }
            path.reverse();
            return Ok(path);
        }
        // planar moves
        for (nd, dv) in DIRS.iter().enumerate() {
            if dir != NODIR {
                let turn = (nd as i32 - dir as i32).rem_euclid(8);
                if turn == 4 || turn == 3 || turn == 5 {
                    continue;
                }
            }
            let (qx, qy) = (x + dv.0, y + dv.1);
            if qx < 0 || qy < 0 || qx >= nx || qy >= ny {
                continue;
            }
            let soft = match pass(l, qx, qy, rule.ex(g, qx, qy)) {
                Ok(c) => c,
                Err(o) => {
                    *blockers.entry(o).or_default() += 1;
                    continue;
                }
            };
            // diagonal moves must not cut a blocked corner
            if dv.0 != 0 && dv.1 != 0 && (free(base, l, x + dv.0, y, net, &[]).is_err() || free(base, l, x, y + dv.1, net, &[]).is_err()) {
                continue;
            }
            let mut c = cost + soft + if dv.0 != 0 && dv.1 != 0 { DIAG } else { STEP };
            if dir != NODIR && dir != nd {
                let turn = (nd as i32 - dir as i32).rem_euclid(8);
                c += if turn == 1 || turn == 7 { 6 } else { 25 };
            }
            // layer direction preference: top horizontal, bottom vertical
            let pref = if l == 0 { dv.1 == 0 } else { dv.0 == 0 };
            if !pref {
                c += if dv.0 != 0 && dv.1 != 0 { 2 } else { 4 };
            }
            let kq = key(qx, qy, l);
            if s.seen[kq] != stamp || c < s.cost[kq] {
                s.seen[kq] = stamp;
                s.cost[kq] = c;
                s.from[kq] = nd as u8;
                heap.push(Reverse((c + h(qx, qy), c, kq as u32)));
            }
        }
        // via
        if goal == Goal::Tree && !base.novia[ci] {
            let ol = 1 - l;
            // the via, and the track end that leaves it on the other layer, must both fit
            let p1 = pass(l, x, y, &rule.via_extra);
            let p2 = pass(ol, x, y, &rule.via_extra);
            let p3 = pass(ol, x, y, rule.ex(g, x, y));
            if let (Ok(c1), Ok(c2), Ok(c3)) = (p1, p2, p3) {
                let soft = if g.novia[ci] { SOFT_COST } else { 0 } + c1.max(c2).max(c3);
                let c = cost + VIA_COST + soft;
                let kq = key(x, y, ol);
                if s.seen[kq] != stamp || c < s.cost[kq] {
                    s.seen[kq] = stamp;
                    s.cost[kq] = c;
                    s.from[kq] = 0x80 | dir as u8;
                    heap.push(Reverse((c + h(x, y), c, kq as u32)));
                }
            }
        }
    }
    let names = blocker_names(d, &blockers);
    Err((format!("no free path on either layer{}; give the board more room, move parts apart or use narrower tracks", names), blockers))
}

fn blocker_names(d: &Design, m: &BTreeMap<i32, usize>) -> String {
    let mut v: Vec<(usize, i32)> = m.iter().map(|(k, c)| (*c, *k)).collect();
    v.sort_by(|a, b| b.cmp(a));
    let mut names: Vec<String> = Vec::new();
    for (_, k) in v.iter().take(4) {
        let s = if *k >= 0 { format!("net {}", d.nets[*k as usize].name) } else { "the board edge, holes or unconnected pads".to_string() };
        if !names.contains(&s) {
            names.push(s);
        }
    }
    if names.is_empty() {
        String::new()
    } else {
        format!(" (blocked by {})", names.join(", "))
    }
}

/// Turn a cell path into tracks (collinear runs merged) and vias.
fn to_copper(path: &Path, net: usize, w: f64, d: &Design) -> (Vec<Track>, Vec<Via>) {
    to_copper_neck(path, net, w, d, None)
}

/// Like `to_copper`, with segments inside the neck mask at the neck width (runs are split where
/// the path enters or leaves the mask, so every wide segment lies on cells checked for it).
fn to_copper_neck(path: &Path, net: usize, w: f64, d: &Design, neck: Option<(&Grid, &Neck)>) -> (Vec<Track>, Vec<Via>) {
    let in_neck = |c: &(i32, i32, u8)| -> bool {
        match neck {
            Some((g, nk)) => g.idx(c.0, c.1).map(|i| nk.mask[i]).unwrap_or(false),
            None => false,
        }
    };
    let mut tracks = Vec::new();
    let mut vias = Vec::new();
    let pt = |c: &(i32, i32, u8)| (c.0 as f64 * CELL, c.1 as f64 * CELL);
    let mut i = 0;
    while i < path.len() {
        // a run on one layer
        let l = path[i].2;
        let mut j = i;
        while j + 1 < path.len() && path[j + 1].2 == l {
            j += 1;
        }
        let run = &path[i..=j];
        if run.len() >= 2 {
            let mut start = 0;
            for k in 1..run.len() {
                let last = k == run.len() - 1;
                let bend = !last && {
                    let d1 = (run[k].0 - run[k - 1].0, run[k].1 - run[k - 1].1);
                    let d2 = (run[k + 1].0 - run[k].0, run[k + 1].1 - run[k].1);
                    d1 != d2 || in_neck(&run[k]) != in_neck(&run[k + 1])
                };
                if bend || last {
                    let narrow = run[start..=k].iter().any(&in_neck);
                    let tw = match neck {
                        Some((_, nk)) if narrow => nk.w,
                        _ => w,
                    };
                    tracks.push(Track { net, layer: l, a: pt(&run[start]), b: pt(&run[k]), w: tw });
                    start = k;
                }
            }
        }
        if j + 1 < path.len() {
            vias.push(Via { net, at: pt(&path[j]), d: d.rules.via_d, drill: d.rules.via_drill });
        }
        i = j + 1;
    }
    (tracks, vias)
}

// ------------------------------------------------------------------ pour

fn make_pour(d: &Design, b: &Board, net: usize, layer: u8) -> Pour {
    let nx = (b.w / CELL).ceil() as usize;
    let ny = (b.h / CELL).ceil() as usize;
    let half_diag = CELL * std::f64::consts::FRAC_1_SQRT_2;
    let mut bits = vec![false; nx * ny];
    let center = |x: usize, y: usize| ((x as f64 + 0.5) * CELL, (y as f64 + 0.5) * CELL);
    let edge = d.rules.edge + half_diag + 0.01;
    for y in 0..ny {
        for x in 0..nx {
            bits[y * nx + x] = b.inside_dist(center(x, y)) >= edge;
        }
    }
    // other-net copper and holes clear the pour
    let mut obstacles: Vec<(Geo, f64)> = Vec::new();
    let pc = d.rules.pour_clearance;
    for p in &b.pads {
        if p.on(layer) && p.net != Some(net) {
            let c = p.net.map(|n| Board::net_clearance(d, n)).unwrap_or(d.rules.clearance).max(pc);
            obstacles.push((p.geo(), c));
        }
    }
    for t in &b.tracks {
        if t.layer == layer && t.net != net {
            obstacles.push((t.geo(), Board::net_clearance(d, t.net).max(pc)));
        }
    }
    for v in &b.vias {
        if v.net != net {
            obstacles.push((Geo::circle(v.at, v.d / 2.0), Board::net_clearance(d, v.net).max(pc)));
        }
    }
    for (c, dia) in &b.holes {
        obstacles.push((Geo::circle(*c, dia / 2.0), d.rules.hole_clearance.max(pc)));
    }
    for (geo, c) in &obstacles {
        let r = c + half_diag + 0.01;
        let bb = geo.bbox();
        let x0 = (((bb.0 - r) / CELL).floor().max(0.0)) as usize;
        let y0 = (((bb.1 - r) / CELL).floor().max(0.0)) as usize;
        let x1 = ((((bb.2 + r) / CELL).ceil()) as usize).min(nx.saturating_sub(1));
        let y1 = ((((bb.3 + r) / CELL).ceil()) as usize).min(ny.saturating_sub(1));
        for y in y0..=y1 {
            for x in x0..=x1 {
                if bits[y * nx + x] && geo.dist_point(center(x, y)) < r {
                    bits[y * nx + x] = false;
                }
            }
        }
    }
    // keep only islands that touch this net's copper on this layer
    let mut own: Vec<Geo> = Vec::new();
    for p in &b.pads {
        if p.on(layer) && p.net == Some(net) {
            own.push(p.geo());
        }
    }
    for t in &b.tracks {
        if t.layer == layer && t.net == net {
            own.push(t.geo());
        }
    }
    for v in &b.vias {
        if v.net == net {
            own.push(Geo::circle(v.at, v.d / 2.0));
        }
    }
    let mut comp = vec![u32::MAX; nx * ny];
    let mut keep = vec![false; nx * ny];
    let mut ncomp = 0u32;
    for start in 0..nx * ny {
        if !bits[start] || comp[start] != u32::MAX {
            continue;
        }
        let mut stack = vec![start];
        comp[start] = ncomp;
        let mut cells = Vec::new();
        while let Some(i) = stack.pop() {
            cells.push(i);
            let (x, y) = (i % nx, i / nx);
            let mut nb = Vec::with_capacity(4);
            if x > 0 {
                nb.push(i - 1);
            }
            if x + 1 < nx {
                nb.push(i + 1);
            }
            if y > 0 {
                nb.push(i - nx);
            }
            if y + 1 < ny {
                nb.push(i + nx);
            }
            for j in nb {
                if bits[j] && comp[j] == u32::MAX {
                    comp[j] = ncomp;
                    stack.push(j);
                }
            }
        }
        let touches = cells.iter().any(|&i| {
            let c = center(i % nx, i / nx);
            own.iter().any(|g| g.dist_point(c) <= 0.0)
        });
        // tiny slivers are not worth keeping
        if touches && cells.len() >= 4 {
            for i in cells {
                keep[i] = true;
            }
        }
        ncomp += 1;
    }
    let (rings, regions) = trace(&keep, nx, ny, CELL);
    Pour { net, layer, cell: CELL, nx, ny, bits: keep, rings, regions }
}

/// Trace a bitmap into drawable outlines. Returns rings in painting order (dark/clear by
/// nesting depth) and, for SVG, regions made of an outer ring and its holes.
#[allow(clippy::type_complexity)]
pub fn trace(bits: &[bool], nx: usize, ny: usize, cell: f64) -> (Vec<(bool, Vec<P>)>, Vec<Vec<Vec<P>>>) {
    // padded image so the outside is one background component
    let w = nx + 2;
    let h = ny + 2;
    let at = |x: usize, y: usize| -> bool { x >= 1 && y >= 1 && x <= nx && y <= ny && bits[(y - 1) * nx + (x - 1)] };
    let mut comp = vec![u32::MAX; w * h];
    let mut kind: Vec<bool> = Vec::new(); // true = copper component
    for start in 0..w * h {
        if comp[start] != u32::MAX {
            continue;
        }
        let v = at(start % w, start / w);
        let id = kind.len() as u32;
        kind.push(v);
        comp[start] = id;
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            for dy in -1..=1i32 {
                for dx in -1..=1i32 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    // copper uses 4-connectivity, background 8-connectivity
                    if v && dx != 0 && dy != 0 {
                        continue;
                    }
                    let (qx, qy) = (x + dx, y + dy);
                    if qx < 0 || qy < 0 || qx >= w as i32 || qy >= h as i32 {
                        continue;
                    }
                    let j = qy as usize * w + qx as usize;
                    if comp[j] == u32::MAX && at(qx as usize, qy as usize) == v {
                        comp[j] = id;
                        stack.push(j);
                    }
                }
            }
        }
    }
    let nc = kind.len();
    // adjacency and depth (BFS from the outside)
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); nc];
    for y in 0..h {
        for x in 0..w {
            let a = comp[y * w + x];
            for (qx, qy) in [(x + 1, y), (x, y + 1)] {
                if qx < w && qy < h {
                    let c = comp[qy * w + qx];
                    if c != a && !adj[a as usize].contains(&c) {
                        adj[a as usize].push(c);
                        adj[c as usize].push(a);
                    }
                }
            }
        }
    }
    let mut depth = vec![u32::MAX; nc];
    let mut parent = vec![u32::MAX; nc];
    let root = comp[0];
    depth[root as usize] = 0;
    let mut q = std::collections::VecDeque::from([root]);
    while let Some(c) = q.pop_front() {
        let mut nb = adj[c as usize].clone();
        nb.sort();
        for n in nb {
            if depth[n as usize] == u32::MAX {
                depth[n as usize] = depth[c as usize] + 1;
                parent[n as usize] = c;
                q.push_back(n);
            }
        }
    }
    // boundary edges of each component against its parent, on the corner lattice
    let mut edges: Vec<BTreeMap<(i32, i32), Vec<(i32, i32)>>> = vec![BTreeMap::new(); nc];
    for y in 0..h {
        for x in 0..w {
            let c = comp[y * w + x];
            if c == root {
                continue;
            }
            let p = parent[c as usize];
            let (xi, yi) = (x as i32, y as i32);
            // neighbour, and the edge (from, to) with the component on the left (y down)
            let cand = [
                ((xi + 1, yi), (xi + 1, yi + 1), (xi + 1, yi)),
                ((xi - 1, yi), (xi, yi), (xi, yi + 1)),
                ((xi, yi + 1), (xi, yi + 1), (xi + 1, yi + 1)),
                ((xi, yi - 1), (xi + 1, yi), (xi, yi)),
            ];
            for ((nxp, nyp), a, bb) in cand {
                let nc_id = if nxp < 0 || nyp < 0 || nxp >= w as i32 || nyp >= h as i32 { root } else { comp[nyp as usize * w + nxp as usize] };
                if nc_id == p {
                    edges[c as usize].entry(a).or_default().push(bb);
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..nc).filter(|&c| c as u32 != root && depth[c] != u32::MAX).collect();
    order.sort_by_key(|&c| (depth[c], c));
    let mut ring_of: Vec<Vec<P>> = vec![Vec::new(); nc];
    for &c in &order {
        let e = &mut edges[c];
        let start = match e.keys().next() {
            Some(k) => *k,
            None => continue,
        };
        let mut ring: Vec<(i32, i32)> = vec![start];
        let mut cur = start;
        let mut prev_dir = (0, 0);
        loop {
            let outs = match e.get_mut(&cur) {
                Some(v) if !v.is_empty() => v,
                _ => break,
            };
            // at a saddle choose by connectivity: copper hugs (turn left), background joins (turn right)
            let pick = if outs.len() == 1 {
                0
            } else {
                let mut best = 0;
                let mut best_score = i32::MIN;
                for (k, o) in outs.iter().enumerate() {
                    let d = (o.0 - cur.0, o.1 - cur.1);
                    // cross product sign: with y down, left turn = negative
                    let cr = prev_dir.0 * d.1 - prev_dir.1 * d.0;
                    let score = if kind[c] { -cr } else { cr };
                    if score > best_score {
                        best_score = score;
                        best = k;
                    }
                }
                best
            };
            let nxt = outs.remove(pick);
            prev_dir = (nxt.0 - cur.0, nxt.1 - cur.1);
            cur = nxt;
            if cur == start {
                break;
            }
            ring.push(cur);
        }
        // drop collinear points; lattice corner (i, j) is at ((i - 1) * cell, (j - 1) * cell)
        let n = ring.len();
        let mut pts = Vec::new();
        for i in 0..n {
            let a = ring[(i + n - 1) % n];
            let bpt = ring[i];
            let cpt = ring[(i + 1) % n];
            let d1 = (bpt.0 - a.0, bpt.1 - a.1);
            let d2 = (cpt.0 - bpt.0, cpt.1 - bpt.1);
            if d1 != d2 {
                pts.push(((bpt.0 - 1) as f64 * cell, (bpt.1 - 1) as f64 * cell));
            }
        }
        ring_of[c] = pts;
    }
    let mut rings = Vec::new();
    for &c in &order {
        if ring_of[c].len() >= 3 {
            rings.push((kind[c], ring_of[c].clone()));
        }
    }
    let mut regions = Vec::new();
    for &c in &order {
        if !kind[c] || ring_of[c].len() < 3 {
            continue;
        }
        let mut reg = vec![ring_of[c].clone()];
        for &k in &order {
            if parent[k] == c as u32 && ring_of[k].len() >= 3 {
                reg.push(ring_of[k].clone());
            }
        }
        regions.push(reg);
    }
    (rings, regions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(r: &[P]) -> f64 {
        let n = r.len();
        (0..n).map(|i| r[i].0 * r[(i + 1) % n].1 - r[(i + 1) % n].0 * r[i].1).sum::<f64>().abs() / 2.0
    }

    #[test]
    fn trace_square_with_hole() {
        // 6x6 block with a 2x2 hole and an island inside the hole? (hole only)
        let nx = 8;
        let ny = 8;
        let mut bits = vec![false; nx * ny];
        for y in 1..7 {
            for x in 1..7 {
                bits[y * nx + x] = !(3..5).contains(&x) || !(3..5).contains(&y);
            }
        }
        let (rings, regions) = trace(&bits, nx, ny, 1.0);
        assert_eq!(rings.len(), 2);
        assert!(rings[0].0 && !rings[1].0);
        assert!((area(&rings[0].1) - 36.0).abs() < 1e-9);
        assert!((area(&rings[1].1) - 4.0).abs() < 1e-9);
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].len(), 2);
    }

    #[test]
    fn trace_diagonal_pixels_stay_separate() {
        let nx = 4;
        let ny = 4;
        let mut bits = vec![false; nx * ny];
        bits[nx + 1] = true;
        bits[2 * nx + 2] = true;
        let (rings, _) = trace(&bits, nx, ny, 1.0);
        assert_eq!(rings.len(), 2);
        for r in &rings {
            assert!((area(&r.1) - 1.0).abs() < 1e-9);
        }
    }
}
