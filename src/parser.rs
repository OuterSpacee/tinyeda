//! Lexer and parser for the circuit language. Produces an AST; elaboration lives in `elab.rs`.

use crate::diag::{Diag, Span};
use crate::units::{parse_value, Unit};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Num(String),
    Str(String),
    Pin(String),
    Sym(char),
    DotDot,
    Newline,
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub t: Tok,
    pub span: Span,
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}
fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

pub fn lex(src: &str) -> Result<Vec<Token>, Diag> {
    let chars: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    let mut line = 1u32;
    let mut col = 1u32;
    let n = chars.len();
    // Track nesting of () and [] where newlines are insignificant.
    let mut paren = 0i32;
    macro_rules! adv {
        () => {{
            if chars[i] == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
            i += 1;
        }};
    }
    while i < n {
        let c = chars[i];
        let span = Span::new(line, col);
        if c == '\n' {
            if paren == 0 {
                toks.push(Token { t: Tok::Newline, span });
            }
            adv!();
            continue;
        }
        if c == ' ' || c == '\t' || c == '\r' || c == '\u{feff}' {
            adv!();
            continue;
        }
        if c == '#' || (c == '/' && i + 1 < n && chars[i + 1] == '/') {
            while i < n && chars[i] != '\n' {
                adv!();
            }
            continue;
        }
        if c == ';' {
            if paren == 0 {
                toks.push(Token { t: Tok::Newline, span });
            }
            adv!();
            continue;
        }
        if c == '"' {
            adv!();
            let mut s = String::new();
            loop {
                if i >= n || chars[i] == '\n' {
                    return Err(Diag::error("E001", span, "unterminated string", "close the string with \""));
                }
                if chars[i] == '\\' && i + 1 < n {
                    adv!();
                    s.push(chars[i]);
                    adv!();
                    continue;
                }
                if chars[i] == '"' {
                    adv!();
                    break;
                }
                s.push(chars[i]);
                adv!();
            }
            toks.push(Token { t: Tok::Str(s), span });
            continue;
        }
        if c == '.' {
            if i + 1 < n && chars[i + 1] == '.' {
                adv!();
                adv!();
                toks.push(Token { t: Tok::DotDot, span });
                continue;
            }
            // pin reference after an identifier or ']'
            let prev_ok = matches!(toks.last().map(|t| &t.t), Some(Tok::Ident(_)) | Some(Tok::Sym(']')));
            if prev_ok && i + 1 < n && (chars[i + 1].is_ascii_alphanumeric() || chars[i + 1] == '_') {
                adv!();
                let mut s = String::new();
                while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '+' || chars[i] == '#' || (chars[i] == '-' && !s.is_empty()))
                {
                    s.push(chars[i]);
                    adv!();
                }
                toks.push(Token { t: Tok::Pin(s), span });
                continue;
            }
            return Err(Diag::error("E002", span, "unexpected '.'", "a '.' must join a part and a pin, like U1.VCC, or start a range like [0..7]"));
        }
        if c.is_ascii_digit() {
            let mut s = String::new();
            while i < n {
                let ch = chars[i];
                if ch == '.' {
                    if i + 1 < n && chars[i + 1] == '.' {
                        break;
                    }
                    if i + 1 < n && chars[i + 1].is_ascii_digit() {
                        s.push(ch);
                        adv!();
                        continue;
                    }
                    break;
                }
                if (ch == '-' || ch == '+')
                    && (s.ends_with('e') || s.ends_with('E'))
                    && s[..s.len() - 1].chars().all(|c| c.is_ascii_digit() || c == '.')
                    && i + 1 < n
                    && chars[i + 1].is_ascii_digit()
                {
                    s.push(ch);
                    adv!();
                    continue;
                }
                if ch.is_ascii_alphanumeric() || ch == 'µ' || ch == 'Ω' || ch == '%' || ch == '_' {
                    s.push(ch);
                    adv!();
                    continue;
                }
                break;
            }
            toks.push(Token { t: Tok::Num(s), span });
            continue;
        }
        if is_ident_start(c) {
            let mut s = String::new();
            while i < n {
                let ch = chars[i];
                if is_ident_char(ch) {
                    s.push(ch);
                    adv!();
                    continue;
                }
                // SOIC-8, SOT-23-5, USB-C: dash allowed inside all-caps words
                if ch == '-'
                    && !s.is_empty()
                    && s.chars().next().unwrap().is_ascii_uppercase()
                    && !s.chars().any(|c| c.is_ascii_lowercase())
                    && i + 1 < n
                    && (chars[i + 1].is_ascii_digit() || chars[i + 1].is_ascii_uppercase())
                {
                    s.push(ch);
                    adv!();
                    continue;
                }
                break;
            }
            toks.push(Token { t: Tok::Ident(s), span });
            continue;
        }
        if c == 'µ' {
            // allow µ only inside numbers
            return Err(Diag::error("E003", span, "unexpected 'µ'", "write the value as 4.7u or 4.7µ directly after the number"));
        }
        match c {
            '(' | '[' => paren += 1,
            ')' | ']' => paren -= 1,
            _ => {}
        }
        if "=~,()[]{}+-*/^:@<>".contains(c) {
            toks.push(Token { t: Tok::Sym(c), span });
            adv!();
            continue;
        }
        return Err(Diag::error("E004", span, format!("unexpected character '{}'", c), "remove it or put it inside a \"string\""));
    }
    toks.push(Token { t: Tok::Newline, span: Span::new(line, col) });
    toks.push(Token { t: Tok::Eof, span: Span::new(line, col) });
    Ok(toks)
}

// ---------------------------------------------------------------- AST

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num { v: Option<f64>, unit: Option<Unit>, raw: String, span: Span },
    Word { name: String, span: Span },
    Str { s: String, span: Span },
    Neg(Box<Expr>),
    Bin { op: char, a: Box<Expr>, b: Box<Expr>, span: Span },
    Call { f: String, args: Vec<Expr>, span: Span },
    Tuple { items: Vec<Expr>, span: Span },
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Expr::Num { span, .. } | Expr::Word { span, .. } | Expr::Str { span, .. } => *span,
            Expr::Bin { span, .. } | Expr::Call { span, .. } | Expr::Tuple { span, .. } => *span,
            Expr::Neg(e) => e.span(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub key: Option<String>,
    pub val: Expr,
}

/// A connection endpoint: `GND`, `D[0..7]`, `U1.VCC`, `U1.PA[0..3]`, `R[1..4]`, `R[1..4].2`, `R1`.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub range: Option<(i64, i64)>,
    pub pin: Option<String>,
    pub pin_range: Option<(i64, i64)>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlaceKind {
    At { x: Expr, y: Expr, rot: Option<Expr> },
    Rel { rel: String, other: Item, gap: Option<Expr> },
    Edge { side: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Board {
        args: Vec<Arg>,
        span: Span,
    },
    Rules {
        args: Vec<Arg>,
        span: Span,
    },
    Title {
        text: String,
        span: Span,
    },
    Let {
        name: String,
        val: Expr,
        span: Span,
    },
    Net {
        names: Vec<Item>,
        args: Vec<Arg>,
        span: Span,
    },
    Inst {
        target: Item,
        ty: String,
        args: Vec<Arg>,
        span: Span,
    },
    Def {
        name: String,
        ty: String,
        args: Vec<Arg>,
        span: Span,
    },
    Module {
        name: String,
        params: Vec<(String, Option<Expr>, Span)>,
        body: Vec<Stmt>,
        span: Span,
    },
    /// groups: (items, is_vector). `a, b` ties items together; `[a, b]` is a bus of separate signals.
    Chain {
        groups: Vec<(Vec<Item>, bool)>,
        span: Span,
    },
    Nc {
        items: Vec<Item>,
        span: Span,
    },
    Place {
        target: Item,
        kind: PlaceKind,
        span: Span,
    },
    Pour {
        args: Vec<Arg>,
        span: Span,
    },
    Sim {
        kind: String,
        args: Vec<Arg>,
        span: Span,
    },
    Probe {
        items: Vec<(Item, bool)>,
        span: Span,
    },
}

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
}

pub fn parse(src: &str) -> Result<Vec<Stmt>, Diag> {
    let toks = lex(src)?;
    let mut p = Parser { toks, pos: 0 };
    p.stmts(false)
}

const KEYWORDS: &[&str] = &["board", "rules", "title", "let", "net", "def", "module", "nc", "place", "pour", "sim", "probe"];

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].t
    }
    fn peek_at(&self, k: usize) -> &Tok {
        let i = (self.pos + k).min(self.toks.len() - 1);
        &self.toks[i].t
    }
    fn span(&self) -> Span {
        self.toks[self.pos].span
    }
    fn next(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn is_sym(&self, c: char) -> bool {
        matches!(self.peek(), Tok::Sym(x) if *x == c)
    }
    fn eat_sym(&mut self, c: char) -> bool {
        if self.is_sym(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect_sym(&mut self, c: char, what: &str) -> Result<(), Diag> {
        if self.eat_sym(c) {
            Ok(())
        } else {
            Err(self.err_here(&format!("expected '{}' {}", c, what), ""))
        }
    }
    fn err_here(&self, msg: &str, hint: &str) -> Diag {
        let found = match self.peek() {
            Tok::Ident(s) => format!("'{}'", s),
            Tok::Num(s) => format!("'{}'", s),
            Tok::Str(s) => format!("\"{}\"", s),
            Tok::Pin(s) => format!("'.{}'", s),
            Tok::Sym(c) => format!("'{}'", c),
            Tok::DotDot => "'..'".into(),
            Tok::Newline => "end of line".into(),
            Tok::Eof => "end of file".into(),
        };
        Diag::error("E010", self.span(), format!("{}, found {}", msg, found), hint)
    }
    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Tok::Newline) {
            self.pos += 1;
        }
    }
    fn end_stmt(&mut self) -> Result<(), Diag> {
        match self.peek() {
            Tok::Newline => {
                self.pos += 1;
                Ok(())
            }
            Tok::Eof => Ok(()),
            Tok::Sym('}') => Ok(()),
            _ => Err(self.err_here("expected end of statement", "put one statement per line")),
        }
    }
    fn ident(&mut self, what: &str) -> Result<(String, Span), Diag> {
        let sp = self.span();
        match self.peek().clone() {
            Tok::Ident(s) => {
                self.pos += 1;
                Ok((s, sp))
            }
            _ => Err(self.err_here(&format!("expected {}", what), "")),
        }
    }

    fn stmts(&mut self, in_block: bool) -> Result<Vec<Stmt>, Diag> {
        let mut out = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek() {
                Tok::Eof => {
                    if in_block {
                        return Err(self.err_here("expected '}' to close the module", "add a closing }"));
                    }
                    return Ok(out);
                }
                Tok::Sym('}') if in_block => return Ok(out),
                _ => {}
            }
            let s = self.stmt()?;
            out.push(s);
            self.end_stmt()?;
        }
    }

    fn stmt(&mut self) -> Result<Stmt, Diag> {
        let sp = self.span();
        let word = match self.peek().clone() {
            Tok::Ident(s) => s,
            Tok::Sym('[') => String::new(),
            _ => return Err(self.err_here(
                "expected a statement",
                "statements start with a keyword (board, net, let, module, place, sim...), a part like `R1 = R(10k)`, or a connection like `VCC ~ R1 ~ GND`",
            )),
        };
        // Assignment forms take precedence: `X = ...` where X may be a keyword-looking name.
        let is_assign = !word.is_empty() && matches!(self.peek_at(1), Tok::Sym('=')) || (matches!(self.peek_at(1), Tok::Sym('[')) && self.range_then_eq());
        if is_assign && !KEYWORDS.contains(&word.as_str()) {
            return self.inst();
        }
        match word.as_str() {
            "board" => {
                self.pos += 1;
                Ok(Stmt::Board { args: self.args_bare()?, span: sp })
            }
            "rules" => {
                self.pos += 1;
                Ok(Stmt::Rules { args: self.args_bare()?, span: sp })
            }
            "pour" => {
                self.pos += 1;
                Ok(Stmt::Pour { args: self.args_bare()?, span: sp })
            }
            "title" => {
                self.pos += 1;
                match self.next().t {
                    Tok::Str(s) => Ok(Stmt::Title { text: s, span: sp }),
                    _ => Err(Diag::error("E011", sp, "title needs a quoted string", "title \"My board\"")),
                }
            }
            "let" => {
                self.pos += 1;
                let (name, _) = self.ident("a parameter name after let")?;
                self.expect_sym('=', "after the parameter name")?;
                let val = self.expr()?;
                Ok(Stmt::Let { name, val, span: sp })
            }
            "net" => {
                self.pos += 1;
                let mut names = Vec::new();
                while let Tok::Ident(_) = self.peek() {
                    if matches!(self.peek_at(1), Tok::Sym('=')) {
                        break;
                    }
                    names.push(self.item()?);
                    self.eat_sym(',');
                }
                if names.is_empty() {
                    return Err(self.err_here("expected a net name after net", "net VCC volt=5"));
                }
                let args = self.args_bare()?;
                Ok(Stmt::Net { names, args, span: sp })
            }
            "def" => {
                self.pos += 1;
                let (name, _) = self.ident("a type name after def")?;
                self.expect_sym('=', "after the type name")?;
                let (ty, _) = self.ident("a base part type")?;
                let args = if self.is_sym('(') { self.call_args()? } else { Vec::new() };
                Ok(Stmt::Def { name, ty, args, span: sp })
            }
            "module" => {
                self.pos += 1;
                let (name, _) = self.ident("a module name")?;
                self.expect_sym('(', "after the module name")?;
                let mut params = Vec::new();
                while !self.is_sym(')') {
                    let (p, psp) = self.ident("a port or parameter name")?;
                    let def = if self.eat_sym('=') { Some(self.expr()?) } else { None };
                    params.push((p, def, psp));
                    if !self.eat_sym(',') {
                        break;
                    }
                }
                self.expect_sym(')', "to close the module header")?;
                self.skip_newlines();
                self.expect_sym('{', "to start the module body")?;
                let body = self.stmts(true)?;
                self.expect_sym('}', "to close the module body")?;
                Ok(Stmt::Module { name, params, body, span: sp })
            }
            "nc" => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    items.push(self.item()?);
                    if !self.eat_sym(',') && !matches!(self.peek(), Tok::Ident(_)) {
                        break;
                    }
                }
                Ok(Stmt::Nc { items, span: sp })
            }
            "probe" => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    // I(R1) is a current probe, V(NET) or NET is a voltage probe
                    if let (Tok::Ident(f), Tok::Sym('(')) = (self.peek().clone(), self.peek_at(1).clone()) {
                        if f == "I" || f == "V" {
                            self.pos += 2;
                            let it = self.item()?;
                            self.expect_sym(')', "to close the probe")?;
                            items.push((it, f == "I"));
                            self.eat_sym(',');
                            continue;
                        }
                    }
                    if let Tok::Ident(_) = self.peek() {
                        items.push((self.item()?, false));
                        self.eat_sym(',');
                        continue;
                    }
                    break;
                }
                if items.is_empty() {
                    return Err(self.err_here("expected nets to probe", "probe OUT I(R1)"));
                }
                Ok(Stmt::Probe { items, span: sp })
            }
            "sim" => {
                self.pos += 1;
                let (kind, _) = self.ident("an analysis after sim (op or tran)")?;
                let args = self.args_bare()?;
                Ok(Stmt::Sim { kind, args, span: sp })
            }
            "place" => {
                self.pos += 1;
                let target = self.item()?;
                let (kw, ksp) = self.ident("at, near, edge, right_of, left_of, above or below")?;
                let kind = match kw.as_str() {
                    "at" => {
                        let x = self.expr()?;
                        self.eat_sym(',');
                        let y = self.expr()?;
                        let mut rot = None;
                        if let Tok::Ident(r) = self.peek() {
                            if r == "rot" {
                                self.pos += 1;
                                self.eat_sym('=');
                                rot = Some(self.expr()?);
                            }
                        }
                        PlaceKind::At { x, y, rot }
                    }
                    "near" | "right_of" | "left_of" | "above" | "below" => {
                        let other = self.item()?;
                        let mut gap = None;
                        if let Tok::Ident(g) = self.peek() {
                            if g == "gap" {
                                self.pos += 1;
                                self.eat_sym('=');
                                gap = Some(self.expr()?);
                            }
                        }
                        PlaceKind::Rel { rel: kw, other, gap }
                    }
                    "edge" => {
                        let (side, _) = self.ident("left, right, top or bottom")?;
                        PlaceKind::Edge { side }
                    }
                    _ => {
                        return Err(Diag::error(
                            "E012",
                            ksp,
                            format!("unknown placement '{}'", kw),
                            "use: place U1 at 10 5 rot 90 | place C1 near U1 | place R1 right_of U1 gap 2 | place J1 edge left",
                        ))
                    }
                };
                Ok(Stmt::Place { target, kind, span: sp })
            }
            _ => {
                // connection chain
                let mut groups = Vec::new();
                loop {
                    if self.eat_sym('[') {
                        let mut g = Vec::new();
                        while !self.is_sym(']') {
                            g.push(self.item()?);
                            if !self.eat_sym(',') {
                                break;
                            }
                        }
                        self.expect_sym(']', "to close the signal list")?;
                        if g.is_empty() {
                            return Err(Diag::error("E018", sp, "empty signal list", "[U1.QA, U1.QB] ~ R[1..2]"));
                        }
                        groups.push((g, true));
                    } else {
                        let mut g = vec![self.item()?];
                        while self.eat_sym(',') {
                            self.skip_newlines();
                            g.push(self.item()?);
                        }
                        groups.push((g, false));
                    }
                    if self.eat_sym('~') {
                        self.skip_newlines();
                        continue;
                    }
                    break;
                }
                if groups.len() < 2 {
                    return Err(Diag::error(
                        "E013",
                        sp,
                        format!("'{}' is not a statement", word),
                        "connect with ~ (VCC ~ R1 ~ LED1 ~ GND) or declare a part (R1 = R(10k))",
                    ));
                }
                Ok(Stmt::Chain { groups, span: sp })
            }
        }
    }

    fn range_then_eq(&self) -> bool {
        // NAME [ a .. b ] =
        let mut k = 1;
        loop {
            match self.peek_at(k) {
                Tok::Sym(']') => return matches!(self.peek_at(k + 1), Tok::Sym('=')),
                Tok::Newline | Tok::Eof => return false,
                _ => k += 1,
            }
            if k > 8 {
                return false;
            }
        }
    }

    fn inst(&mut self) -> Result<Stmt, Diag> {
        let sp = self.span();
        let target = self.item()?;
        self.expect_sym('=', "after the reference")?;
        let (ty, _) = self.ident("a part type or module name, like R or NE555")?;
        let args = if self.is_sym('(') { self.call_args()? } else { Vec::new() };
        Ok(Stmt::Inst { target, ty, args, span: sp })
    }

    fn int_range(&mut self) -> Result<(i64, i64), Diag> {
        let sp = self.span();
        let a = self.int()?;
        if !matches!(self.peek(), Tok::DotDot) {
            return Err(Diag::error("E014", sp, "expected a range like [0..7]", "write ranges as [first..last]"));
        }
        self.pos += 1;
        let b = self.int()?;
        self.expect_sym(']', "to close the range")?;
        if (b - a).abs() > 1024 {
            return Err(Diag::error("E015", sp, "range too large", "ranges are limited to 1024 elements"));
        }
        Ok((a, b))
    }
    fn int(&mut self) -> Result<i64, Diag> {
        let sp = self.span();
        match self.next().t {
            Tok::Num(s) => s.parse::<i64>().map_err(|_| Diag::error("E016", sp, format!("'{}' is not an integer", s), "")),
            _ => Err(Diag::error("E016", sp, "expected an integer", "")),
        }
    }

    fn item(&mut self) -> Result<Item, Diag> {
        let sp = self.span();
        let name = match self.peek().clone() {
            Tok::Ident(s) => {
                self.pos += 1;
                s
            }
            Tok::Num(s) => {
                return Err(Diag::error("E017", sp, format!("expected a net or part name, found number '{}'", s), "net and part names start with a letter"))
            }
            _ => return Err(self.err_here("expected a net, part or pin", "")),
        };
        let mut it = Item { name, range: None, pin: None, pin_range: None, span: sp };
        if self.is_sym('[') {
            self.pos += 1;
            it.range = Some(self.int_range()?);
        }
        if let Tok::Pin(p) = self.peek().clone() {
            self.pos += 1;
            it.pin = Some(p);
            if self.is_sym('[') {
                self.pos += 1;
                it.pin_range = Some(self.int_range()?);
            }
        }
        Ok(it)
    }

    /// Arguments without parentheses until end of line: `50x30 corner=2`.
    fn args_bare(&mut self) -> Result<Vec<Arg>, Diag> {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                Tok::Newline | Tok::Eof | Tok::Sym('}') => break,
                _ => {}
            }
            out.push(self.arg()?);
            self.eat_sym(',');
        }
        Ok(out)
    }

    fn call_args(&mut self) -> Result<Vec<Arg>, Diag> {
        let open = self.span();
        self.expect_sym('(', "")?;
        let mut out = Vec::new();
        // an unclosed '(' swallows the following lines: report it where it was opened
        let unclosed = |mut e: Diag| -> Diag {
            if e.span.line != open.line {
                e.msg = format!("this '(' is never closed (reading went on to line {})", e.span.line);
                e.hint = format!("add ')' at the end of line {}", open.line);
                e.span = open;
            }
            e
        };
        while !self.is_sym(')') {
            out.push(self.arg().map_err(unclosed)?);
            if !self.eat_sym(',') {
                break;
            }
        }
        self.expect_sym(')', "to close the argument list").map_err(unclosed)?;
        Ok(out)
    }

    fn arg(&mut self) -> Result<Arg, Diag> {
        if let (Tok::Ident(k), Tok::Sym('=')) = (self.peek().clone(), self.peek_at(1).clone()) {
            self.pos += 2;
            let val = self.expr()?;
            return Ok(Arg { key: Some(k), val });
        }
        Ok(Arg { key: None, val: self.expr()? })
    }

    pub fn expr(&mut self) -> Result<Expr, Diag> {
        self.add()
    }
    fn add(&mut self) -> Result<Expr, Diag> {
        let mut a = self.mul()?;
        loop {
            let sp = self.span();
            let op = match self.peek() {
                Tok::Sym('+') => '+',
                Tok::Sym('-') => '-',
                _ => return Ok(a),
            };
            self.pos += 1;
            let b = self.mul()?;
            a = Expr::Bin { op, a: Box::new(a), b: Box::new(b), span: sp };
        }
    }
    fn mul(&mut self) -> Result<Expr, Diag> {
        let mut a = self.unary()?;
        loop {
            let sp = self.span();
            let op = match self.peek() {
                Tok::Sym('*') => '*',
                Tok::Sym('/') => '/',
                _ => return Ok(a),
            };
            self.pos += 1;
            let b = self.unary()?;
            a = Expr::Bin { op, a: Box::new(a), b: Box::new(b), span: sp };
        }
    }
    fn unary(&mut self) -> Result<Expr, Diag> {
        if self.eat_sym('-') {
            let e = self.unary()?;
            return Ok(Expr::Neg(Box::new(e)));
        }
        if self.eat_sym('+') {
            return self.unary();
        }
        self.pow()
    }
    fn pow(&mut self) -> Result<Expr, Diag> {
        let a = self.atom()?;
        let sp = self.span();
        if self.eat_sym('^') {
            let b = self.unary()?;
            return Ok(Expr::Bin { op: '^', a: Box::new(a), b: Box::new(b), span: sp });
        }
        Ok(a)
    }
    fn atom(&mut self) -> Result<Expr, Diag> {
        let sp = self.span();
        match self.peek().clone() {
            Tok::Num(raw) => {
                self.pos += 1;
                let (v, unit) = match parse_value(&raw) {
                    Some((v, u)) => (Some(v), u),
                    None => (None, None),
                };
                Ok(Expr::Num { v, unit, raw, span: sp })
            }
            Tok::Str(s) => {
                self.pos += 1;
                Ok(Expr::Str { s, span: sp })
            }
            Tok::Ident(name) => {
                self.pos += 1;
                if self.is_sym('(') {
                    self.pos += 1;
                    let mut args = Vec::new();
                    while !self.is_sym(')') {
                        args.push(self.expr()?);
                        if !self.eat_sym(',') {
                            break;
                        }
                    }
                    self.expect_sym(')', "to close the function call")?;
                    return Ok(Expr::Call { f: name, args, span: sp });
                }
                // allow pin-like words in arguments, e.g. a module port bound to U1.OUT
                if let Tok::Pin(p) = self.peek().clone() {
                    self.pos += 1;
                    return Ok(Expr::Word { name: format!("{}.{}", name, p), span: sp });
                }
                Ok(Expr::Word { name, span: sp })
            }
            Tok::Sym('(') => {
                self.pos += 1;
                let e = self.expr()?;
                if self.eat_sym(',') {
                    let mut items = vec![e];
                    while !self.is_sym(')') {
                        items.push(self.expr()?);
                        if !self.eat_sym(',') {
                            break;
                        }
                    }
                    self.expect_sym(')', "to close the tuple")?;
                    return Ok(Expr::Tuple { items, span: sp });
                }
                self.expect_sym(')', "to close the parenthesis")?;
                Ok(e)
            }
            _ => Err(self.err_here("expected a value", "values look like 10k, 4.7u, 3.3V, a name, or (expression)")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lexes_packages_and_values() {
        let t = lex("U1 = NE555(SOIC-8) R1 = R(4k7, 0805) J1 = Header(1x8)").unwrap();
        let ids: Vec<String> = t
            .iter()
            .filter_map(|t| match &t.t {
                Tok::Ident(s) | Tok::Num(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert!(ids.contains(&"SOIC-8".to_string()));
        assert!(ids.contains(&"4k7".to_string()));
        assert!(ids.contains(&"0805".to_string()));
        assert!(ids.contains(&"1x8".to_string()));
    }
    #[test]
    fn parses_chain_with_groups() {
        let s = parse("VCC ~ C1, C2 ~ GND\nU1.IN- ~ R1.2").unwrap();
        assert_eq!(s.len(), 2);
        match &s[0] {
            Stmt::Chain { groups, .. } => {
                assert_eq!(groups.len(), 3);
                assert_eq!(groups[1].0.len(), 2);
            }
            _ => panic!(),
        }
        match &s[1] {
            Stmt::Chain { groups, .. } => assert_eq!(groups[0].0[0].pin.as_deref(), Some("IN-")),
            _ => panic!(),
        }
    }
    #[test]
    fn parses_ranges_and_modules() {
        let src = "module Div(top, out, bot, r1=10k) {\n RA = R(r1)\n top ~ RA ~ out\n}\nR[1..8] = R(330)\nD[0..7] ~ R[1..8] ~ GND";
        let s = parse(src).unwrap();
        assert_eq!(s.len(), 3);
        match &s[1] {
            Stmt::Inst { target, .. } => assert_eq!(target.range, Some((1, 8))),
            _ => panic!(),
        }
    }
    #[test]
    fn exponent_numbers() {
        let s = parse("let a = 1e-3*2").unwrap();
        match &s[0] {
            Stmt::Let { val: Expr::Bin { a, .. }, .. } => match a.as_ref() {
                Expr::Num { v, .. } => assert!((v.unwrap() - 1e-3).abs() < 1e-12),
                _ => panic!(),
            },
            _ => panic!(),
        }
    }
    #[test]
    fn error_has_position() {
        // an unclosed '(' is reported where it opened, with the fix
        let e = parse("R1 = R(10k\nC1 = C(1u)").unwrap_err();
        assert_eq!((e.span.line, e.span.col), (1, 7));
        assert!(e.hint.contains("line 1"), "{}", e.hint);
        let e = parse("R1 = R(10k))").unwrap_err();
        assert_eq!(e.span.line, 1);
    }
}
