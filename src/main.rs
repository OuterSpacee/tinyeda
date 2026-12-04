//! Native entry point: does the file and stdio I/O around the pure library.

use std::io::{Read, Write};
use std::path::Path;

fn read_input(path: &str) -> Result<String, String> {
    if path == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
        return Ok(s);
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

fn write_file(path: &str, data: &[u8]) -> Result<(), String> {
    let p = Path::new(path);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {}", parent.display(), e))?;
        }
    }
    std::fs::write(p, data).map_err(|e| format!("{}: {}", path, e))
}

/// MCP server: one JSON-RPC message per line on stdin, one response per line on stdout.
fn mcp() {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut reader = |p: &str| read_input(p);
    let mut line = String::new();
    loop {
        line.clear();
        match stdin.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let reply = tinyeda::mcp::handle(&line, &mut reader);
        for (path, data) in &reply.files {
            if let Err(e) = write_file(path, data) {
                eprintln!("tinyeda mcp: cannot write {}", e);
            }
        }
        if let Some(r) = reply.line {
            let _ = stdout.write_all(r.as_bytes());
            let _ = stdout.write_all(
                b"
",
            );
            let _ = stdout.flush();
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|s| s.as_str()) == Some("mcp") {
        mcp();
        return;
    }
    let mut reader = |p: &str| read_input(p);
    let out = tinyeda::cli::run(&args, &mut reader);
    let mut code = out.code;
    for (path, data) in &out.files {
        if let Err(e) = write_file(path, data) {
            eprintln!("error: cannot write {}", e);
            code = 2;
        }
    }
    if !out.stdout.is_empty() {
        let _ = std::io::stdout().write_all(out.stdout.as_bytes());
    }
    if !out.stderr.is_empty() {
        let _ = std::io::stderr().write_all(out.stderr.as_bytes());
    }
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}
