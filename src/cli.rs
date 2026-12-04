//! Command-line front end, written without I/O so the native binary, WASM and MCP server share it.
//! The caller supplies a file reader and writes the returned files.

use crate::diag::{Diag, Severity};
use crate::json::Json;
use crate::model::Design;
use crate::{elab, erc, library, netlist, spec};

#[derive(Default, Debug)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub files: Vec<(String, Vec<u8>)>,
    pub code: i32,
}

impl Output {
    fn err(msg: impl Into<String>, code: i32) -> Output {
        Output { stderr: msg.into(), code, ..Default::default() }
    }
}

pub const USAGE: &str = "usage: tinyeda <command> [file.eda] [options]

commands:
  spec                       language reference (compact, for agents)
  parts [TYPE]               built-in part types, or the pins of one type
  check FILE                 parse + electrical rule check (alias: lint)
  inspect FILE               compact text description of the design
  netlist FILE               netlist (--format text|json)
  schematic FILE -o out.svg  schematic drawing (.svg or .png, --scale px/mm)
  board FILE -o board.svg    place + route + DRC, board drawing (--style realistic|layers)
  drc FILE                   place + route, then the design rule check report
  sim FILE                   run the script's `sim op` / `sim tran` / `sim ac` (-o wave.svg|png|csv;
                             a second analysis goes to wave-ac.png and so on)
  export FILE --format F     one output: gerber (-o DIR), bom, pnp, kicad_pcb, kicad_sch, spice
  build FILE -o DIR          everything: drawings, Gerbers + drill, BOM, pick-and-place,
                             KiCad board + schematic, SPICE netlist, report.txt
  mcp                        Model Context Protocol server on stdin/stdout
  version

options:
  --json                     machine-readable output
  -o, --out PATH             write to PATH instead of stdout
  --format NAME              output format
  FILE may be - to read stdin
";

#[derive(Clone)]
pub struct Args {
    pub cmd: String,
    pub file: Option<String>,
    pub json: bool,
    pub out: Option<String>,
    pub format: Option<String>,
    pub extra: Vec<(String, String)>,
    pub rest: Vec<String>,
}

pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args { cmd: String::new(), file: None, json: false, out: None, format: None, extra: Vec::new(), rest: Vec::new() };
    let mut i = 0;
    while i < args.len() {
        let s = &args[i];
        let mut val = |name: &str| -> Result<String, String> {
            i += 1;
            args.get(i).cloned().ok_or(format!("{} needs a value", name))
        };
        match s.as_str() {
            "--json" => a.json = true,
            "-o" | "--out" => a.out = Some(val(s)?),
            "--format" | "-f" => a.format = Some(val(s)?),
            "-h" | "--help" => a.cmd = "help".into(),
            "-V" | "--version" => a.cmd = "version".into(),
            x if x.starts_with("--") && x.len() > 2 => {
                let key = x[2..].to_string();
                if let Some((k, v)) = key.split_once('=') {
                    a.extra.push((k.to_string(), v.to_string()));
                } else {
                    let v = val(s)?;
                    a.extra.push((key, v));
                }
            }
            _ => {
                if a.cmd.is_empty() {
                    a.cmd = s.clone();
                } else if a.file.is_none() {
                    a.file = Some(s.clone());
                } else {
                    a.rest.push(s.clone());
                }
            }
        }
        i += 1;
    }
    Ok(a)
}

pub fn render_diags(diags: &[Diag], file: &str) -> String {
    let mut s = String::new();
    for d in diags {
        s.push_str(file);
        s.push(':');
        s.push_str(&d.render());
        s.push('\n');
    }
    s
}

pub fn diags_json(diags: &[Diag]) -> Json {
    Json::Arr(diags.iter().map(|d| d.to_json()).collect())
}

/// Load and elaborate a design; on failure return the Output to show.
pub fn load(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<(String, Design), Output> {
    let file = match &a.file {
        Some(f) => f.clone(),
        None => return Err(Output::err(format!("{}: missing input file\n\n{}", a.cmd, USAGE), 2)),
    };
    let src = read(&file).map_err(|e| Output::err(format!("cannot read {}: {}\n", file, e), 2))?;
    match elab::elaborate(&src) {
        Ok(d) => Ok((file, d)),
        Err(diags) => {
            if a.json {
                let j = Json::obj().with("ok", false).with("errors", diags_json(&diags));
                Err(Output { stdout: j.to_string_pretty() + "\n", code: 1, ..Default::default() })
            } else {
                Err(Output { stderr: render_diags(&diags, &file), code: 1, ..Default::default() })
            }
        }
    }
}

fn emit(a: &Args, text: String) -> Output {
    match &a.out {
        Some(p) if p != "-" => Output { files: vec![(p.clone(), text.into_bytes())], ..Default::default() },
        _ => Output { stdout: text, ..Default::default() },
    }
}

pub fn run(args: &[String], read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let a = match parse_args(args) {
        Ok(a) => a,
        Err(e) => return Output::err(format!("{}\n\n{}", e, USAGE), 2),
    };
    match a.cmd.as_str() {
        "" | "help" => Output { stdout: USAGE.to_string(), ..Default::default() },
        "version" => Output { stdout: format!("{} {}\n", crate::NAME, crate::VERSION), ..Default::default() },
        "spec" => emit(&a, spec::SPEC.to_string()),
        "parts" => parts_cmd(&a),
        "check" | "lint" => check_cmd(&a, read),
        "inspect" => inspect_cmd(&a, read),
        "netlist" => netlist_cmd(&a, read),
        "schematic" | "sch" => schematic_cmd(&a, read),
        "board" | "route" => board_cmd(&a, read),
        "drc" => drc_cmd(&a, read),
        "export" => export_cmd(&a, read),
        "sim" => sim_cmd(&a, read),
        "build" => build_cmd(&a, read),
        other => Output::err(format!("unknown command '{}'\n\n{}", other, USAGE), 2),
    }
}

fn parts_cmd(a: &Args) -> Output {
    match &a.file {
        None => emit(a, library::catalog()),
        Some(t) => {
            let ti = match library::type_info(t) {
                Some(t) => t,
                None => return Output::err(format!("unknown part type '{}'\n", t), 2),
            };
            let pkg = crate::pkg::Pkg::parse(a.format.as_deref().unwrap_or(ti.default_pkg)).or_else(|| crate::pkg::Pkg::parse(ti.default_pkg));
            let mut s = format!("{} ({}): {}\nprefix {}, packages: {}\n", ti.name, ti.prefix, ti.desc, ti.prefix, ti.pkgs);
            if let Some(pkg) = pkg {
                if let Ok(pins) = library::pins_for(ti, &pkg, None) {
                    s.push_str(&format!("pins in {}:", pkg.name()));
                    for p in pins {
                        s.push_str(&format!(" {}/{}[{}]", p.name, p.kind.code(), p.pads.join(",")));
                    }
                    s.push('\n');
                }
            }
            emit(a, s)
        }
    }
}

fn check_cmd(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let (file, d) = match load(a, read) {
        Ok(x) => x,
        Err(o) => return o,
    };
    let mut diags = d.diags.clone();
    diags.extend(erc::check(&d));
    let errors = diags.iter().any(|x| x.sev == Severity::Error);
    let code = if errors { 1 } else { 0 };
    if a.json {
        let j = Json::obj().with("ok", !errors).with("parts", d.parts.len()).with("nets", d.nets.len()).with("diagnostics", diags_json(&diags));
        return Output { stdout: j.to_string_pretty() + "\n", code, ..Default::default() };
    }
    let mut s = render_diags(&diags, &file);
    s.push_str(&format!("{}: {} parts, {} nets, {}\n", file, d.parts.len(), d.nets.len(), erc::summary(&diags)));
    Output { stdout: s, code, ..Default::default() }
}

fn inspect_cmd(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let (_, d) = match load(a, read) {
        Ok(x) => x,
        Err(o) => return o,
    };
    let mut diags = d.diags.clone();
    diags.extend(erc::check(&d));
    if a.json {
        let mut j = netlist::netlist_json(&d);
        j.push("diagnostics", diags_json(&diags));
        return emit(a, j.to_string_pretty() + "\n");
    }
    emit(a, netlist::inspect_text(&d, &diags))
}

fn netlist_cmd(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let (_, d) = match load(a, read) {
        Ok(x) => x,
        Err(o) => return o,
    };
    let fmt = a.format.clone().unwrap_or_else(|| if a.json { "json".into() } else { "text".into() });
    match fmt.as_str() {
        "text" => emit(a, netlist::netlist_text(&d)),
        "json" => emit(a, netlist::netlist_json(&d).to_string_pretty() + "\n"),
        f => Output::err(format!("unknown netlist format '{}' (text, json)\n", f), 2),
    }
}

pub fn extra(a: &Args, k: &str) -> Option<String> {
    a.extra.iter().rev().find(|(kk, _)| kk == k).map(|(_, v)| v.clone())
}

fn scale_arg(a: &Args, default: f64) -> Result<f64, Output> {
    match extra(a, "scale") {
        None => Ok(default),
        Some(s) => match s.parse::<f64>() {
            Ok(v) if (1.0..=100.0).contains(&v) => Ok(v),
            _ => Err(Output::err("--scale must be 1 to 100 pixels per mm\n", 2)),
        },
    }
}

/// Write a canvas as SVG or PNG depending on the output extension.
pub fn canvas_out(a: &Args, c: &crate::draw::Canvas, title: &str, default_scale: f64) -> Output {
    let scale = match scale_arg(a, default_scale) {
        Ok(s) => s,
        Err(o) => return o,
    };
    match &a.out {
        Some(p) if p.to_ascii_lowercase().ends_with(".png") => Output { files: vec![(p.clone(), crate::raster::canvas_png(c, scale))], ..Default::default() },
        _ => emit(a, crate::draw::to_svg(c, scale.min(8.0), title)),
    }
}

fn schematic_cmd(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let (_, d) = match load(a, read) {
        Ok(x) => x,
        Err(o) => return o,
    };
    let s = crate::schematic::build(&d);
    let c = crate::schematic::render(&d, &s);
    let mut o = canvas_out(a, &c, &d.title, 10.0);
    if a.out.is_some() {
        o.stdout = crate::schematic::summary(&d, &s);
    }
    o
}

fn layout_of(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<(String, Design, crate::pcb::Layout), Output> {
    let (file, d) = load(a, read)?;
    match crate::pcb::layout(&d) {
        Ok(l) => Ok((file, d, l)),
        Err(diags) => Err(Output { stderr: render_diags(&diags, &file), code: 1, ..Default::default() }),
    }
}

fn board_cmd(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let (_, d, l) = match layout_of(a, read) {
        Ok(x) => x,
        Err(o) => return o,
    };
    let style = extra(a, "style").unwrap_or_else(|| "realistic".into());
    if style != "realistic" && style != "layers" {
        return Output::err("--style must be realistic or layers\n", 2);
    }
    let c = crate::pcb::render(&d, &l, &style);
    let mut o = canvas_out(a, &c, &d.title, 20.0);
    if a.out.is_some() {
        o.stdout = crate::pcb::summary(&d, &l);
    }
    o
}

fn drc_cmd(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let (file, d, l) = match layout_of(a, read) {
        Ok(x) => x,
        Err(o) => return o,
    };
    let errors = l.drc.iter().filter(|i| i.error).count();
    let code = if errors > 0 { 1 } else { 0 };
    if a.json {
        let (ok, total) = crate::pcb::routed_connections(&l);
        let j = Json::obj()
            .with("ok", errors == 0)
            .with("routed", ok as f64)
            .with("connections", total as f64)
            .with("vias", l.board.vias.len() as f64)
            .with("issues", Json::Arr(l.drc.iter().map(|i| i.to_json()).collect()));
        let mut o = emit(a, j.to_string_pretty() + "\n");
        o.code = code;
        return o;
    }
    let mut s = String::new();
    for i in &l.drc {
        s.push_str(&format!("{}: {}\n", file, i.render()));
    }
    s.push_str(&crate::pcb::summary(&d, &l));
    let mut o = emit(a, s);
    o.code = code;
    o
}

/// Base name for output files: --name, else the input file stem.
fn base_name(a: &Args, file: &str) -> String {
    if let Some(n) = extra(a, "name") {
        return n;
    }
    let stem = file.rsplit(['/', '\\']).next().unwrap_or(file);
    let stem = stem.strip_suffix(".eda").unwrap_or(stem);
    if stem.is_empty() || stem == "-" {
        "board".into()
    } else {
        stem.to_string()
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir == "." {
        name.to_string()
    } else if dir.ends_with('/') || dir.ends_with('\\') {
        format!("{}{}", dir, name)
    } else {
        format!("{}/{}", dir, name)
    }
}

fn drc_block_note(l: &crate::pcb::Layout) -> Option<String> {
    let errors = l.drc.iter().filter(|i| i.error).count();
    if errors > 0 {
        Some(format!("warning: the board has {} DRC errors; these files are not fit for fabrication (run `drc` for the list)\n", errors))
    } else {
        None
    }
}

fn export_cmd(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let fmt = match &a.format {
        Some(f) => f.clone(),
        None => return Output::err("export needs --format gerber|bom|pnp|kicad_pcb|kicad_sch|spice\n", 2),
    };
    match fmt.as_str() {
        "bom" | "spice" | "kicad_sch" => {
            let (file, d) = match load(a, read) {
                Ok(x) => x,
                Err(o) => return o,
            };
            let text = match fmt.as_str() {
                "bom" => crate::fab::bom(&d),
                "spice" => crate::spice::netlist(&d),
                _ => crate::kicad::schematic(&d, &base_name(a, &file)),
            };
            emit(a, text)
        }
        "gerber" | "pnp" | "kicad_pcb" => {
            let (file, d, l) = match layout_of(a, read) {
                Ok(x) => x,
                Err(o) => return o,
            };
            let note = drc_block_note(&l);
            let mut o = match fmt.as_str() {
                "pnp" => emit(a, crate::fab::pnp(&d, &l.board)),
                "kicad_pcb" => emit(a, crate::kicad::pcb(&d, &l.board)),
                _ => {
                    let dir = match &a.out {
                        Some(p) => p.clone(),
                        None => return Output::err("export --format gerber needs -o DIR (it writes several files)\n", 2),
                    };
                    let files = crate::gerber::fab_files(&d, &l.board, &base_name(a, &file));
                    let mut s = String::new();
                    for (name, _) in &files {
                        s.push_str(&format!("wrote {}\n", join(&dir, name)));
                    }
                    Output { stdout: s, files: files.into_iter().map(|(n, t)| (join(&dir, &n), t.into_bytes())).collect(), ..Default::default() }
                }
            };
            if let Some(n) = note {
                o.stderr.push_str(&n);
                o.code = 1;
            }
            o
        }
        other => Output::err(format!("unknown export format '{}': use gerber, bom, pnp, kicad_pcb, kicad_sch or spice\n", other), 2),
    }
}

fn build_cmd(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let dir = match &a.out {
        Some(p) => p.clone(),
        None => return Output::err("build needs -o DIR\n", 2),
    };
    let (file, d, l) = match layout_of(a, read) {
        Ok(x) => x,
        Err(o) => return o,
    };
    let base = base_name(a, &file);
    let erc = crate::erc::check(&d);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let sch = crate::schematic::build(&d);
    let sc = crate::schematic::render(&d, &sch);
    files.push((format!("{}-schematic.svg", base), crate::draw::to_svg(&sc, 8.0, &d.title).into_bytes()));
    files.push((format!("{}-schematic.png", base), crate::raster::canvas_png(&sc, 10.0)));
    let bc = crate::pcb::render(&d, &l, "realistic");
    files.push((format!("{}-board.svg", base), crate::draw::to_svg(&bc, 8.0, &d.title).into_bytes()));
    files.push((format!("{}-board.png", base), crate::raster::canvas_png(&bc, 20.0)));
    let lc = crate::pcb::render(&d, &l, "layers");
    files.push((format!("{}-layers.png", base), crate::raster::canvas_png(&lc, 20.0)));
    for (n, t) in crate::gerber::fab_files(&d, &l.board, &base) {
        files.push((format!("gerber/{}", n), t.into_bytes()));
    }
    files.push((format!("{}-bom.csv", base), crate::fab::bom(&d).into_bytes()));
    files.push((format!("{}-pnp.csv", base), crate::fab::pnp(&d, &l.board).into_bytes()));
    files.push((format!("{}.kicad_pcb", base), crate::kicad::pcb(&d, &l.board).into_bytes()));
    files.push((format!("{}.kicad_sch", base), crate::kicad::schematic(&d, &base).into_bytes()));
    for (n, t) in crate::kicad::project_files(&d, &l.board, &base) {
        files.push((n, t.into_bytes()));
    }
    files.push((format!("{}.cir", base), crate::spice::netlist(&d).into_bytes()));
    // report
    let mut r = String::new();
    r.push_str(&format!("{} ({})\n\n", if d.title.is_empty() { &base } else { &d.title }, file));
    let erc_errors = erc.iter().filter(|x| x.sev == crate::diag::Severity::Error).count();
    r.push_str(&format!("ERC: {} errors, {} warnings\n", erc_errors, erc.len() - erc_errors));
    for x in &erc {
        r.push_str(&format!("  {}\n", x.render()));
    }
    r.push_str(&crate::schematic::summary(&d, &sch));
    r.push_str(&crate::pcb::summary(&d, &l));
    for i in &l.drc {
        r.push_str(&format!("  {}\n", i.render()));
    }
    if !d.sims.is_empty() {
        match crate::sim::run_all(&d) {
            Ok(rs) => {
                let all: Vec<&crate::sim::SimResult> = rs.iter().collect();
                let csvs = sim_paths(&format!("{}-sim.csv", base), &all);
                for (sr, name) in rs.iter().zip(csvs) {
                    r.push_str(&crate::sim::report(sr));
                    files.push((name, crate::sim::csv(sr).into_bytes()));
                }
                let drawn: Vec<&crate::sim::SimResult> = rs.iter().filter(|x| x.t.len() > 1).collect();
                for (sr, name) in drawn.iter().zip(sim_paths(&format!("{}-sim.png", base), &drawn)) {
                    files.push((name, crate::raster::canvas_png(&crate::sim::plot(sr, &d.title), 6.0)));
                }
            }
            Err(e) => r.push_str(&format!("sim: {}\n", e)),
        }
    }
    r.push_str("\nThese files come from an automatic flow. Review the board (footprints, rotations, clearances,\n");
    r.push_str("thermal and current needs) before ordering it.\n");
    files.push(("report.txt".into(), r.clone().into_bytes()));
    let mut out = String::new();
    for (n, _) in &files {
        out.push_str(&format!("wrote {}\n", join(&dir, n)));
    }
    out.push_str(&crate::pcb::summary(&d, &l));
    let mut o = Output { stdout: out, files: files.into_iter().map(|(n, t)| (join(&dir, &n), t)).collect(), ..Default::default() };
    if let Some(n) = drc_block_note(&l) {
        o.stderr.push_str(&n);
        o.code = 1;
    }
    o
}

fn sim_cmd(a: &Args, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Output {
    let (_, d) = match load(a, read) {
        Ok(x) => x,
        Err(o) => return o,
    };
    let rs = match crate::sim::run_all(&d) {
        Ok(r) => r,
        Err(e) => return Output::err(format!("sim: {}\n", e), 1),
    };
    let report: String = rs.iter().map(crate::sim::report).collect::<Vec<_>>().join("\n");
    if a.json {
        let analysis = |r: &crate::sim::SimResult| {
            let mut sigs = Vec::new();
            for (i, n) in r.names.iter().enumerate() {
                let col: Vec<f64> = r.rows.iter().map(|row| row[i]).collect();
                let mn = col.iter().cloned().fold(f64::INFINITY, f64::min);
                let mx = col.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                sigs.push(Json::obj().with("name", n.as_str()).with("min", mn).with("max", mx).with("final", *col.last().unwrap_or(&0.0)));
            }
            let mut j = Json::obj().with("analysis", sim_kind(r)).with("points", r.t.len() as f64).with("signals", Json::Arr(sigs));
            if matches!(r.kind, crate::model::SimKind::Ac { .. }) {
                let mut corners = Vec::new();
                for k in 0..r.names.len() / 2 {
                    let db: Vec<f64> = r.rows.iter().map(|row| row[2 * k]).collect();
                    let ph: Vec<f64> = r.rows.iter().map(|row| row[2 * k + 1]).collect();
                    let mut o = Json::obj().with("name", r.names[2 * k].trim_end_matches(" dB"));
                    if let Some((f, p)) = crate::sim::ac_corner(&r.t, &db, &ph) {
                        o = o.with("minus_3db_hz", f).with("phase_deg", p);
                    }
                    corners.push(o);
                }
                j = j.with("corners", Json::Arr(corners));
            }
            j
        };
        // the first analysis stays at the top level; every analysis is listed under `analyses`
        let first = &rs[0];
        let fj = analysis(first);
        let get = |k: &str| match &fj {
            Json::Obj(m) => m.iter().find(|e| e.0 == k).map(|e| e.1.clone()).unwrap_or(Json::Null),
            _ => Json::Null,
        };
        let j = Json::obj()
            .with("ok", true)
            .with("analysis", get("analysis"))
            .with("points", get("points"))
            .with("signals", get("signals"))
            .with("analyses", Json::Arr(rs.iter().map(analysis).collect()))
            .with("not_simulated", Json::Arr(first.skipped.iter().map(|s| Json::from(s.as_str())).collect()));
        return emit(a, j.to_string_pretty() + "\n");
    }
    let lower = a.out.as_deref().unwrap_or("").to_ascii_lowercase();
    match &a.out {
        Some(p) if lower.ends_with(".csv") => {
            let names = sim_paths(p, &rs.iter().collect::<Vec<_>>());
            Output { stdout: report, files: rs.iter().zip(names).map(|(r, n)| (n, crate::sim::csv(r).into_bytes())).collect(), ..Default::default() }
        }
        Some(p) if lower.ends_with(".svg") || lower.ends_with(".png") => {
            let drawn: Vec<&crate::sim::SimResult> = rs.iter().filter(|r| r.t.len() > 1).collect();
            if drawn.is_empty() {
                return Output::err("sim: an operating point has no waveform to draw; use -o FILE.csv or no -o\n", 2);
            }
            let names = sim_paths(p, &drawn);
            let mut o = Output { stdout: report, ..Default::default() };
            for (r, n) in drawn.iter().zip(names) {
                let c = crate::sim::plot(r, &d.title);
                let mut a2 = a.clone();
                a2.out = Some(n.clone());
                let one = canvas_out(&a2, &c, &d.title, 6.0);
                if one.code != 0 {
                    return one;
                }
                if lower.ends_with(".svg") {
                    o.files.push((n, one.stdout.into_bytes()));
                } else {
                    o.files.extend(one.files);
                }
            }
            o
        }
        Some(p) if p != "-" => Output { files: vec![(p.clone(), report.into_bytes())], ..Default::default() },
        _ => Output { stdout: report, ..Default::default() },
    }
}

fn sim_kind(r: &crate::sim::SimResult) -> &'static str {
    match r.kind {
        crate::model::SimKind::Op => "op",
        crate::model::SimKind::Tran { .. } => "tran",
        crate::model::SimKind::Ac { .. } => "ac",
    }
}

/// Output names for several analyses: the first keeps the given name, the others get
/// `-<analysis>` before the extension (wave.png, wave-ac.png).
fn sim_paths(p: &str, rs: &[&crate::sim::SimResult]) -> Vec<String> {
    let (stem, ext) = match p.rfind('.') {
        Some(i) if !p[i..].contains('/') && !p[i..].contains('\\') => (&p[..i], &p[i..]),
        _ => (p, ""),
    };
    let mut out: Vec<String> = Vec::new();
    for (i, r) in rs.iter().enumerate() {
        if i == 0 {
            out.push(p.to_string());
            continue;
        }
        let mut n = format!("{}-{}{}", stem, sim_kind(r), ext);
        if out.contains(&n) {
            n = format!("{}-{}{}{}", stem, sim_kind(r), i + 1, ext);
        }
        out.push(n);
    }
    out
}
