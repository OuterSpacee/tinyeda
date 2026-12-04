//! Elaboration: evaluates parameters, instantiates parts and modules, resolves connections into nets.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::diag::{Diag, Span};
use crate::library::{self, pins_for, type_info, PinKind, TypeInfo, ValueKind};
use crate::model::*;
use crate::parser::{parse, Arg, Expr, Item, PlaceKind, Stmt};
use crate::pkg::Pkg;
use crate::units::{e_series, fmt_si, parse_value, Unit};

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Num { v: f64, unit: Option<Unit>, raw: Option<String> },
    Text(String),
    Tuple(Vec<Val>),
}

impl Val {
    pub fn num(&self) -> Option<f64> {
        match self {
            Val::Num { v, .. } => Some(*v),
            _ => None,
        }
    }
    /// The raw text of this value as written (for package names like 0805 or shapes like 1x4).
    pub fn raw(&self) -> String {
        match self {
            Val::Num { raw: Some(r), .. } => r.clone(),
            Val::Num { v, unit, .. } => fmt_si(*v, unit.map(|u| u.symbol()).unwrap_or("")),
            Val::Text(s) => s.clone(),
            Val::Tuple(t) => t.iter().map(|v| v.raw()).collect::<Vec<_>>().join(" "),
        }
    }
}

#[derive(Clone)]
struct ModuleDef {
    params: Vec<(String, Option<Expr>, Span)>,
    body: Vec<Stmt>,
}

#[derive(Clone)]
struct DefType {
    base: String,
    args: Vec<Arg>,
}

/// A node in the connection graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Node {
    Net(usize),
    Pin(usize, usize),
}

struct Scope {
    prefix: String,
    vars: HashMap<String, Val>,
    ports: HashMap<String, Node>,
    depth: usize,
}

struct Elab {
    parts: Vec<Part>,
    part_by_ref: HashMap<String, usize>,
    net_names: Vec<String>,
    net_by_name: HashMap<String, usize>,
    net_span: Vec<Span>,
    globals: HashSet<String>,
    modules: HashMap<String, ModuleDef>,
    defs: HashMap<String, DefType>,
    unions: Vec<(Node, Node, Span)>,
    pin_spans: HashMap<(usize, usize), Span>,
    nc: Vec<(usize, usize, Span)>,
    net_props: Vec<(String, Vec<Arg>, Span, Scope2)>,
    places: Vec<(Item, PlaceKind, Span, Scope2)>,
    probes: Vec<(Item, bool, Span, Scope2)>,
    diags: Vec<Diag>,
    title: String,
    board: Option<BoardSpec>,
    rules: Rules,
    pour: PourSpec,
    sims: Vec<SimCmd>,
    inst_count: usize,
}

/// A snapshot of the scope needed to resolve deferred items (prefix and variables).
#[derive(Clone)]
struct Scope2 {
    prefix: String,
    vars: HashMap<String, Val>,
    ports: HashMap<String, Node>,
}

pub fn elaborate(src: &str) -> Result<Design, Vec<Diag>> {
    let stmts = parse(src).map_err(|e| vec![e])?;
    let mut e = Elab {
        parts: Vec::new(),
        part_by_ref: HashMap::new(),
        net_names: Vec::new(),
        net_by_name: HashMap::new(),
        net_span: Vec::new(),
        globals: HashSet::new(),
        modules: HashMap::new(),
        defs: HashMap::new(),
        unions: Vec::new(),
        pin_spans: HashMap::new(),
        nc: Vec::new(),
        net_props: Vec::new(),
        places: Vec::new(),
        probes: Vec::new(),
        diags: Vec::new(),
        title: String::new(),
        board: None,
        rules: Rules::default(),
        pour: PourSpec { net: None, top: true, bottom: true, explicit: false },
        sims: Vec::new(),
        inst_count: 0,
    };
    // hoist modules, defs and global net declarations
    for s in &stmts {
        match s {
            Stmt::Module { name, params, body, span } => {
                if e.modules.contains_key(name) || type_info(name).is_some() {
                    e.diags.push(Diag::error("E100", *span, format!("module '{}' is defined twice or shadows a built-in part", name), "rename the module"));
                }
                e.modules.insert(name.clone(), ModuleDef { params: params.clone(), body: body.clone() });
            }
            Stmt::Def { name, ty, args, span } => {
                if type_info(name).is_some() || e.defs.contains_key(name) {
                    e.diags.push(Diag::error("E101", *span, format!("type '{}' already exists", name), "pick another name for the def"));
                }
                e.defs.insert(name.clone(), DefType { base: ty.clone(), args: args.clone() });
            }
            Stmt::Net { names, .. } => {
                for it in names {
                    for n in expand_names(&it.name, it.range) {
                        e.globals.insert(n);
                    }
                }
            }
            _ => {}
        }
    }
    let mut scope = Scope { prefix: String::new(), vars: HashMap::new(), ports: HashMap::new(), depth: 0 };
    scope.vars.insert("pi".into(), Val::Num { v: std::f64::consts::PI, unit: None, raw: None });
    e.run(&stmts, &mut scope);
    e.finish()
}

fn expand_names(base: &str, range: Option<(i64, i64)>) -> Vec<String> {
    match range {
        None => vec![base.to_string()],
        Some((a, b)) => {
            let step = if b >= a { 1 } else { -1 };
            let mut v = Vec::new();
            let mut i = a;
            loop {
                v.push(format!("{}{}", base, i));
                if i == b {
                    break;
                }
                i += step;
            }
            v
        }
    }
}

impl Elab {
    fn snapshot(&self, s: &Scope) -> Scope2 {
        Scope2 { prefix: s.prefix.clone(), vars: s.vars.clone(), ports: s.ports.clone() }
    }

    fn run(&mut self, stmts: &[Stmt], scope: &mut Scope) {
        for s in stmts {
            self.stmt(s, scope);
        }
    }

    fn eval(&mut self, e: &Expr, vars: &HashMap<String, Val>) -> Result<Val, Diag> {
        Ok(match e {
            Expr::Num { v: Some(v), unit, raw, .. } => Val::Num { v: *v, unit: *unit, raw: Some(raw.clone()) },
            Expr::Num { v: None, raw, .. } => Val::Text(raw.clone()),
            Expr::Str { s, .. } => Val::Text(s.clone()),
            Expr::Word { name, .. } => vars.get(name).cloned().unwrap_or_else(|| Val::Text(name.clone())),
            Expr::Tuple { items, .. } => {
                let mut v = Vec::new();
                for i in items {
                    v.push(self.eval(i, vars)?);
                }
                Val::Tuple(v)
            }
            Expr::Neg(x) => {
                let v = self.num(x, vars)?;
                Val::Num { v: -v, unit: None, raw: None }
            }
            Expr::Bin { op, a, b, span } => {
                let x = self.num(a, vars)?;
                let y = self.num(b, vars)?;
                let r = match op {
                    '+' => x + y,
                    '-' => x - y,
                    '*' => x * y,
                    '/' => {
                        if y == 0.0 {
                            return Err(Diag::error("E110", *span, "division by zero", "check the parameter values"));
                        }
                        x / y
                    }
                    _ => x.powf(y),
                };
                if !r.is_finite() {
                    return Err(Diag::error("E111", *span, "the expression is not a finite number", "check the parameter values"));
                }
                Val::Num { v: r, unit: None, raw: None }
            }
            Expr::Call { f, args, span } => {
                let mut xs = Vec::new();
                for a in args {
                    xs.push(self.num(a, vars)?);
                }
                let need = |n: usize| -> Result<(), Diag> {
                    if xs.len() != n {
                        Err(Diag::error("E112", *span, format!("{}() takes {} argument(s)", f, n), ""))
                    } else {
                        Ok(())
                    }
                };
                let r = match f.as_str() {
                    "sqrt" => {
                        need(1)?;
                        xs[0].sqrt()
                    }
                    "ln" => {
                        need(1)?;
                        xs[0].ln()
                    }
                    "log" | "log10" => {
                        need(1)?;
                        xs[0].log10()
                    }
                    "exp" => {
                        need(1)?;
                        xs[0].exp()
                    }
                    "abs" => {
                        need(1)?;
                        xs[0].abs()
                    }
                    "round" => {
                        need(1)?;
                        xs[0].round()
                    }
                    "floor" => {
                        need(1)?;
                        xs[0].floor()
                    }
                    "ceil" => {
                        need(1)?;
                        xs[0].ceil()
                    }
                    "min" if !xs.is_empty() => xs.iter().cloned().fold(f64::INFINITY, f64::min),
                    "max" if !xs.is_empty() => xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
                    "e12" | "e24" | "e96" => {
                        need(1)?;
                        e_series(xs[0], f[1..].parse().unwrap_or(96))
                    }
                    _ => {
                        return Err(Diag::error(
                            "E113",
                            *span,
                            format!("unknown function '{}'", f),
                            "available: sqrt ln log exp abs round floor ceil min max e12 e24 e96",
                        ))
                    }
                };
                if !r.is_finite() {
                    return Err(Diag::error("E111", *span, "the expression is not a finite number", "check the arguments"));
                }
                Val::Num { v: r, unit: None, raw: None }
            }
        })
    }

    fn num(&mut self, e: &Expr, vars: &HashMap<String, Val>) -> Result<f64, Diag> {
        let v = self.eval(e, vars)?;
        match v {
            Val::Num { v, .. } => Ok(v),
            Val::Text(t) => Err(Diag::error(
                "E114",
                e.span(),
                format!("'{}' is not a number or a known parameter", t),
                "define it first with `let name = value`, or write a value like 10k",
            )),
            Val::Tuple(_) => Err(Diag::error("E114", e.span(), "expected a number, found a tuple", "")),
        }
    }

    fn stmt(&mut self, s: &Stmt, scope: &mut Scope) {
        let top = scope.depth == 0;
        match s {
            Stmt::Module { .. } | Stmt::Def { .. } => {
                if !top {
                    self.diags.push(Diag::error("E102", stmt_span(s), "modules and defs must be at the top level", "move it out of the module body"));
                }
            }
            Stmt::Title { text, .. } => self.title = text.clone(),
            Stmt::Let { name, val, span } => match self.eval(val, &scope.vars) {
                Ok(v) => {
                    if v.num().is_none() {
                        if let Val::Text(t) = &v {
                            if let Expr::Word { .. } = val {
                                self.diags.push(Diag::error(
                                    "E115",
                                    *span,
                                    format!("'{}' is not a known parameter", t),
                                    "parameters hold numbers: let r = 10k",
                                ));
                                return;
                            }
                        }
                    }
                    scope.vars.insert(name.clone(), v);
                }
                Err(d) => self.diags.push(d),
            },
            Stmt::Board { args, span } => {
                if !top {
                    self.diags.push(Diag::error("E102", *span, "board must be at the top level", ""));
                    return;
                }
                self.board_stmt(args, *span, &scope.vars.clone());
            }
            Stmt::Rules { args, span } => self.rules_stmt(args, *span, &scope.vars.clone()),
            Stmt::Pour { args, span } => self.pour_stmt(args, *span),
            Stmt::Sim { kind, args, span } => self.sim_stmt(kind, args, *span, &scope.vars.clone()),
            Stmt::Net { names, args, span } => {
                let snap = self.snapshot(scope);
                for it in names {
                    for n in expand_names(&it.name, it.range) {
                        // make sure the net exists so properties attach even if unused
                        let full = self.net_full_name(&n, scope);
                        if let Some(node) = scope.ports.get(&n) {
                            let _ = node;
                        } else {
                            self.net_id(&full, it.span);
                        }
                        self.net_props.push((full, args.clone(), *span, snap.clone()));
                    }
                }
            }
            Stmt::Inst { target, ty, args, span } => self.inst(target, ty, args, *span, scope),
            Stmt::Chain { groups, span } => self.chain(groups, *span, scope),
            Stmt::Nc { items, span } => {
                for it in items {
                    match self.resolve(it, scope) {
                        Ok(eps) => {
                            for ep in eps {
                                match ep {
                                    Ep::Pin(p, n) => self.nc.push((p, n, *span)),
                                    _ => self.diags.push(Diag::error(
                                        "E120",
                                        it.span,
                                        format!("nc needs pins like U1.5, '{}' is not a pin", it.name),
                                        "write nc U1.5, U1.6",
                                    )),
                                }
                            }
                        }
                        Err(d) => self.diags.push(d),
                    }
                }
            }
            Stmt::Place { target, kind, span } => {
                let snap = self.snapshot(scope);
                let mut t = target.clone();
                t.name = self.scoped_part_name(&t.name, scope);
                let kind = match kind {
                    PlaceKind::Rel { rel, other, gap } => {
                        let mut o = other.clone();
                        o.name = self.scoped_part_name(&o.name, scope);
                        PlaceKind::Rel { rel: rel.clone(), other: o, gap: gap.clone() }
                    }
                    k => k.clone(),
                };
                self.places.push((t, kind, *span, snap));
            }
            Stmt::Probe { items, span } => {
                let snap = self.snapshot(scope);
                for (it, cur) in items {
                    let mut it = it.clone();
                    if *cur {
                        it.name = self.scoped_part_name(&it.name, scope);
                    }
                    self.probes.push((it, *cur, *span, snap.clone()));
                }
            }
        }
    }

    fn scoped_part_name(&self, name: &str, scope: &Scope) -> String {
        let local = format!("{}{}", scope.prefix, name);
        if self.part_by_ref.contains_key(&local) {
            local
        } else {
            name.to_string()
        }
    }

    fn net_full_name(&self, name: &str, scope: &Scope) -> String {
        if scope.prefix.is_empty() || self.globals.contains(name) || is_ground_name(name) {
            name.to_string()
        } else {
            format!("{}{}", scope.prefix, name)
        }
    }

    fn net_id(&mut self, full: &str, span: Span) -> usize {
        if let Some(&i) = self.net_by_name.get(full) {
            return i;
        }
        let i = self.net_names.len();
        self.net_names.push(full.to_string());
        self.net_by_name.insert(full.to_string(), i);
        self.net_span.push(span);
        i
    }

    fn board_stmt(&mut self, args: &[Arg], span: Span, vars: &HashMap<String, Val>) {
        let mut b = BoardSpec { w: 0.0, h: 0.0, auto: false, corner: 0.0, span };
        let mut positional = Vec::new();
        for a in args {
            let v = match self.eval(&a.val, vars) {
                Ok(v) => v,
                Err(d) => {
                    self.diags.push(d);
                    return;
                }
            };
            match a.key.as_deref() {
                None => positional.push(v),
                Some("w") | Some("width") => b.w = v.num().unwrap_or(0.0),
                Some("h") | Some("height") => b.h = v.num().unwrap_or(0.0),
                Some("corner") => b.corner = v.num().unwrap_or(0.0),
                Some(k) => self.diags.push(Diag::error("E130", span, format!("unknown board option '{}'", k), "board 50x30 corner=1")),
            }
        }
        if let Some(first) = positional.first() {
            let raw = first.raw();
            if raw == "auto" {
                b.auto = true;
            } else if let Some((w, h)) = raw.split_once(['x', 'X']) {
                let w = parse_value(w.trim_end_matches("mm")).map(|x| x.0);
                let h = parse_value(h.trim_end_matches("mm")).map(|x| x.0);
                match (w, h) {
                    (Some(w), Some(h)) => {
                        b.w = w;
                        b.h = h;
                    }
                    _ => self.diags.push(Diag::error("E131", span, format!("cannot read board size '{}'", raw), "board 50x30 (millimetres) or board auto")),
                }
            } else if let (Some(w), Some(h)) = (first.num(), positional.get(1).and_then(|v| v.num())) {
                b.w = w;
                b.h = h;
            } else {
                self.diags.push(Diag::error("E131", span, format!("cannot read board size '{}'", raw), "board 50x30 (millimetres) or board auto"));
            }
        } else if b.w == 0.0 {
            b.auto = true;
        }
        if !b.auto && (b.w < 5.0 || b.h < 5.0 || b.w > 500.0 || b.h > 500.0) {
            self.diags.push(Diag::error("E132", span, format!("board size {}x{} mm is out of range", b.w, b.h), "use 5 to 500 mm per side"));
            return;
        }
        if b.corner < 0.0 || (!b.auto && b.corner * 2.0 > b.w.min(b.h)) {
            self.diags.push(Diag::error("E133", span, "corner radius too large", "use a corner radius below half the board's short side"));
            b.corner = 0.0;
        }
        self.board = Some(b);
    }

    fn rules_stmt(&mut self, args: &[Arg], span: Span, vars: &HashMap<String, Val>) {
        for a in args {
            let key = match &a.key {
                Some(k) => k.clone(),
                None => {
                    self.diags.push(Diag::error("E134", span, "rules need key=value pairs", "rules track=0.25 clearance=0.2"));
                    continue;
                }
            };
            let v = match self.num(&a.val, vars) {
                Ok(v) => v,
                Err(d) => {
                    self.diags.push(d);
                    continue;
                }
            };
            let (slot, lo, hi): (&mut f64, f64, f64) = match key.as_str() {
                "track" => (&mut self.rules.track, 0.1, 5.0),
                "clearance" => (&mut self.rules.clearance, 0.1, 5.0),
                "via" => (&mut self.rules.via_d, 0.4, 3.0),
                "drill" => (&mut self.rules.via_drill, 0.2, 2.0),
                "edge" => (&mut self.rules.edge, 0.1, 5.0),
                "min_drill" => (&mut self.rules.min_drill, 0.1, 2.0),
                "annular" => (&mut self.rules.min_annular, 0.05, 1.0),
                "hole_clearance" => (&mut self.rules.hole_clearance, 0.1, 2.0),
                "min_track" => (&mut self.rules.min_track, 0.08, 2.0),
                "pour_clearance" => (&mut self.rules.pour_clearance, 0.1, 3.0),
                "grid" => (&mut self.rules.grid, 0.025, 0.5),
                _ => {
                    self.diags.push(Diag::error(
                        "E135",
                        span,
                        format!("unknown rule '{}'", key),
                        "rules: track clearance via drill edge min_drill annular hole_clearance min_track pour_clearance grid",
                    ));
                    continue;
                }
            };
            if v < lo || v > hi {
                self.diags.push(Diag::error("E136", span, format!("rule {}={} is out of range", key, v), format!("use {} to {} mm", lo, hi)));
                continue;
            }
            *slot = v;
        }
        if self.rules.via_drill + 2.0 * self.rules.min_annular > self.rules.via_d + 1e-9 {
            self.diags.push(Diag::error(
                "E137",
                span,
                format!("via {} mm with drill {} mm leaves an annular ring below {} mm", self.rules.via_d, self.rules.via_drill, self.rules.min_annular),
                "make the via larger or the drill smaller",
            ));
        }
        if self.rules.track < self.rules.min_track {
            self.diags.push(Diag::error("E138", span, "track width is below min_track", "raise track or lower min_track"));
        }
    }

    fn pour_stmt(&mut self, args: &[Arg], span: Span) {
        self.pour.explicit = true;
        for a in args {
            let raw = match &a.val {
                Expr::Word { name, .. } => name.clone(),
                Expr::Str { s, .. } => s.clone(),
                _ => String::new(),
            };
            match a.key.as_deref() {
                None if raw == "none" => self.pour.net = None,
                None if !raw.is_empty() => self.pour.net = Some(raw),
                Some("layers") => match raw.as_str() {
                    "top" => {
                        self.pour.top = true;
                        self.pour.bottom = false
                    }
                    "bottom" => {
                        self.pour.top = false;
                        self.pour.bottom = true
                    }
                    "both" => {
                        self.pour.top = true;
                        self.pour.bottom = true
                    }
                    _ => self.diags.push(Diag::error("E140", span, "pour layers must be top, bottom or both", "pour GND layers=bottom")),
                },
                _ => self.diags.push(Diag::error("E141", span, "cannot read the pour statement", "pour GND | pour GND layers=bottom | pour none")),
            }
        }
    }

    fn sim_stmt(&mut self, kind: &str, args: &[Arg], span: Span, vars: &HashMap<String, Val>) {
        match kind {
            "op" => self.sims.push(SimCmd { kind: SimKind::Op, span }),
            "tran" => {
                let mut stop = None;
                let mut step = None;
                let mut ic_zero = false;
                for a in args {
                    let v = match self.num(&a.val, vars) {
                        Ok(v) => v,
                        Err(d) => {
                            self.diags.push(d);
                            return;
                        }
                    };
                    match a.key.as_deref() {
                        None | Some("stop") => stop = Some(v),
                        Some("step") => step = Some(v),
                        Some("ic") => ic_zero = v == 0.0,
                        Some(k) => {
                            self.diags.push(Diag::error("E150", span, format!("unknown tran option '{}'", k), "sim tran 10m step=10u ic=0"));
                            return;
                        }
                    }
                }
                let stop = match stop {
                    Some(s) if s > 0.0 && s.is_finite() => s,
                    _ => {
                        self.diags.push(Diag::error("E151", span, "tran needs a positive stop time", "sim tran 10m"));
                        return;
                    }
                };
                let step = step.unwrap_or(stop / 1000.0);
                if step <= 0.0 || step > stop || stop / step > 2.0e6 {
                    self.diags.push(Diag::error(
                        "E152",
                        span,
                        "tran step must be positive, at most the stop time, and give at most 2,000,000 points",
                        "sim tran 10m step=10u",
                    ));
                    return;
                }
                self.sims.push(SimCmd { kind: SimKind::Tran { stop, step, ic_zero }, span });
            }
            "ac" => {
                let (mut start, mut stop, mut points) = (None, None, 20.0);
                for a in args {
                    let v = match self.num(&a.val, vars) {
                        Ok(v) => v,
                        Err(d) => {
                            self.diags.push(d);
                            return;
                        }
                    };
                    match a.key.as_deref() {
                        Some("start") => start = Some(v),
                        Some("stop") => stop = Some(v),
                        None if start.is_none() => start = Some(v),
                        None => stop = Some(v),
                        Some("points") => points = v,
                        Some(k) => {
                            self.diags.push(Diag::error("E154", span, format!("unknown ac option '{}'", k), "sim ac 10 100k points=20"));
                            return;
                        }
                    }
                }
                match (start, stop) {
                    (Some(a), Some(b)) if a > 0.0 && b > a && b.is_finite() && (1.0..=1000.0).contains(&points) && (b / a).log10() * points <= 10_000.0 => {
                        self.sims.push(SimCmd { kind: SimKind::Ac { start: a, stop: b, points: points.round() as usize }, span })
                    }
                    _ => self.diags.push(Diag::error(
                        "E155",
                        span,
                        "ac needs a start and a higher stop frequency above 0 Hz, 1 to 1000 points per decade, at most 10,000 points",
                        "sim ac 10 100k points=20",
                    )),
                }
            }
            _ => self.diags.push(Diag::error("E153", span, format!("unknown analysis '{}'", kind), "sim op | sim tran 10m step=10u | sim ac 10 100k")),
        }
    }

    fn inst(&mut self, target: &Item, ty: &str, args: &[Arg], span: Span, scope: &mut Scope) {
        if target.pin.is_some() {
            self.diags.push(Diag::error("E160", span, "a part reference cannot contain a pin", "write U1 = NE555(...)"));
            return;
        }
        if let Some(m) = self.modules.get(ty).cloned() {
            if target.range.is_some() {
                self.diags.push(Diag::error("E161", span, "module arrays are not supported", "instantiate modules one by one"));
                return;
            }
            self.module_inst(&target.name, ty, &m, args, span, scope);
            return;
        }
        // resolve def chain
        let mut all_args: Vec<Arg> = Vec::new();
        let mut base = ty.to_string();
        let mut seen = 0;
        while let Some(d) = self.defs.get(&base) {
            let mut a = d.args.clone();
            a.extend(all_args);
            all_args = a;
            base = d.base.clone();
            seen += 1;
            if seen > 16 {
                self.diags.push(Diag::error("E162", span, "def chain is recursive", ""));
                return;
            }
        }
        all_args.extend(args.iter().cloned());
        let ti = match type_info(&base) {
            Some(t) => t,
            None => {
                let mut names: Vec<&str> = library::TYPES.iter().map(|t| t.name).collect();
                let mods: Vec<String> = self.modules.keys().cloned().collect();
                names.extend(mods.iter().map(|s| s.as_str()));
                let lower = ty.to_ascii_lowercase();
                let by_desc: Vec<&str> = library::TYPES.iter().filter(|t| t.desc.starts_with(&lower)).map(|t| t.name).collect();
                let hint = if by_desc.is_empty() { suggest(ty, &names) } else { format!("did you mean {}?", by_desc.join(" or ")) };
                self.diags.push(Diag::error(
                    "E163",
                    span,
                    format!("unknown part type or module '{}'", ty),
                    format!("use a built-in type ({}) or define it with def/module", hint),
                ));
                return;
            }
        };
        let refs = expand_names(&target.name, target.range);
        for r in refs {
            let full = format!("{}{}", scope.prefix, r);
            if self.part_by_ref.contains_key(&full) {
                self.diags.push(Diag::error("E164", span, format!("reference '{}' is used twice", full), "every part needs a unique reference like R1, R2"));
                continue;
            }
            if self.net_by_name.contains_key(&full) {
                self.diags.push(Diag::error(
                    "E165",
                    span,
                    format!("'{}' is already a net name: it was used in a connection before this declaration", full),
                    format!("declare parts before the lines that connect them (move this line up), or rename the net {}", full),
                ));
                continue;
            }
            match self.build_part(&full, ti, ty, &all_args, span, &scope.vars) {
                Ok(p) => {
                    self.part_by_ref.insert(full, self.parts.len());
                    self.parts.push(p);
                }
                Err(d) => {
                    self.diags.push(d);
                    return;
                }
            }
        }
    }

    fn build_part(
        &mut self,
        refdes: &str,
        ti: &'static TypeInfo,
        type_name: &str,
        args: &[Arg],
        span: Span,
        vars: &HashMap<String, Val>,
    ) -> Result<Part, Diag> {
        let mut value: Option<f64> = None;
        let mut value_text = String::new();
        let mut pkg: Option<Pkg> = None;
        let mut table: Option<String> = None;
        let mut params: BTreeMap<String, String> = BTreeMap::new();
        let numeric = !matches!(ti.value, ValueKind::Text | ValueKind::None);
        for a in args {
            let v = self.eval(&a.val, vars)?;
            match a.key.as_deref() {
                Some("pkg") | Some("package") => {
                    let raw = v.raw();
                    pkg = Some(Pkg::parse(&raw).ok_or_else(|| pkg_err(span, &raw, ti))?);
                }
                Some("value") | Some("val") => self.set_value(ti, &v, &mut value, &mut value_text, span)?,
                Some("pins") => table = Some(v.raw()),
                Some(k) => {
                    params.insert(k.to_string(), v.raw());
                }
                None => {
                    let raw = v.raw();
                    let as_pkg = shape_pkg(ti, &raw).or_else(|| Pkg::parse(&raw));
                    let value_unset = value.is_none() && value_text.is_empty();
                    if numeric && value_unset {
                        self.set_value(ti, &v, &mut value, &mut value_text, span)?;
                    } else if let Some(p) = as_pkg {
                        if pkg.is_some() {
                            return Err(Diag::error("E170", span, format!("{}: package given twice", refdes), "give one package"));
                        }
                        pkg = Some(p);
                    } else if value_unset && ti.value != ValueKind::None {
                        self.set_value(ti, &v, &mut value, &mut value_text, span)?;
                    } else {
                        return Err(Diag::error(
                            "E171",
                            span,
                            format!("{}: cannot use '{}' here ({} takes {})", refdes, raw, ti.name, describe_args(ti)),
                            format!("known packages for {}: {}", ti.name, ti.pkgs),
                        ));
                    }
                }
            }
        }
        // defaults
        if ti.name == "LED" && value_text.is_empty() {
            value_text = "red".into();
        }
        let pkg = match pkg {
            Some(p) => p,
            None => {
                if ti.default_pkg.is_empty() {
                    return Err(Diag::error("E172", span, format!("{}: {} needs a package", refdes, ti.name), "IC(SOIC-8, pins=\"VCC GND ...\")"));
                }
                Pkg::parse(ti.default_pkg).expect("default package")
            }
        };
        if !library::pkg_allowed(ti, &pkg) {
            return Err(Diag::error(
                "E173",
                span,
                format!("{}: package {} does not fit a {}", refdes, pkg.name(), ti.name),
                format!("use one of: {}", ti.pkgs),
            ));
        }
        let pins = pins_for(ti, &pkg, table.as_deref())
            .map_err(|m| Diag::error("E174", span, format!("{}: {}", refdes, m), "fix the pin table: one NAME[/type] per pad, in pad order"))?;
        if ti.name == "Header" || ti.name == "Terminal" {
            value_text = match &pkg {
                Pkg::Header { rows, cols } => format!("{}x{}", rows, cols),
                Pkg::Terminal { n } => format!("{}-pin", n),
                _ => value_text,
            };
        }
        if ti.name == "Hole" {
            value_text = pkg.name().trim_start_matches("MH-").to_string();
        }
        if ti.name == "D" {
            if let Some(z) = params.get("zener") {
                if parse_value(z).is_none() {
                    return Err(Diag::error("E175", span, format!("{}: zener voltage '{}' is not a number", refdes, z), "D(zener=5.1)"));
                }
            }
        }
        if ti.name == "V" && value.is_none() && !params.contains_key("pulse") && !params.contains_key("sin") {
            value = Some(0.0);
        }
        Ok(Part {
            refdes: refdes.to_string(),
            ty: ti,
            type_name: type_name.to_string(),
            value,
            value_text,
            pkg,
            pins,
            params: params.into_iter().collect(),
            span,
        })
    }

    fn set_value(&mut self, ti: &TypeInfo, v: &Val, value: &mut Option<f64>, text: &mut String, span: Span) -> Result<(), Diag> {
        match ti.value {
            ValueKind::Text | ValueKind::None => {
                *text = v.raw();
                if let Some(n) = v.num() {
                    *value = Some(n);
                }
            }
            _ => {
                let n = match v {
                    Val::Num { v, unit, .. } => {
                        if let Some(u) = unit {
                            let ok = matches!(
                                (ti.value, u),
                                (ValueKind::Ohm, Unit::Ohm)
                                    | (ValueKind::Farad, Unit::Farad)
                                    | (ValueKind::Henry, Unit::Henry)
                                    | (ValueKind::Volt, Unit::Volt)
                                    | (ValueKind::Hertz, Unit::Hertz)
                            );
                            if !ok {
                                return Err(Diag::error(
                                    "E176",
                                    span,
                                    format!("{} expects a value in {}, got '{}'", ti.name, unit_name(ti.value), v),
                                    format!("write it like {}", example_value(ti.value)),
                                ));
                            }
                        }
                        *v
                    }
                    other => {
                        return Err(Diag::error(
                            "E177",
                            span,
                            format!("{} value '{}' is not a number", ti.name, other.raw()),
                            format!("write it like {}", example_value(ti.value)),
                        ))
                    }
                };
                *value = Some(n);
                *text = fmt_si(n, value_suffix(ti.value));
            }
        }
        Ok(())
    }

    fn module_inst(&mut self, name: &str, ty: &str, m: &ModuleDef, args: &[Arg], span: Span, scope: &mut Scope) {
        if scope.depth > 16 {
            self.diags.push(Diag::error("E180", span, "modules nest too deeply (recursive?)", ""));
            return;
        }
        self.inst_count += 1;
        let prefix = format!("{}{}_", scope.prefix, name);
        let mut sub = Scope { prefix, vars: HashMap::new(), ports: HashMap::new(), depth: scope.depth + 1 };
        sub.vars.insert("pi".into(), Val::Num { v: std::f64::consts::PI, unit: None, raw: None });
        let ports: Vec<&(String, Option<Expr>, Span)> = m.params.iter().filter(|p| p.1.is_none()).collect();
        let params: Vec<&(String, Option<Expr>, Span)> = m.params.iter().filter(|p| p.1.is_some()).collect();
        let mut bound: HashMap<String, &Expr> = HashMap::new();
        let mut pos = 0;
        let order: Vec<&String> = ports.iter().map(|p| &p.0).chain(params.iter().map(|p| &p.0)).collect();
        for a in args {
            match &a.key {
                Some(k) => {
                    if !m.params.iter().any(|p| &p.0 == k) {
                        self.diags.push(Diag::error(
                            "E181",
                            span,
                            format!("module {} has no port or parameter '{}'", ty, k),
                            format!("it takes: {}", order.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
                        ));
                        return;
                    }
                    bound.insert(k.clone(), &a.val);
                }
                None => {
                    if pos >= order.len() {
                        self.diags.push(Diag::error(
                            "E182",
                            span,
                            format!("too many arguments for module {}", ty),
                            format!("it takes: {}", order.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
                        ));
                        return;
                    }
                    bound.insert(order[pos].clone(), &a.val);
                    pos += 1;
                }
            }
        }
        for (pname, _, _) in ports.iter().map(|p| (*p).clone()) {
            let e = match bound.get(&pname) {
                Some(e) => *e,
                None => {
                    self.diags.push(Diag::error(
                        "E183",
                        span,
                        format!("module {}: port '{}' is not connected", ty, pname),
                        format!("pass a net for {}", pname),
                    ));
                    return;
                }
            };
            let word = match e {
                Expr::Word { name, .. } => name.clone(),
                _ => {
                    self.diags.push(Diag::error("E184", e.span(), format!("port '{}' needs a net or pin name", pname), "X1 = Mod(VCC, U1.OUT)"));
                    return;
                }
            };
            let (n, pin) = match word.split_once('.') {
                Some((a, b)) => (a.to_string(), Some(b.to_string())),
                None => (word.clone(), None),
            };
            let it = Item { name: n, range: None, pin, pin_range: None, span: e.span() };
            match self.resolve(&it, scope) {
                Ok(eps) if eps.len() == 1 => {
                    let node = match eps[0] {
                        Ep::Net(n) => Node::Net(n),
                        Ep::Pin(a, b) => Node::Pin(a, b),
                        Ep::Two(..) => {
                            self.diags.push(Diag::error(
                                "E185",
                                e.span(),
                                format!("port '{}' must be a net or a pin, not a part", pname),
                                "name a pin: U1.OUT",
                            ));
                            return;
                        }
                    };
                    sub.ports.insert(pname.clone(), node);
                }
                Ok(_) => {
                    self.diags.push(Diag::error("E185", e.span(), format!("port '{}' must be one net", pname), ""));
                    return;
                }
                Err(d) => {
                    self.diags.push(d);
                    return;
                }
            }
        }
        for (pname, def, _) in params {
            let e = bound.get(pname).copied().or(def.as_ref());
            if let Some(e) = e {
                match self.eval(e, &scope.vars) {
                    Ok(v) => {
                        sub.vars.insert(pname.clone(), v);
                    }
                    Err(d) => {
                        self.diags.push(d);
                        return;
                    }
                }
            }
        }
        let body = m.body.clone();
        self.run(&body, &mut sub);
    }

    fn resolve(&mut self, it: &Item, scope: &Scope) -> Result<Vec<Ep>, Diag> {
        if it.range.is_some() && it.pin_range.is_some() {
            return Err(Diag::error("E190", it.span, "use a range on the part or on the pin, not both", "R[1..4].1 or U1.D[0..3]"));
        }
        // ports
        if it.range.is_none() {
            if let Some(&node) = scope.ports.get(&it.name) {
                if it.pin.is_some() {
                    return Err(Diag::error("E191", it.span, format!("port '{}' is a net; it has no pins", it.name), ""));
                }
                return Ok(vec![match node {
                    Node::Net(n) => Ep::Net(n),
                    Node::Pin(a, b) => Ep::Pin(a, b),
                }]);
            }
        }
        let names = expand_names(&it.name, it.range);
        let mut out = Vec::new();
        for n in names {
            let local = format!("{}{}", scope.prefix, n);
            let part = self.part_by_ref.get(&local).copied().or_else(|| if scope.prefix.is_empty() { None } else { self.part_by_ref.get(&n).copied() });
            match (part, &it.pin) {
                (Some(pi), Some(pin)) => {
                    let pins: Vec<String> = match it.pin_range {
                        Some(r) => expand_names(pin, Some(r)),
                        None => vec![pin.clone()],
                    };
                    for pn in pins {
                        let p = &self.parts[pi];
                        match p.pin_index(&pn) {
                            Some(k) => out.push(Ep::Pin(pi, k)),
                            None => {
                                let names: Vec<String> = p.pins.iter().map(|x| x.name.clone()).collect();
                                return Err(Diag::error(
                                    "E192",
                                    it.span,
                                    format!("{} ({}) has no pin '{}'", p.refdes, p.type_name, pn),
                                    format!("pins: {}", names.join(" ")),
                                ));
                            }
                        }
                    }
                }
                (Some(pi), None) => {
                    let p = &self.parts[pi];
                    match p.ty.chain {
                        Some((l, r)) if p.pins.len() >= 2 => {
                            let li = p.pin_index(l).unwrap();
                            let ri = p.pin_index(r).unwrap();
                            out.push(Ep::Two(pi, li, ri));
                        }
                        _ => {
                            let names: Vec<String> = p.pins.iter().map(|x| x.name.clone()).collect();
                            return Err(Diag::error(
                                "E193",
                                it.span,
                                format!("{} has {} pins; name the pin to connect", p.refdes, p.pins.len()),
                                format!("write {}.PIN, pins: {}", p.refdes, names.join(" ")),
                            ));
                        }
                    }
                }
                (None, Some(_)) => {
                    return Err(Diag::error("E194", it.span, format!("unknown part '{}'", n), "declare the part before connecting its pins, e.g. U1 = NE555()"))
                }
                (None, None) => {
                    if type_info(&n).is_some() && !is_power_name(&n) && !is_ground_name(&n) && n.len() <= 2 {
                        // e.g. "R" alone is probably a typo for a part reference
                    }
                    let full = self.net_full_name(&n, scope);
                    let id = self.net_id(&full, it.span);
                    out.push(Ep::Net(id));
                }
            }
        }
        Ok(out)
    }

    fn chain(&mut self, groups: &[(Vec<Item>, bool)], span: Span, scope: &mut Scope) {
        // Each position: (is_vector, endpoints)
        let mut positions: Vec<(bool, Vec<Ep>)> = Vec::new();
        for (g, is_list) in groups {
            let mut eps = Vec::new();
            let mut vector = *is_list && g.len() > 1;
            for it in g {
                match self.resolve(it, scope) {
                    Ok(v) => {
                        let is_vec = it.range.is_some() || it.pin_range.is_some();
                        if is_vec && g.len() > 1 && !is_list {
                            self.diags.push(Diag::error(
                                "E195",
                                it.span,
                                "a range cannot be part of a comma group",
                                "connect buses on their own: D[0..7] ~ U1.D[0..7]",
                            ));
                            return;
                        }
                        vector |= is_vec && v.len() > 1;
                        eps.extend(v);
                    }
                    Err(d) => {
                        self.diags.push(d);
                        return;
                    }
                }
            }
            positions.push((vector, eps));
        }
        // a lone two-pin part at the ends of a chain is an error: one pin would dangle silently
        for w in positions.windows(2) {
            let (av, a) = &w[0];
            let (bv, b) = &w[1];
            let rights: Vec<Node> = a.iter().map(|e| e.right()).collect();
            let lefts: Vec<Node> = b.iter().map(|e| e.left()).collect();
            match (av, bv) {
                (true, true) => {
                    if rights.len() != lefts.len() {
                        self.diags.push(Diag::error(
                            "E196",
                            span,
                            format!("bus widths differ: {} vs {}", rights.len(), lefts.len()),
                            "make both ranges the same length",
                        ));
                        return;
                    }
                    for (x, y) in rights.iter().zip(lefts.iter()) {
                        self.unions.push((*x, *y, span));
                    }
                }
                (true, false) | (false, true) => {
                    for x in &rights {
                        for y in &lefts {
                            self.unions.push((*x, *y, span));
                        }
                    }
                }
                (false, false) => {
                    let all: Vec<Node> = rights.iter().chain(lefts.iter()).cloned().collect();
                    for k in 1..all.len() {
                        self.unions.push((all[0], all[k], span));
                    }
                }
            }
        }
        for (_, eps) in &positions {
            for e in eps {
                for (pi, pn) in e.pins() {
                    self.pin_spans.entry((pi, pn)).or_insert(span);
                }
            }
        }
    }

    fn finish(mut self) -> Result<Design, Vec<Diag>> {
        // union-find over nodes: nets first, then pins
        let n_nets = self.net_names.len();
        let mut pin_base = Vec::new();
        let mut total = n_nets;
        for p in &self.parts {
            pin_base.push(total);
            total += p.pins.len();
        }
        let idx = |n: Node| -> usize {
            match n {
                Node::Net(i) => i,
                Node::Pin(a, b) => pin_base[a] + b,
            }
        };
        let mut uf: Vec<usize> = (0..total).collect();
        fn find(uf: &mut [usize], mut x: usize) -> usize {
            while uf[x] != x {
                uf[x] = uf[uf[x]];
                x = uf[x];
            }
            x
        }
        let mut touched = vec![false; total];
        for (a, b, _) in &self.unions {
            let (x, y) = (idx(*a), idx(*b));
            touched[x] = true;
            touched[y] = true;
            let (rx, ry) = (find(&mut uf, x), find(&mut uf, y));
            if rx != ry {
                // keep the smaller index as root so net names win deterministically
                if rx < ry {
                    uf[ry] = rx;
                } else {
                    uf[rx] = ry;
                }
            }
        }
        // build nets: components containing a named net, or >= 1 touched pin
        let mut comp_net: HashMap<usize, usize> = HashMap::new();
        let mut nets: Vec<Net> = Vec::new();
        let mut comp_names: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in 0..n_nets {
            let r = find(&mut uf, i);
            comp_names.entry(r).or_default().push(i);
        }
        for i in 0..n_nets {
            let r = find(&mut uf, i);
            if comp_net.contains_key(&r) {
                continue;
            }
            let names = &comp_names[&r];
            if names.len() > 1 {
                let list: Vec<String> = names.iter().map(|&k| self.net_names[k].clone()).collect();
                self.diags.push(Diag::warn(
                    "W200",
                    self.net_span[names[1]],
                    format!("nets {} are connected together; the net is named {}", list.join(", "), list[0]),
                    "if that is not intended, check the ~ connections between them",
                ));
            }
            comp_net.insert(r, nets.len());
            nets.push(Net {
                name: self.net_names[i].clone(),
                pins: Vec::new(),
                volt: None,
                width: None,
                clearance: None,
                ground: is_ground_name(&self.net_names[i]),
                span: self.net_span[i],
            });
        }
        let n_named = nets.len();
        let mut pin_net: Vec<Vec<Option<usize>>> = self.parts.iter().map(|p| vec![None; p.pins.len()]).collect();
        let mut pin_span: Vec<Vec<Span>> = self.parts.iter().map(|p| vec![p.span; p.pins.len()]).collect();
        for (pi, p) in self.parts.iter().enumerate() {
            for k in 0..p.pins.len() {
                let x = pin_base[pi] + k;
                if !touched[x] {
                    continue;
                }
                let r = find(&mut uf, x);
                let ni = match comp_net.get(&r) {
                    Some(&n) => n,
                    None => {
                        let name = auto_net_name(&p.refdes, &p.pins[k].name);
                        let n = nets.len();
                        comp_net.insert(r, n);
                        let sp = self.pin_spans.get(&(pi, k)).copied().unwrap_or(p.span);
                        nets.push(Net { name, pins: Vec::new(), volt: None, width: None, clearance: None, ground: false, span: sp });
                        n
                    }
                };
                nets[ni].pins.push((pi, k));
                pin_net[pi][k] = Some(ni);
                if let Some(s) = self.pin_spans.get(&(pi, k)) {
                    pin_span[pi][k] = *s;
                }
            }
        }
        // auto-named nets: prefer a meaningful IC pin name (PD3), else REF_PIN (R1_2)
        let user_names: HashSet<String> = nets.iter().take(n_named).map(|n| n.name.clone()).collect();
        for net in nets.iter_mut().skip(n_named) {
            let mut best: Option<(usize, String)> = None;
            for &(pi, k) in &net.pins {
                let p = &self.parts[pi];
                let pn = &p.pins[k].name;
                let generic = pn.chars().all(|c| c.is_ascii_digit()) || pn.len() == 1 || pn == "+" || pn == "-";
                if generic {
                    continue;
                }
                let score = p.pins.len();
                if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                    best = Some((score, pn.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()));
                }
            }
            let (pi, k) = net.pins[0];
            let fallback = auto_net_name(&self.parts[pi].refdes, &self.parts[pi].pins[k].name);
            net.name = match best {
                Some((_, n)) if !user_names.contains(&n) && n.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false) => n,
                _ => fallback,
            };
        }
        // net names must be unique (auto names may collide with user names)
        let mut seen: HashSet<String> = HashSet::new();
        for n in nets.iter_mut() {
            if !seen.insert(n.name.clone()) {
                let mut k = 2;
                while seen.contains(&format!("{}_{}", n.name, k)) {
                    k += 1;
                }
                n.name = format!("{}_{}", n.name, k);
                seen.insert(n.name.clone());
            }
        }
        // net properties
        let props = std::mem::take(&mut self.net_props);
        for (name, args, span, snap) in props {
            let id = match self.net_by_name.get(&name) {
                Some(&i) => i,
                None => continue,
            };
            let r = find(&mut uf, id);
            let ni = comp_net[&r];
            for a in &args {
                let v = match self.eval(&a.val, &snap.vars) {
                    Ok(v) => v,
                    Err(d) => {
                        self.diags.push(d);
                        continue;
                    }
                };
                match a.key.as_deref() {
                    None if v.raw() == "gnd" => nets[ni].ground = true,
                    Some("volt") | Some("v") => match v.num() {
                        Some(x) => nets[ni].volt = Some(x),
                        None => self.diags.push(Diag::error("E201", span, "volt needs a number", "net VCC volt=5")),
                    },
                    Some("width") => match v.num() {
                        Some(x) if (0.1..=5.0).contains(&x) => nets[ni].width = Some(x),
                        _ => self.diags.push(Diag::error("E202", span, "width must be 0.1 to 5 mm", "net VCC width=0.5")),
                    },
                    Some("clearance") => match v.num() {
                        Some(x) if (0.1..=5.0).contains(&x) => nets[ni].clearance = Some(x),
                        _ => self.diags.push(Diag::error("E203", span, "clearance must be 0.1 to 5 mm", "net HV clearance=1")),
                    },
                    _ => self.diags.push(Diag::error(
                        "E204",
                        span,
                        format!("unknown net option '{}'", a.key.clone().unwrap_or(v.raw())),
                        "net NAME volt=5 width=0.5 clearance=0.3, or `net AGND gnd`",
                    )),
                }
            }
        }
        // no-connects
        let mut pin_nc: Vec<Vec<bool>> = self.parts.iter().map(|p| vec![false; p.pins.len()]).collect();
        for (pi, pn, span) in std::mem::take(&mut self.nc) {
            if pin_net[pi][pn].is_some() {
                self.diags.push(Diag::error(
                    "E205",
                    span,
                    format!("{}.{} is marked nc but is connected", self.parts[pi].refdes, self.parts[pi].pins[pn].name),
                    "remove it from the nc list or from the connection",
                ));
            }
            pin_nc[pi][pn] = true;
        }
        // placements
        let mut places = Vec::new();
        for (t, kind, span, snap) in std::mem::take(&mut self.places) {
            let pi = match self.part_by_ref.get(&t.name) {
                Some(&p) => p,
                None => {
                    self.diags.push(Diag::error("E210", span, format!("place: unknown part '{}'", t.name), "place an existing part: place U1 at 10 10"));
                    continue;
                }
            };
            let spec = match kind {
                PlaceKind::At { x, y, rot } => {
                    let x = self.num(&x, &snap.vars);
                    let y = self.num(&y, &snap.vars);
                    let r = match rot {
                        Some(r) => self.num(&r, &snap.vars),
                        None => Ok(0.0),
                    };
                    match (x, y, r) {
                        (Ok(x), Ok(y), Ok(r)) => {
                            let r = r.rem_euclid(360.0);
                            if (r / 90.0 - (r / 90.0).round()).abs() > 1e-9 {
                                self.diags.push(Diag::error("E211", span, "rotation must be 0, 90, 180 or 270", "place U1 at 10 10 rot 90"));
                                continue;
                            }
                            PlaceSpec::At { x, y, rot: r }
                        }
                        (Err(d), _, _) | (_, Err(d), _) | (_, _, Err(d)) => {
                            self.diags.push(d);
                            continue;
                        }
                    }
                }
                PlaceKind::Rel { rel, other, gap } => {
                    let oi = match self.part_by_ref.get(&other.name) {
                        Some(&p) => p,
                        None => {
                            self.diags.push(Diag::error("E212", span, format!("place: unknown part '{}'", other.name), ""));
                            continue;
                        }
                    };
                    if oi == pi {
                        self.diags.push(Diag::error("E213", span, "a part cannot be placed relative to itself", ""));
                        continue;
                    }
                    let g = match gap {
                        Some(g) => match self.num(&g, &snap.vars) {
                            Ok(v) => v,
                            Err(d) => {
                                self.diags.push(d);
                                continue;
                            }
                        },
                        None => 1.0,
                    };
                    if rel == "near" {
                        let pin = match &other.pin {
                            Some(p) => match self.parts[oi].pin_index(p) {
                                Some(k) => Some(k),
                                None => {
                                    self.diags.push(Diag::error("E214", span, format!("{} has no pin '{}'", other.name, p), ""));
                                    continue;
                                }
                            },
                            None => None,
                        };
                        PlaceSpec::Near { other: oi, pin }
                    } else {
                        PlaceSpec::Rel { rel, other: oi, gap: g }
                    }
                }
                PlaceKind::Edge { side } => {
                    if !["left", "right", "top", "bottom"].contains(&side.as_str()) {
                        self.diags.push(Diag::error("E215", span, format!("unknown edge '{}'", side), "place J1 edge left|right|top|bottom"));
                        continue;
                    }
                    PlaceSpec::Edge { side }
                }
            };
            if places.iter().any(|p: &Placement| p.part == pi) {
                self.diags.push(Diag::error("E216", span, format!("{} is placed twice", t.name), "keep one place statement per part"));
                continue;
            }
            if self.parts[pi].is_virtual() {
                self.diags.push(Diag::error("E217", span, format!("{} is simulation-only and has no footprint", t.name), "remove the place statement"));
                continue;
            }
            places.push(Placement { part: pi, spec, span });
        }
        // probes
        let mut probes = Vec::new();
        for (it, cur, span, _snap) in std::mem::take(&mut self.probes) {
            if cur {
                match self.part_by_ref.get(&it.name) {
                    Some(&p) => probes.push((Probe::I(p), span)),
                    None => self.diags.push(Diag::error("E220", span, format!("probe: unknown part '{}'", it.name), "probe I(R1)")),
                }
            } else {
                let full = if snap_prefix_is_empty(&_snap) { it.name.clone() } else { format!("{}{}", _snap.prefix, it.name) };
                let id = self.net_by_name.get(&full).or_else(|| self.net_by_name.get(&it.name)).copied();
                match id {
                    Some(id) => {
                        let r = find(&mut uf, id);
                        probes.push((Probe::V(comp_net[&r]), span));
                    }
                    None => {
                        // maybe a pin: U1.OUT
                        let mut found = None;
                        if let (Some(&pi), Some(pin)) = (self.part_by_ref.get(&it.name), &it.pin) {
                            if let Some(k) = self.parts[pi].pin_index(pin) {
                                found = pin_net[pi][k];
                            }
                        }
                        match found {
                            Some(n) => probes.push((Probe::V(n), span)),
                            None => self.diags.push(Diag::error(
                                "E221",
                                span,
                                format!("probe: unknown net '{}'", it.name),
                                "probe a net name, a connected pin (U1.OUT), or I(R1)",
                            )),
                        }
                    }
                }
            }
        }
        // default pour: GND if present
        if !self.pour.explicit {
            self.pour.net = nets.iter().find(|n| n.ground).map(|n| n.name.clone());
        } else if let Some(pn) = &self.pour.net {
            if !nets.iter().any(|n| &n.name == pn) {
                self.diags.push(Diag::error("E222", Span::default(), format!("pour net '{}' does not exist", pn), "pour GND or pour none"));
                self.pour.net = None;
            }
        }
        let design = Design {
            title: self.title,
            parts: self.parts,
            nets,
            pin_net,
            pin_nc,
            pin_span,
            board: self.board,
            rules: self.rules,
            places,
            pour: self.pour,
            sims: self.sims,
            probes,
            diags: self.diags,
        };
        if crate::diag::has_errors(&design.diags) {
            let mut d = design.diags;
            d.sort_by_key(|x| (x.span, x.code));
            return Err(d);
        }
        Ok(design)
    }
}

fn snap_prefix_is_empty(s: &Scope2) -> bool {
    s.prefix.is_empty() && s.ports.is_empty()
}

#[derive(Clone, Copy, Debug)]
enum Ep {
    Net(usize),
    Pin(usize, usize),
    Two(usize, usize, usize),
}

impl Ep {
    fn left(&self) -> Node {
        match *self {
            Ep::Net(n) => Node::Net(n),
            Ep::Pin(a, b) => Node::Pin(a, b),
            Ep::Two(p, l, _) => Node::Pin(p, l),
        }
    }
    fn right(&self) -> Node {
        match *self {
            Ep::Net(n) => Node::Net(n),
            Ep::Pin(a, b) => Node::Pin(a, b),
            Ep::Two(p, _, r) => Node::Pin(p, r),
        }
    }
    fn pins(&self) -> Vec<(usize, usize)> {
        match *self {
            Ep::Net(_) => vec![],
            Ep::Pin(a, b) => vec![(a, b)],
            Ep::Two(p, l, r) => vec![(p, l), (p, r)],
        }
    }
}

fn auto_net_name(refdes: &str, pin: &str) -> String {
    let clean: String = pin.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    format!("{}_{}", refdes, clean)
}

fn shape_pkg(ti: &TypeInfo, raw: &str) -> Option<Pkg> {
    match ti.name {
        "Header" => Pkg::parse(raw).filter(|p| matches!(p, Pkg::Header { .. })),
        "Terminal" => raw.parse::<u32>().ok().and_then(|n| Pkg::parse(&format!("TERM-{}", n))),
        "Hole" => Pkg::parse(&format!("MH-{}", raw)).or_else(|| Pkg::parse(raw)),
        _ => None,
    }
}

fn pkg_err(span: Span, raw: &str, ti: &TypeInfo) -> Diag {
    Diag::error("E178", span, format!("unknown package '{}'", raw), format!("packages for {}: {}", ti.name, ti.pkgs))
}

fn unit_name(v: ValueKind) -> &'static str {
    match v {
        ValueKind::Ohm => "ohms",
        ValueKind::Farad => "farads",
        ValueKind::Henry => "henries",
        ValueKind::Volt => "volts",
        ValueKind::Hertz => "hertz",
        _ => "text",
    }
}

fn example_value(v: ValueKind) -> &'static str {
    match v {
        ValueKind::Ohm => "10k or 4k7",
        ValueKind::Farad => "100n or 4.7u",
        ValueKind::Henry => "10u",
        ValueKind::Volt => "3.3 or 5V",
        ValueKind::Hertz => "16M",
        _ => "a word",
    }
}

fn value_suffix(v: ValueKind) -> &'static str {
    match v {
        ValueKind::Farad => "F",
        ValueKind::Henry => "H",
        ValueKind::Volt => "V",
        ValueKind::Hertz => "Hz",
        _ => "",
    }
}

fn describe_args(ti: &TypeInfo) -> String {
    match ti.value {
        ValueKind::None => "a package".into(),
        ValueKind::Text => "a text value and a package".into(),
        v => format!("a value in {} and a package", unit_name(v)),
    }
}

/// Closest names by edit distance, for "did you mean" hints.
pub fn suggest(name: &str, options: &[&str]) -> String {
    let mut best: Vec<(usize, &str)> = options.iter().map(|o| (edit_distance(&name.to_ascii_lowercase(), &o.to_ascii_lowercase()), *o)).collect();
    best.sort();
    let close: Vec<&str> = best.iter().filter(|(d, _)| *d <= 2).map(|(_, o)| *o).take(3).collect();
    if close.is_empty() {
        options.join(" ")
    } else {
        format!("did you mean {}?", close.join(" or "))
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let c = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + c);
        }
        prev = cur;
    }
    prev[b.len()]
}

fn stmt_span(s: &Stmt) -> Span {
    match s {
        Stmt::Board { span, .. }
        | Stmt::Rules { span, .. }
        | Stmt::Title { span, .. }
        | Stmt::Let { span, .. }
        | Stmt::Net { span, .. }
        | Stmt::Inst { span, .. }
        | Stmt::Def { span, .. }
        | Stmt::Module { span, .. }
        | Stmt::Chain { span, .. }
        | Stmt::Nc { span, .. }
        | Stmt::Place { span, .. }
        | Stmt::Pour { span, .. }
        | Stmt::Sim { span, .. }
        | Stmt::Probe { span, .. } => *span,
    }
}

/// Helper used by tests and the CLI: pin kinds on a net.
pub fn net_kinds(d: &Design, n: usize) -> Vec<PinKind> {
    d.nets[n].pins.iter().map(|&(p, k)| d.parts[p].pins[k].kind).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> Design {
        match elaborate(src) {
            Ok(d) => d,
            Err(e) => panic!("{}", e.iter().map(|d| d.render()).collect::<Vec<_>>().join("\n")),
        }
    }

    #[test]
    fn chain_and_groups() {
        let d = ok("R1 = R(1k)\nC1 = C(1u)\nC2 = C(1u)\nVCC ~ R1 ~ OUT ~ C1, C2 ~ GND");
        let out = d.net_index("OUT").unwrap();
        assert_eq!(d.nets[out].pins.len(), 3);
        let gnd = d.net_index("GND").unwrap();
        assert_eq!(d.nets[gnd].pins.len(), 2);
        assert!(d.nets[gnd].ground);
    }

    #[test]
    fn buses_and_arrays() {
        let d = ok("U1 = HC595()\nR[1..8] = R(330)\nD[1..8] = LED(red)\nU1.QA ~ R1\nnc U1.QHS\nR[2..8].1 ~ U1.QB, U1.QC, U1.QD, U1.QE, U1.QF, U1.QG, U1.QH");
        // the group on the right is tied: broadcast vector -> tied group joins everything
        assert!(d.parts.len() == 17);
        let d2 = ok("R[1..4] = R(330)\nD[1..4] = LED()\nS[0..3] ~ R[1..4] ~ D[1..4] ~ GND");
        assert_eq!(d2.net_index("S2").map(|n| d2.nets[n].pins.len()), Some(1));
        let gnd = d2.net_index("GND").unwrap();
        assert_eq!(d2.nets[gnd].pins.len(), 4);
    }

    #[test]
    fn modules_prefix_parts_and_nets() {
        let src = "module Div(top, out, bot, r1=10k, r2=10k) {\n RA = R(r1)\n RB = R(r2)\n top ~ RA ~ out ~ RB ~ bot\n}\nX1 = Div(VCC, MID, GND, r2=4k7)\nX2 = Div(VCC, MID2, GND)";
        let d = ok(src);
        assert!(d.part_index("X1_RA").is_some());
        assert!(d.part_index("X2_RB").is_some());
        let rb = &d.parts[d.part_index("X1_RB").unwrap()];
        assert!((rb.value.unwrap() - 4700.0).abs() < 1e-9);
        let vcc = d.net_index("VCC").unwrap();
        assert_eq!(d.nets[vcc].pins.len(), 2);
    }

    #[test]
    fn params_and_math() {
        let d = ok("let r = 10k\nlet c = 100n\nR1 = R(e24(1/(2*pi*1k*c)))\nR2 = R(2*r)\nVCC ~ R1 ~ R2 ~ GND");
        assert!((d.parts[0].value.unwrap() - 1600.0).abs() < 1e-6);
        assert_eq!(d.parts[1].value, Some(20_000.0));
    }

    #[test]
    fn errors_have_positions_and_hints() {
        let e = elaborate("U1 = NE555()\nU1.VDD ~ VCC").unwrap_err();
        assert_eq!(e[0].code, "E192");
        assert_eq!(e[0].span.line, 2);
        assert!(e[0].hint.contains("VCC"));
        let e = elaborate("R1 = Resistor(10k)").unwrap_err();
        assert!(e[0].hint.contains("did you mean"));
        let e = elaborate("C1 = C(10V)").unwrap_err();
        assert_eq!(e[0].code, "E176");
    }

    #[test]
    fn generic_ic_and_def() {
        let d = ok("def SENSOR = IC(SOIC-8, pins=\"VDD GND SDA/io SCL/i ADDR/i? NC NC INT/o\")\nU1 = SENSOR(BME999)\nU1.SDA ~ SDA");
        let u = &d.parts[0];
        assert_eq!(u.value_text, "BME999");
        assert_eq!(u.pins.len(), 7);
        assert_eq!(u.pkg, Pkg::Soic { pins: 8 });
    }

    #[test]
    fn packages_positional() {
        let d = ok("R1 = R(1206)\nR2 = R(10k, 1206)\nJ1 = Header(2x5)\nH1 = Hole(M3)\nT1 = Terminal(3)");
        assert_eq!(d.parts[0].value, Some(1206.0));
        assert_eq!(d.parts[1].pkg, Pkg::Chip { code: 1206 });
        assert_eq!(d.parts[2].pins.len(), 10);
        assert_eq!(d.parts[3].pkg, Pkg::Hole { m: 3.0 });
        assert_eq!(d.parts[4].pins.len(), 3);
    }
}
