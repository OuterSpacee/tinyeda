//! Diagnostics with line/column, cause and a fix hint.

use crate::json::Json;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span {
    pub line: u32,
    pub col: u32,
}

impl Span {
    pub fn new(line: u32, col: u32) -> Span {
        Span { line, col }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diag {
    pub sev: Severity,
    pub code: &'static str,
    pub msg: String,
    pub span: Span,
    pub hint: String,
}

impl Diag {
    pub fn error(code: &'static str, span: Span, msg: impl Into<String>, hint: impl Into<String>) -> Diag {
        Diag { sev: Severity::Error, code, msg: msg.into(), span, hint: hint.into() }
    }
    pub fn warn(code: &'static str, span: Span, msg: impl Into<String>, hint: impl Into<String>) -> Diag {
        Diag { sev: Severity::Warning, code, msg: msg.into(), span, hint: hint.into() }
    }
    pub fn render(&self) -> String {
        let mut s = format!("{}:{}: {} {}: {}", self.span.line, self.span.col, self.sev.as_str(), self.code, self.msg);
        if !self.hint.is_empty() {
            s.push_str("\n  fix: ");
            s.push_str(&self.hint);
        }
        s
    }
    pub fn to_json(&self) -> Json {
        Json::obj()
            .with("severity", self.sev.as_str())
            .with("code", self.code)
            .with("line", self.span.line)
            .with("col", self.span.col)
            .with("message", self.msg.as_str())
            .with("fix", self.hint.as_str())
    }
}

pub fn has_errors(d: &[Diag]) -> bool {
    d.iter().any(|x| x.sev == Severity::Error)
}

pub fn count(d: &[Diag], s: Severity) -> usize {
    d.iter().filter(|x| x.sev == s).count()
}
