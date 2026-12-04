//! Model Context Protocol server logic (JSON-RPC 2.0, one message per line). The transport lives in
//! main.rs; this module maps a request line to a response line plus files to write, so it stays
//! free of I/O like the rest of the library.
//!
//! Five tools: `spec`, `check`, `render`, `simulate`, `build`. Each design tool takes the circuit
//! either as `source` (script text) or as `path` (a .eda file the server can read).

use crate::cli::{self, Output};
use crate::json::Json;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "tinyeda turns a circuit script (.eda) into an electrical rule check, schematic, simulation, \
routed 2-layer board with DRC, and fabrication files. Call `spec` once for the language, write the script, \
call `check` until it has no errors, look at it with `render`, then `build` to write all files. \
Boards come from an automatic flow and need human review before ordering.";

/// Files the transport must write, and the response line (None for notifications).
pub struct Reply {
    pub line: Option<String>,
    pub files: Vec<(String, Vec<u8>)>,
}

fn schema(props: Json, required: &[&str]) -> Json {
    Json::obj().with("type", "object").with("properties", props).with("required", Json::Arr(required.iter().map(|s| Json::from(*s)).collect()))
}

fn design_props() -> Json {
    Json::obj()
        .with("source", Json::obj().with("type", "string").with("description", "circuit script text (.eda)"))
        .with("path", Json::obj().with("type", "string").with("description", "path of a .eda file, used when source is not given"))
}

fn tools() -> Json {
    let tool = |name: &str, desc: &str, input: Json| Json::obj().with("name", name).with("description", desc).with("inputSchema", input);
    let mut render = design_props();
    render.push(
        "view",
        Json::obj()
            .with("type", "string")
            .with("enum", Json::Arr(vec!["schematic".into(), "board".into(), "layers".into()]))
            .with("description", "what to draw (default board)"),
    );
    let mut build = design_props();
    build.push("out_dir", Json::obj().with("type", "string").with("description", "directory to write the files into"));
    build.push("name", Json::obj().with("type", "string").with("description", "file name prefix (default: file stem or 'design')"));
    let spec_props =
        Json::obj().with("part", Json::obj().with("type", "string").with("description", "optional part type (e.g. NE555) to list its pins and packages"));
    Json::Arr(vec![
        tool("spec", "Compact reference of the tinyeda circuit language (under 600 tokens). With `part`, the pins and packages of one part type.", schema(spec_props, &[])),
        tool("check", "Parse and electrically check a circuit. Returns errors and warnings with line:col and a fix hint, then a compact description of the design.", schema(design_props(), &[])),
        tool("render", "Draw the schematic or the placed and routed board as a PNG, with a text summary (routing completion and DRC for boards).", schema(render, &[])),
        tool("simulate", "Run the script's `sim op`, `sim tran` and `sim ac` statements. Returns values, min/max/final per probe or the -3 dB point of an AC sweep, with a waveform or Bode plot PNG.", schema(design_props(), &[])),
        tool(
            "build",
            "Write every output to out_dir: schematic and board drawings, Gerber X2 + Excellon, BOM, pick-and-place, KiCad board and schematic, SPICE netlist, report.txt.",
            schema(build, &["out_dir"]),
        ),
    ])
}

fn text(s: &str) -> Json {
    Json::obj().with("type", "text").with("text", s)
}

fn image(png: &[u8]) -> Json {
    Json::obj().with("type", "image").with("data", base64(png)).with("mimeType", "image/png")
}

fn result(content: Vec<Json>, is_error: bool) -> Json {
    Json::obj().with("content", Json::Arr(content)).with("isError", is_error)
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

/// Text of a CLI run: stdout, then stderr.
fn out_text(o: &Output) -> String {
    let mut s = o.stdout.clone();
    if !o.stderr.is_empty() {
        if !s.is_empty() && !s.ends_with('\n') {
            s.push('\n');
        }
        s.push_str(&o.stderr);
    }
    s
}

/// Run one tool. Returns the MCP result and files to write.
fn call(name: &str, args: &Json, read: &mut dyn FnMut(&str) -> Result<String, String>) -> (Json, Vec<(String, Vec<u8>)>) {
    let arg = |k: &str| args.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
    if name == "spec" {
        return match arg("part") {
            Some(p) => {
                let o = cli::run(&["parts".to_string(), p], read);
                (result(vec![text(&out_text(&o))], o.code != 0), Vec::new())
            }
            None => (result(vec![text(crate::spec::SPEC)], false), Vec::new()),
        };
    }
    // the design comes from `source` (served under a virtual name) or from `path`
    const VIRTUAL: &str = "design.eda";
    let source = arg("source");
    let file = match (&source, arg("path")) {
        (Some(_), _) => VIRTUAL.to_string(),
        (None, Some(p)) => p,
        (None, None) => return (result(vec![text("give the circuit as `source` (script text) or `path` (a .eda file)")], true), Vec::new()),
    };
    let mut reader = |p: &str| -> Result<String, String> {
        match &source {
            Some(s) if p == VIRTUAL => Ok(s.clone()),
            _ => read(p),
        }
    };
    let run = |reader: &mut dyn FnMut(&str) -> Result<String, String>, a: &[&str]| -> Output {
        let v: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        cli::run(&v, reader)
    };
    match name {
        "check" => {
            let o = run(&mut reader, &["check", &file]);
            let mut t = out_text(&o);
            if o.code == 0 {
                t.push('\n');
                t.push_str(&out_text(&run(&mut reader, &["inspect", &file])));
            }
            (result(vec![text(&t)], o.code != 0), Vec::new())
        }
        "render" => {
            let view = arg("view").unwrap_or_else(|| "board".into());
            let o = match view.as_str() {
                "schematic" => run(&mut reader, &["schematic", &file, "-o", "view.png"]),
                "board" => run(&mut reader, &["board", &file, "-o", "view.png"]),
                "layers" => run(&mut reader, &["board", &file, "-o", "view.png", "--style", "layers"]),
                v => return (result(vec![text(&format!("unknown view '{}': use schematic, board or layers", v))], true), Vec::new()),
            };
            let mut content = vec![text(&out_text(&o))];
            if let Some((_, png)) = o.files.iter().find(|f| f.0 == "view.png") {
                content.push(image(png));
            }
            (result(content, o.code != 0), Vec::new())
        }
        "simulate" => {
            let o = run(&mut reader, &["sim", &file, "-o", "wave.png"]);
            let mut content = vec![text(&out_text(&o))];
            let pngs: Vec<&(String, Vec<u8>)> = o.files.iter().filter(|f| f.0.starts_with("wave") && f.0.ends_with(".png")).collect();
            if !pngs.is_empty() {
                for (_, png) in pngs {
                    content.push(image(png));
                }
            } else if o.code != 0 || o.stdout.is_empty() {
                // operating points have no waveform: rerun for the text report
                let o2 = run(&mut reader, &["sim", &file]);
                return (result(vec![text(&out_text(&o2))], o2.code != 0), Vec::new());
            }
            (result(content, o.code != 0), Vec::new())
        }
        "build" => {
            let dir = match arg("out_dir") {
                Some(d) if !d.is_empty() => d,
                _ => return (result(vec![text("`out_dir` is required")], true), Vec::new()),
            };
            let name = arg("name").unwrap_or_else(|| if source.is_some() { "design".into() } else { String::new() });
            let mut a = vec!["build", &file, "-o", &dir];
            if !name.is_empty() {
                a.push("--name");
                a.push(&name);
            }
            let o = run(&mut reader, &a);
            let mut t = out_text(&o);
            if let Some((_, rep)) = o.files.iter().find(|f| f.0.ends_with("report.txt")) {
                t.push('\n');
                t.push_str(&String::from_utf8_lossy(rep));
            }
            (result(vec![text(&t)], o.code != 0), o.files)
        }
        other => (result(vec![text(&format!("unknown tool '{}'", other))], true), Vec::new()),
    }
}

fn response(id: Json, body: Result<Json, (i64, String)>) -> String {
    let j = Json::obj().with("jsonrpc", "2.0").with("id", id);
    let j = match body {
        Ok(r) => j.with("result", r),
        Err((code, msg)) => j.with("error", Json::obj().with("code", code).with("message", msg)),
    };
    j.to_string_compact()
}

/// Handle one JSON-RPC message.
pub fn handle(line: &str, read: &mut dyn FnMut(&str) -> Result<String, String>) -> Reply {
    let none = Reply { line: None, files: Vec::new() };
    let line = line.trim();
    if line.is_empty() {
        return none;
    }
    let msg = match Json::parse(line) {
        Ok(m) => m,
        Err(e) => return Reply { line: Some(response(Json::Null, Err((-32700, format!("parse error: {}", e))))), files: Vec::new() },
    };
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("").to_string();
    let id = match msg.get("id") {
        Some(id) => id.clone(),
        None => return none, // notification (initialized, cancelled, ...)
    };
    let params = msg.get("params").cloned().unwrap_or(Json::obj());
    let mut files = Vec::new();
    let body = match method.as_str() {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("");
            let version = PROTOCOLS.iter().find(|p| **p == asked).copied().unwrap_or(PROTOCOLS[0]);
            Ok(Json::obj()
                .with("protocolVersion", version)
                .with("capabilities", Json::obj().with("tools", Json::obj().with("listChanged", false)))
                .with("serverInfo", Json::obj().with("name", crate::NAME).with("version", crate::VERSION))
                .with("instructions", INSTRUCTIONS))
        }
        "ping" => Ok(Json::obj()),
        "tools/list" => Ok(Json::obj().with("tools", tools())),
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            let args = params.get("arguments").cloned().unwrap_or(Json::obj());
            let (r, f) = call(&name, &args, read);
            files = f;
            Ok(r)
        }
        m => Err((-32601, format!("method not found: {}", m))),
    };
    Reply { line: Some(response(id, body)), files }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(line: &str) -> (Json, Vec<(String, Vec<u8>)>) {
        let mut read = |p: &str| -> Result<String, String> { Err(format!("no file {}", p)) };
        let r = handle(line, &mut read);
        (Json::parse(&r.line.expect("a response")).unwrap(), r.files)
    }

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn handshake_and_tool_list() {
        let (r, _) = ask(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{}}}"#);
        assert_eq!(r.get("result").unwrap().get("protocolVersion").unwrap().as_str(), Some("2024-11-05"));
        let mut read = |_: &str| -> Result<String, String> { Err(String::new()) };
        assert!(handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, &mut read).line.is_none());
        let (r, _) = ask(r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#);
        let tools = r.get("result").unwrap().get("tools").unwrap().as_arr().unwrap();
        assert_eq!(tools.len(), 5);
        let (r, _) = ask(r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#);
        assert_eq!(r.get("error").unwrap().get("code").unwrap().as_f64(), Some(-32601.0));
    }

    #[test]
    fn tools_work_on_source_text() {
        let src = r#"V1 = V(5)\nR1 = R(1k)\nR2 = R(1k)\nJ1 = Header(1x2)\nJ1.1 ~ IN\nJ1.2 ~ GND\nIN ~ V1 ~ GND\nIN ~ R1 ~ MID ~ R2 ~ GND\nboard 20x15\nsim op\nprobe MID"#;
        let (r, _) = ask(&format!(r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"check","arguments":{{"source":"{}"}}}}}}"#, src));
        let res = r.get("result").unwrap();
        assert_eq!(res.get("isError").unwrap().as_bool(), Some(false), "{:?}", res);
        let (r, _) = ask(&format!(r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"simulate","arguments":{{"source":"{}"}}}}}}"#, src));
        let t = r.get("result").unwrap().get("content").unwrap().as_arr().unwrap()[0].get("text").unwrap().as_str().unwrap().to_string();
        assert!(t.contains("V(MID)") && t.contains("2.5V"), "{}", t);
        let (r, _) =
            ask(&format!(r#"{{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{{"name":"render","arguments":{{"source":"{}","view":"board"}}}}}}"#, src));
        let content = r.get("result").unwrap().get("content").unwrap().as_arr().unwrap().clone();
        assert_eq!(content[1].get("mimeType").unwrap().as_str(), Some("image/png"));
        let (r, files) =
            ask(&format!(r#"{{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{{"name":"build","arguments":{{"source":"{}","out_dir":"o"}}}}}}"#, src));
        assert_eq!(r.get("result").unwrap().get("isError").unwrap().as_bool(), Some(false));
        assert!(files.iter().any(|f| f.0.ends_with("design-F_Cu.gbr")), "{:?}", files.iter().map(|f| &f.0).collect::<Vec<_>>());
        // a broken script reports the error with its position
        let (r, _) = ask(r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"check","arguments":{"source":"R1 = R(10k\n"}}}"#);
        let res = r.get("result").unwrap();
        assert_eq!(res.get("isError").unwrap().as_bool(), Some(true));
        assert!(res.get("content").unwrap().as_arr().unwrap()[0].get("text").unwrap().as_str().unwrap().contains(": error E010:"));
    }
}
