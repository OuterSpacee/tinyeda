//! Design rule check on the finished board: exact geometry, independent of the router grid.

use crate::board::{Board, BOTTOM, TOP};
use crate::geom::{dist, Geo, P};
use crate::json::Json;
use crate::model::Design;
use crate::units::fmt_mm;

#[derive(Clone, Debug)]
pub struct Issue {
    pub code: &'static str,
    pub error: bool,
    pub msg: String,
    /// location in fab coordinates (origin bottom-left, y up)
    pub at: Option<P>,
}

impl Issue {
    pub fn render(&self) -> String {
        let at = match self.at {
            Some(p) => format!(" at ({}, {})", fmt_mm(p.0), fmt_mm(p.1)),
            None => String::new(),
        };
        format!("{} {}{}: {}", if self.error { "error" } else { "warning" }, self.code, at, self.msg)
    }
    pub fn to_json(&self) -> Json {
        let mut j = Json::obj().with("severity", Json::Str(if self.error { "error" } else { "warning" }.into())).with("code", Json::Str(self.code.into()));
        if let Some(p) = self.at {
            j = j.with("x", Json::Num(round3(p.0))).with("y", Json::Num(round3(p.1)));
        }
        j.with("message", Json::Str(self.msg.clone()))
    }
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Pad(usize),
    Track(usize),
    Via(usize),
}

struct Item {
    kind: Kind,
    net: Option<usize>,
    geo: Geo,
    top: bool,
    bottom: bool,
}

fn items(b: &Board) -> Vec<Item> {
    let mut v = Vec::new();
    for (i, p) in b.pads.iter().enumerate() {
        v.push(Item { kind: Kind::Pad(i), net: p.net, geo: p.geo(), top: p.on(TOP), bottom: p.on(BOTTOM) });
    }
    for (i, t) in b.tracks.iter().enumerate() {
        v.push(Item { kind: Kind::Track(i), net: Some(t.net), geo: t.geo(), top: t.layer == TOP, bottom: t.layer == BOTTOM });
    }
    for (i, via) in b.vias.iter().enumerate() {
        v.push(Item { kind: Kind::Via(i), net: Some(via.net), geo: Geo::circle(via.at, via.d / 2.0), top: true, bottom: true });
    }
    v
}

fn describe(d: &Design, b: &Board, k: Kind) -> String {
    match k {
        Kind::Pad(i) => {
            let p = &b.pads[i];
            let net = p.net.map(|n| d.nets[n].name.clone()).unwrap_or_else(|| "no net".into());
            format!("pad {}.{} ({})", d.parts[p.part].refdes, p.name, net)
        }
        Kind::Track(i) => {
            let t = &b.tracks[i];
            format!("track of {} on {}", d.nets[t.net].name, if t.layer == TOP { "top" } else { "bottom" })
        }
        Kind::Via(i) => format!("via of {}", d.nets[b.vias[i].net].name),
    }
}

/// Spatial bins for quick neighbour queries.
struct Bins {
    size: f64,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<usize>>,
}

impl Bins {
    fn new(w: f64, h: f64, size: f64) -> Bins {
        let nx = (w / size).ceil() as usize + 2;
        let ny = (h / size).ceil() as usize + 2;
        Bins { size, nx, ny, cells: vec![Vec::new(); nx * ny] }
    }
    fn range(&self, bb: (f64, f64, f64, f64)) -> (usize, usize, usize, usize) {
        let f = |v: f64, n: usize| ((v / self.size).floor() as i64 + 1).clamp(0, n as i64 - 1) as usize;
        (f(bb.0, self.nx), f(bb.1, self.ny), f(bb.2, self.nx), f(bb.3, self.ny))
    }
    fn insert(&mut self, id: usize, bb: (f64, f64, f64, f64)) {
        let (x0, y0, x1, y1) = self.range(bb);
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.cells[y * self.nx + x].push(id);
            }
        }
    }
    fn query(&self, bb: (f64, f64, f64, f64)) -> Vec<usize> {
        let (x0, y0, x1, y1) = self.range(bb);
        let mut v = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                v.extend_from_slice(&self.cells[y * self.nx + x]);
            }
        }
        v.sort_unstable();
        v.dedup();
        v
    }
}

fn grow(bb: (f64, f64, f64, f64), r: f64) -> (f64, f64, f64, f64) {
    (bb.0 - r, bb.1 - r, bb.2 + r, bb.3 + r)
}

const EPS: f64 = 1e-6;

/// Run every check. Issues are sorted errors first, then by code and position.
/// position, diameter, description, (net, part refdes) for plated holes
type Drill = (P, f64, String, Option<(usize, String)>);

pub fn check(d: &Design, b: &Board) -> Vec<Issue> {
    let mut out: Vec<Issue> = Vec::new();
    let r = &d.rules;
    let its = items(b);
    let max_c = d.nets.iter().enumerate().map(|(n, _)| Board::net_clearance(d, n)).fold(r.clearance, f64::max).max(r.pour_clearance);
    let mut bins = Bins::new(b.w, b.h, 2.0);
    for (i, it) in its.iter().enumerate() {
        bins.insert(i, grow(it.geo.bbox(), max_c));
    }
    let clear = |n: Option<usize>| n.map(|n| Board::net_clearance(d, n)).unwrap_or(r.clearance);
    let fab = |p: P| b.to_fab(p);
    let centre = |g: &Geo| {
        let bb = g.bbox();
        ((bb.0 + bb.2) / 2.0, (bb.1 + bb.3) / 2.0)
    };
    // 1. copper clearance and shorts
    for (i, a) in its.iter().enumerate() {
        for j in bins.query(a.geo.bbox()) {
            if j <= i {
                continue;
            }
            let c = &its[j];
            if !((a.top && c.top) || (a.bottom && c.bottom)) {
                continue;
            }
            if a.net.is_some() && a.net == c.net {
                continue;
            }
            // two pads of one footprint pin group with no net are the same metal
            if let (Kind::Pad(pi), Kind::Pad(pj)) = (a.kind, c.kind) {
                if b.pads[pi].part == b.pads[pj].part && b.pads[pi].name == b.pads[pj].name {
                    continue;
                }
            }
            let need = clear(a.net).max(clear(c.net));
            let dd = dist(&a.geo, &c.geo);
            if dd < need - EPS {
                let at = fab(mid(centre(&a.geo), centre(&c.geo)));
                if dd <= 0.0 && a.net.is_some() && c.net.is_some() {
                    out.push(Issue {
                        code: "E501",
                        error: true,
                        msg: format!("short: {} touches {}", describe(d, b, a.kind), describe(d, b, c.kind)),
                        at: Some(at),
                    });
                } else {
                    out.push(Issue {
                        code: "E502",
                        error: true,
                        msg: format!(
                            "clearance {} mm < {} mm between {} and {}",
                            fmt_mm(dd.max(0.0)),
                            fmt_mm(need),
                            describe(d, b, a.kind),
                            describe(d, b, c.kind)
                        ),
                        at: Some(at),
                    });
                }
            }
        }
    }
    // 2. pours against other nets and the edge
    for p in &b.pours {
        let half = p.cell / 2.0;
        let mut reported = 0;
        for y in 0..p.ny {
            for x in 0..p.nx {
                if !p.at(x, y) {
                    continue;
                }
                let c = ((x as f64 + 0.5) * p.cell, (y as f64 + 0.5) * p.cell);
                let sq = Geo::Rect { c, hw: half, hh: half };
                // edge: the farthest corner of the cell must stay inside by the edge clearance
                let corner_in =
                    [(-half, -half), (half, -half), (half, half), (-half, half)].iter().map(|o| b.inside_dist((c.0 + o.0, c.1 + o.1))).fold(f64::MAX, f64::min);
                if corner_in < r.edge - EPS && reported < 3 {
                    out.push(Issue {
                        code: "E503",
                        error: true,
                        msg: format!("{} pour is {} mm from the board edge (min {})", d.nets[p.net].name, fmt_mm(corner_in), fmt_mm(r.edge)),
                        at: Some(fab(c)),
                    });
                    reported += 1;
                }
                for j in bins.query(sq.bbox()) {
                    let it = &its[j];
                    if it.net == Some(p.net) || !(if p.layer == TOP { it.top } else { it.bottom }) {
                        continue;
                    }
                    let need = clear(it.net).max(r.pour_clearance);
                    let dd = dist(&sq, &it.geo);
                    if dd < need - EPS && reported < 3 {
                        out.push(Issue {
                            code: "E504",
                            error: true,
                            msg: format!("{} pour is {} mm from {} (min {})", d.nets[p.net].name, fmt_mm(dd.max(0.0)), describe(d, b, it.kind), fmt_mm(need)),
                            at: Some(fab(c)),
                        });
                        reported += 1;
                    }
                }
            }
        }
    }
    // 3. widths, drills, annular rings
    for t in &b.tracks {
        if t.w < r.min_track - EPS {
            out.push(Issue {
                code: "E505",
                error: true,
                msg: format!("track of {} is {} mm wide (min {})", d.nets[t.net].name, fmt_mm(t.w), fmt_mm(r.min_track)),
                at: Some(fab(t.a)),
            });
        }
    }
    let mut drills: Vec<Drill> = Vec::new();
    for v in &b.vias {
        drills.push((v.at, v.drill, format!("via of {}", d.nets[v.net].name), None));
        if v.drill < r.min_drill - EPS {
            out.push(Issue { code: "E506", error: true, msg: format!("via drill {} mm < {} mm", fmt_mm(v.drill), fmt_mm(r.min_drill)), at: Some(fab(v.at)) });
        }
        if (v.d - v.drill) / 2.0 < r.min_annular - EPS {
            out.push(Issue {
                code: "E507",
                error: true,
                msg: format!("via annular ring {} mm < {} mm", fmt_mm((v.d - v.drill) / 2.0), fmt_mm(r.min_annular)),
                at: Some(fab(v.at)),
            });
        }
    }
    for (i, p) in b.pads.iter().enumerate() {
        if !p.th() {
            continue;
        }
        let label = format!("pad {}.{}", d.parts[p.part].refdes, p.name);
        drills.push((p.at, p.drill, label.clone(), Some((p.part, p.name.clone()))));
        let _ = i;
        if p.drill < r.min_drill - EPS {
            out.push(Issue {
                code: "E506",
                error: true,
                msg: format!("{} drill {} mm < {} mm", label, fmt_mm(p.drill), fmt_mm(r.min_drill)),
                at: Some(fab(p.at)),
            });
        }
        let ring = (p.size.0.min(p.size.1) - p.drill) / 2.0;
        if ring < r.min_annular - EPS {
            out.push(Issue {
                code: "E507",
                error: true,
                msg: format!("{} annular ring {} mm < {} mm", label, fmt_mm(ring), fmt_mm(r.min_annular)),
                at: Some(fab(p.at)),
            });
        }
    }
    for (c, dia) in &b.holes {
        drills.push((*c, *dia, "mounting hole".into(), None));
    }
    // 4. hole to hole
    for i in 0..drills.len() {
        for j in i + 1..drills.len() {
            let (a, c) = (&drills[i], &drills[j]);
            if a.3.is_some() && a.3 == c.3 {
                continue;
            }
            let gap = (a.0 .0 - c.0 .0).hypot(a.0 .1 - c.0 .1) - a.1 / 2.0 - c.1 / 2.0;
            if gap < r.hole_clearance - EPS {
                out.push(Issue {
                    code: "E508",
                    error: true,
                    msg: format!("holes {} mm apart (min {}): {} and {}", fmt_mm(gap.max(0.0)), fmt_mm(r.hole_clearance), a.2, c.2),
                    at: Some(fab(mid(a.0, c.0))),
                });
            }
        }
    }
    // 5. copper to board edge and to mounting holes
    for it in &its {
        let din = match it.geo {
            Geo::Cap { a, b: bb, r: rr } => b.inside_dist(a).min(b.inside_dist(bb)) - rr,
            Geo::Rect { c, hw, hh } => {
                [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)].iter().map(|o| b.inside_dist((c.0 + o.0, c.1 + o.1))).fold(f64::MAX, f64::min)
            }
        };
        if din < r.edge - EPS {
            out.push(Issue {
                code: "E509",
                error: true,
                msg: format!("{} is {} mm from the board edge (min {})", describe(d, b, it.kind), fmt_mm(din), fmt_mm(r.edge)),
                at: Some(fab(centre(&it.geo))),
            });
        }
        for (c, dia) in &b.holes {
            let dd = dist(&it.geo, &Geo::circle(*c, dia / 2.0));
            if dd < r.hole_clearance - EPS {
                out.push(Issue {
                    code: "E510",
                    error: true,
                    msg: format!("{} is {} mm from a mounting hole (min {})", describe(d, b, it.kind), fmt_mm(dd.max(0.0)), fmt_mm(r.hole_clearance)),
                    at: Some(fab(*c)),
                });
            }
        }
    }
    // 6. parts on the board and not on top of each other
    for (i, pp) in b.parts.iter().enumerate() {
        let c = pp.courtyard();
        let din = [(c.0, c.1), (c.2, c.1), (c.2, c.3), (c.0, c.3)].iter().map(|p| b.inside_dist(*p)).fold(f64::MAX, f64::min);
        if din < -EPS {
            let generic_edge = d.parts[pp.part].ty.cat == crate::library::Category::Connector;
            out.push(Issue {
                code: "E511",
                error: !generic_edge,
                msg: format!("{} courtyard extends {} mm past the board edge", d.parts[pp.part].refdes, fmt_mm(-din)),
                at: Some(fab(pp.at)),
            });
        }
        for q in &b.parts[i + 1..] {
            let e = q.courtyard();
            if c.0 < e.2 - EPS && e.0 < c.2 - EPS && c.1 < e.3 - EPS && e.1 < c.3 - EPS {
                out.push(Issue {
                    code: "W512",
                    error: false,
                    msg: format!("courtyards of {} and {} overlap", d.parts[pp.part].refdes, d.parts[q.part].refdes),
                    at: Some(fab(mid(pp.at, q.at))),
                });
            }
        }
    }
    // 7. connectivity
    let mut nets: Vec<usize> = b.pads.iter().filter_map(|p| p.net).collect();
    nets.sort_unstable();
    nets.dedup();
    for n in nets {
        let groups = net_groups(b, n);
        for g in groups.iter().skip(1) {
            let p = &b.pads[g[0]];
            let label = format!("{}.{}", d.parts[p.part].refdes, p.name);
            let labels: Vec<String> = g.iter().map(|&i| format!("{}.{}", d.parts[b.pads[i].part].refdes, b.pads[i].name)).collect();
            let why = b
                .unrouted
                .iter()
                .find(|u| u.net == n && labels.contains(&u.pin))
                .or_else(|| b.unrouted.iter().find(|u| u.net == n))
                .map(|u| format!(": {}", u.reason))
                .unwrap_or_else(|| ": the router found no path for it".into());
            out.push(Issue {
                code: "E513",
                error: true,
                msg: format!("net {}: {} is not connected to the rest of the net{}", d.nets[n].name, label, why),
                at: Some(fab(p.at)),
            });
        }
    }
    for (n, pin) in &b.narrowed {
        out.push(Issue {
            code: "W520",
            error: false,
            msg: format!(
                "net {}: the connection from {} uses {} mm track because {} mm did not fit",
                d.nets[*n].name,
                pin,
                fmt_mm(r.track),
                fmt_mm(Board::net_width(d, *n))
            ),
            at: None,
        });
    }
    out.sort_by(|a, c| (!a.error, a.code, a.msg.clone()).cmp(&(!c.error, c.code, c.msg.clone())));
    out
}

fn mid(a: P, b: P) -> P {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

/// Connected groups of pads of one net (each group is a list of pad indices, the group holding
/// the net's first pad comes first). Copper pours of the net take part in the connection.
pub fn net_groups(b: &Board, n: usize) -> Vec<Vec<usize>> {
    net_conn(b, n).groups
}

/// Connectivity of one net's copper.
pub struct NetConn {
    /// pad groups, main group (holding the net's first pad) first
    pub groups: Vec<Vec<usize>>,
    pub pad_nodes: Vec<usize>,
    pub track_nodes: Vec<usize>,
    pub via_nodes: Vec<usize>,
    /// group index of each node (pads, then tracks, then vias); usize::MAX if it holds no pad
    pub node_group: Vec<usize>,
    /// per board pour: group index of every cell (usize::MAX when empty or another net)
    pub pour_cells: Vec<Vec<usize>>,
}

pub fn net_conn(b: &Board, n: usize) -> NetConn {
    let pads: Vec<usize> = (0..b.pads.len()).filter(|&i| b.pads[i].net == Some(n)).collect();
    let track_nodes: Vec<usize> = (0..b.tracks.len()).filter(|&i| b.tracks[i].net == n).collect();
    let via_nodes: Vec<usize> = (0..b.vias.len()).filter(|&i| b.vias[i].net == n).collect();
    // nodes: pads, tracks, vias, pour components
    let mut geo: Vec<(Geo, bool, bool)> = Vec::new();
    for &i in &pads {
        let p = &b.pads[i];
        geo.push((p.geo(), p.on(TOP), p.on(BOTTOM)));
    }
    for &i in &track_nodes {
        let t = &b.tracks[i];
        geo.push((t.geo(), t.layer == TOP, t.layer == BOTTOM));
    }
    for &i in &via_nodes {
        let v = &b.vias[i];
        geo.push((Geo::circle(v.at, v.d / 2.0), true, true));
    }
    let mut parent: Vec<usize> = (0..geo.len()).collect();
    fn find(p: &mut [usize], x: usize) -> usize {
        let mut x = x;
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    fn union(p: &mut [usize], a: usize, b: usize) {
        let (ra, rb) = (find(p, a), find(p, b));
        if ra != rb {
            p[ra.max(rb)] = ra.min(rb);
        }
    }
    for i in 0..geo.len() {
        let bi = geo[i].0.bbox();
        for j in i + 1..geo.len() {
            let (a, c) = (&geo[i], &geo[j]);
            let bj = c.0.bbox();
            if bi.0 > bj.2 || bj.0 > bi.2 || bi.1 > bj.3 || bj.1 > bi.3 {
                continue;
            }
            if ((a.1 && c.1) || (a.2 && c.2)) && dist(&a.0, &c.0) <= 1e-9 {
                union(&mut parent, i, j);
            }
        }
    }
    // pours: label 4-connected components, then link every item touching a component
    let mut pour_comp: Vec<(usize, Vec<usize>, Vec<usize>)> = Vec::new(); // (pour index, comp per cell, node per comp)
    for (pi, pour) in b.pours.iter().enumerate() {
        if pour.net != n {
            continue;
        }
        let (nx, ny) = (pour.nx, pour.ny);
        let mut comp = vec![usize::MAX; nx * ny];
        let mut node_of: Vec<usize> = Vec::new();
        for s0 in 0..nx * ny {
            if !pour.bits[s0] || comp[s0] != usize::MAX {
                continue;
            }
            let id = node_of.len();
            parent.push(parent.len());
            node_of.push(parent.len() - 1);
            comp[s0] = id;
            let mut st = vec![s0];
            while let Some(i) = st.pop() {
                let (x, y) = (i % nx, i / nx);
                let mut nb = Vec::new();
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
                    if pour.bits[j] && comp[j] == usize::MAX {
                        comp[j] = id;
                        st.push(j);
                    }
                }
            }
        }
        let on = |g: &(Geo, bool, bool)| if pour.layer == TOP { g.1 } else { g.2 };
        for (k, g) in geo.iter().enumerate() {
            if !on(g) {
                continue;
            }
            let bb = g.0.bbox();
            let x0 = ((bb.0 / pour.cell).floor().max(0.0)) as usize;
            let y0 = ((bb.1 / pour.cell).floor().max(0.0)) as usize;
            let x1 = (((bb.2 / pour.cell).ceil()) as usize).min(nx.saturating_sub(1));
            let y1 = (((bb.3 / pour.cell).ceil()) as usize).min(ny.saturating_sub(1));
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let c = comp[y * nx + x];
                    if c == usize::MAX {
                        continue;
                    }
                    // the cell square must overlap the item
                    let sq = Geo::Rect { c: ((x as f64 + 0.5) * pour.cell, (y as f64 + 0.5) * pour.cell), hw: pour.cell / 2.0, hh: pour.cell / 2.0 };
                    if dist(&sq, &g.0) < 0.0 {
                        let node = node_of[c];
                        union(&mut parent, k, node);
                    }
                }
            }
        }
        pour_comp.push((pi, comp, node_of));
    }
    // groups of pads, main group first
    let mut roots: Vec<usize> = Vec::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (k, &i) in pads.iter().enumerate() {
        let r = find(&mut parent, k);
        match roots.iter().position(|&x| x == r) {
            Some(gi) => groups[gi].push(i),
            None => {
                roots.push(r);
                groups.push(vec![i]);
            }
        }
    }
    let group_of = |parent: &mut Vec<usize>, node: usize| -> usize {
        let r = find(parent, node);
        roots.iter().position(|&x| x == r).unwrap_or(usize::MAX)
    };
    let node_group: Vec<usize> = (0..geo.len()).map(|k| group_of(&mut parent, k)).collect();
    let mut pour_cells: Vec<Vec<usize>> = vec![Vec::new(); b.pours.len()];
    for (pi, comp, node_of) in pour_comp {
        let gmap: Vec<usize> = node_of.iter().map(|&nd| group_of(&mut parent, nd)).collect();
        pour_cells[pi] = comp.iter().map(|&c| if c == usize::MAX { usize::MAX } else { gmap[c] }).collect();
    }
    NetConn { groups, pad_nodes: pads, track_nodes, via_nodes, node_group, pour_cells }
}

/// Short summary line for the CLI.
pub fn summary(issues: &[Issue]) -> String {
    let e = issues.iter().filter(|i| i.error).count();
    let w = issues.len() - e;
    format!("DRC: {} errors, {} warnings", e, w)
}
