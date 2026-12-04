//! WebAssembly entry points with a plain C ABI, so any host can call them without generated glue.
//!
//! Protocol: the host allocates a buffer with `te_alloc`, writes a UTF-8 JSON request into it and
//! calls `te_run` (CLI) or `te_mcp` (one MCP message). The call returns the byte length of a UTF-8
//! JSON reply that the host reads from `te_out_ptr()`. The host frees the request with `te_free`.
//!
//! `te_run` request:  {"args": ["board", "x.eda", "-o", "b.png"], "files": {"x.eda": "..."}}
//! `te_mcp` request:  {"line": "<json-rpc message>", "files": {"path.eda": "..."}}
//! reply:             {"code": 0, "stdout": "...", "stderr": "...", "files": [{"path": "...", "base64": "..."}]}
//! (`te_mcp` replies carry "line" instead of stdout/stderr/code.)
//!
//! The module does no I/O: input files come in the request, output files go back in the reply.

use std::cell::RefCell;
use tinyeda::json::Json;

thread_local! {
    static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Allocate `len` bytes for the host to write into.
#[no_mangle]
pub extern "C" fn te_alloc(len: usize) -> *mut u8 {
    let mut v: Vec<u8> = Vec::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// Free a buffer from `te_alloc`.
///
/// # Safety
/// `ptr` and `len` must come from one `te_alloc` call and the buffer must not be used again.
#[no_mangle]
pub unsafe extern "C" fn te_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        drop(Vec::from_raw_parts(ptr, 0, len.max(1)));
    }
}

/// Pointer to the last reply.
#[no_mangle]
pub extern "C" fn te_out_ptr() -> *const u8 {
    OUT.with(|o| o.borrow().as_ptr())
}

fn input(ptr: *const u8, len: usize) -> Result<Json, String> {
    // SAFETY: the host wrote `len` bytes at `ptr` (from te_alloc) before the call
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let s = std::str::from_utf8(bytes).map_err(|_| "request is not UTF-8".to_string())?;
    Json::parse(s)
}

fn reply(j: Json) -> usize {
    let s = j.to_string_compact().into_bytes();
    let n = s.len();
    OUT.with(|o| *o.borrow_mut() = s);
    n
}

fn files_of(req: &Json) -> Vec<(String, String)> {
    match req.get("files") {
        Some(Json::Obj(m)) => m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect(),
        _ => Vec::new(),
    }
}

fn reader(files: Vec<(String, String)>) -> impl FnMut(&str) -> Result<String, String> {
    move |p: &str| files.iter().find(|f| f.0 == p).map(|f| f.1.clone()).ok_or_else(|| "file not provided to the WebAssembly module".to_string())
}

fn files_json(files: &[(String, Vec<u8>)]) -> Json {
    Json::Arr(files.iter().map(|(p, d)| Json::obj().with("path", p.as_str()).with("base64", tinyeda::mcp::base64(d))).collect())
}

/// Run a CLI command. Returns the reply length.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn te_run(ptr: *const u8, len: usize) -> usize {
    let req = match input(ptr, len) {
        Ok(r) => r,
        Err(e) => {
            return reply(Json::obj().with("code", 2i64).with("stdout", "").with("stderr", format!("bad request: {}\n", e)).with("files", Json::Arr(vec![])))
        }
    };
    let args: Vec<String> =
        req.get("args").and_then(|a| a.as_arr()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let mut read = reader(files_of(&req));
    let out = tinyeda::cli::run(&args, &mut read);
    reply(Json::obj().with("code", out.code as i64).with("stdout", out.stdout).with("stderr", out.stderr).with("files", files_json(&out.files)))
}

/// Handle one MCP JSON-RPC message. Returns the reply length.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn te_mcp(ptr: *const u8, len: usize) -> usize {
    let req = match input(ptr, len) {
        Ok(r) => r,
        Err(_) => Json::obj(),
    };
    let line = req.get("line").and_then(|l| l.as_str()).unwrap_or("").to_string();
    let mut read = reader(files_of(&req));
    let r = tinyeda::mcp::handle(&line, &mut read);
    let l = match r.line {
        Some(s) => Json::Str(s),
        None => Json::Null,
    };
    reply(Json::obj().with("line", l).with("files", files_json(&r.files)))
}
