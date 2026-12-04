//! Engineering values with SI prefixes: `10k`, `4k7`, `100nF`, `2R2`, `5V`, `16MHz`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Ohm,
    Farad,
    Henry,
    Volt,
    Amp,
    Hertz,
    Second,
    Watt,
    Percent,
    Meter,
}

impl Unit {
    pub fn symbol(self) -> &'static str {
        match self {
            Unit::Ohm => "",
            Unit::Farad => "F",
            Unit::Henry => "H",
            Unit::Volt => "V",
            Unit::Amp => "A",
            Unit::Hertz => "Hz",
            Unit::Second => "s",
            Unit::Watt => "W",
            Unit::Percent => "%",
            Unit::Meter => "m",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Unit::Ohm => "ohm",
            Unit::Farad => "farad",
            Unit::Henry => "henry",
            Unit::Volt => "volt",
            Unit::Amp => "amp",
            Unit::Hertz => "hertz",
            Unit::Second => "second",
            Unit::Watt => "watt",
            Unit::Percent => "percent",
            Unit::Meter => "meter",
        }
    }
}

fn prefix_mult(c: char) -> Option<f64> {
    Some(match c {
        'f' => 1e-15,
        'p' => 1e-12,
        'n' => 1e-9,
        'u' | 'µ' | 'μ' => 1e-6,
        'm' => 1e-3,
        'k' | 'K' => 1e3,
        'M' => 1e6,
        'G' => 1e9,
        'T' => 1e12,
        _ => return None,
    })
}

fn unit_suffix(s: &str) -> Option<Unit> {
    Some(match s {
        "" => return None,
        "Ω" | "ohm" | "Ohm" | "ohms" | "R" | "r" => Unit::Ohm,
        "F" => Unit::Farad,
        "H" => Unit::Henry,
        "V" => Unit::Volt,
        "A" => Unit::Amp,
        "Hz" | "hz" => Unit::Hertz,
        "s" => Unit::Second,
        "W" => Unit::Watt,
        "%" => Unit::Percent,
        "mm" => Unit::Meter,
        _ => return None,
    })
}

/// Parse an engineering value. Returns the value in base units and the unit if one was written.
/// Accepts `10k`, `4k7` (4.7k), `2R2` (2.2 ohm), `100nF`, `4.7u`, `1e-3`, `5V`, `1.5mA`, `16MHz`, `1%`.
pub fn parse_value(raw: &str) -> Option<(f64, Option<Unit>)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut mant = String::new();
    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
        mant.push(chars[i]);
        i += 1;
    }
    if mant.is_empty() || mant == "." {
        return None;
    }
    // exponent
    if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
        let mut j = i + 1;
        let mut exp = String::new();
        if j < chars.len() && (chars[j] == '-' || chars[j] == '+') {
            exp.push(chars[j]);
            j += 1;
        }
        let start = j;
        while j < chars.len() && chars[j].is_ascii_digit() {
            exp.push(chars[j]);
            j += 1;
        }
        if j > start {
            mant.push('e');
            mant.push_str(&exp);
            i = j;
        }
    }
    let mut v: f64 = mant.parse().ok()?;
    let rest: String = chars[i..].iter().collect();
    let mut unit = None;
    if !rest.is_empty() {
        let rc: Vec<char> = rest.chars().collect();
        // "Meg" SPICE style
        let (mult, after): (f64, String) = if rest.starts_with("Meg") || rest.starts_with("meg") {
            (1e6, rest[3..].to_string())
        } else if let Some(m) = prefix_mult(rc[0]) {
            // "m" alone could be meters in "mm"; "mm" is handled as a unit below.
            if rest == "mm" {
                (1.0, rest.clone())
            } else if rc.len() > 1 && rc[1].is_ascii_digit() && !mant.contains('.') && !mant.contains('e') {
                // 4k7 notation: prefix used as decimal point
                let frac: String = rc[1..].iter().take_while(|c| c.is_ascii_digit()).collect();
                let tail: String = rc[1 + frac.len()..].iter().collect();
                let whole: f64 = format!("{}.{}", mant, frac).parse().ok()?;
                v = whole;
                (m, tail)
            } else {
                (m, rc[1..].iter().collect())
            }
        } else if (rc[0] == 'R' || rc[0] == 'r') && rc.len() > 1 && rc[1].is_ascii_digit() && !mant.contains('.') {
            // 2R2 notation
            let frac: String = rc[1..].iter().take_while(|c| c.is_ascii_digit()).collect();
            let tail: String = rc[1 + frac.len()..].iter().collect();
            v = format!("{}.{}", mant, frac).parse().ok()?;
            if !tail.is_empty() {
                return None;
            }
            unit = Some(Unit::Ohm);
            (1.0, String::new())
        } else {
            (1.0, rest.clone())
        };
        v *= mult;
        if !after.is_empty() {
            unit = Some(unit_suffix(&after)?);
        }
        if unit == Some(Unit::Percent) {
            v /= 100.0;
        }
    }
    if neg {
        v = -v;
    }
    if !v.is_finite() {
        return None;
    }
    Some((v, unit))
}

/// Format a value with an SI prefix and up to 3 significant digits: 4700 -> "4.7k".
pub fn fmt_si(v: f64, unit: &str) -> String {
    if v == 0.0 {
        return format!("0{}", unit);
    }
    if !v.is_finite() {
        return format!("{}{}", v, unit);
    }
    let a = v.abs();
    let prefixes = [(1e12, "T"), (1e9, "G"), (1e6, "M"), (1e3, "k"), (1.0, ""), (1e-3, "m"), (1e-6, "u"), (1e-9, "n"), (1e-12, "p"), (1e-15, "f")];
    let mut chosen = (1e-15, "f");
    for &(m, p) in prefixes.iter() {
        if a >= m * 0.9995 {
            chosen = (m, p);
            break;
        }
    }
    let scaled = v / chosen.0;
    format!("{}{}{}", fmt_sig(scaled, 3), chosen.1, unit)
}

/// Format with up to `sig` significant digits, trimming trailing zeros.
pub fn fmt_sig(x: f64, sig: usize) -> String {
    if x == 0.0 {
        return "0".into();
    }
    let mag = x.abs().log10().floor() as i32;
    let decimals = (sig as i32 - 1 - mag).max(0) as usize;
    let mut s = format!("{:.*}", decimals, x);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

/// Format a millimetre coordinate compactly (up to 4 decimals).
pub fn fmt_mm(x: f64) -> String {
    let mut s = format!("{:.4}", x);
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

/// Nearest value of an E-series (E12, E24, E96).
pub fn e_series(x: f64, series: u32) -> f64 {
    if x <= 0.0 || !x.is_finite() {
        return x;
    }
    let e12 = [1.0, 1.2, 1.5, 1.8, 2.2, 2.7, 3.3, 3.9, 4.7, 5.6, 6.8, 8.2];
    let e24 = [1.0, 1.1, 1.2, 1.3, 1.5, 1.6, 1.8, 2.0, 2.2, 2.4, 2.7, 3.0, 3.3, 3.6, 3.9, 4.3, 4.7, 5.1, 5.6, 6.2, 6.8, 7.5, 8.2, 9.1];
    const E96: [f64; 96] = [
        1.00, 1.02, 1.05, 1.07, 1.10, 1.13, 1.15, 1.18, 1.21, 1.24, 1.27, 1.30, 1.33, 1.37, 1.40, 1.43, 1.47, 1.50, 1.54, 1.58, 1.62, 1.65, 1.69, 1.74, 1.78,
        1.82, 1.87, 1.91, 1.96, 2.00, 2.05, 2.10, 2.15, 2.21, 2.26, 2.32, 2.37, 2.43, 2.49, 2.55, 2.61, 2.67, 2.74, 2.80, 2.87, 2.94, 3.01, 3.09, 3.16, 3.24,
        3.32, 3.40, 3.48, 3.57, 3.65, 3.74, 3.83, 3.92, 4.02, 4.12, 4.22, 4.32, 4.42, 4.53, 4.64, 4.75, 4.87, 4.99, 5.11, 5.23, 5.36, 5.49, 5.62, 5.76, 5.90,
        6.04, 6.19, 6.34, 6.49, 6.65, 6.81, 6.98, 7.15, 7.32, 7.50, 7.68, 7.87, 8.06, 8.25, 8.45, 8.66, 8.87, 9.09, 9.31, 9.53, 9.76,
    ];
    let table: &[f64] = match series {
        12 => &e12,
        24 => &e24,
        _ => &E96,
    };
    let dec = x.log10().floor();
    let base = 10f64.powf(dec);
    let m = x / base;
    let mut best = table[0] * base;
    let mut bestd = f64::MAX;
    for &t in table.iter().chain([10.0].iter()) {
        let d = (m.ln() - t.ln()).abs();
        if d < bestd {
            bestd = d;
            best = t * base;
        }
    }
    // round to remove float noise
    let p = 10f64.powf(dec - 3.0);
    (best / p).round() * p
}

#[cfg(test)]
mod tests {
    use super::*;
    fn v(s: &str) -> f64 {
        parse_value(s).unwrap().0
    }
    #[test]
    fn parses_prefixes() {
        assert_eq!(v("10k"), 10_000.0);
        assert!((v("4k7") - 4700.0).abs() < 1e-9);
        assert!((v("100n") - 100e-9).abs() < 1e-18);
        assert!((v("4.7u") - 4.7e-6).abs() < 1e-15);
        assert!((v("2R2") - 2.2).abs() < 1e-12);
        assert_eq!(parse_value("5V").unwrap(), (5.0, Some(Unit::Volt)));
        assert!((v("1.5mA") - 1.5e-3).abs() < 1e-12);
        assert_eq!(v("16MHz"), 16e6);
        assert_eq!(v("1Meg"), 1e6);
        assert!((v("1e-3") - 1e-3).abs() < 1e-15);
        assert!((v("1%") - 0.01).abs() < 1e-15);
        assert_eq!(v("330"), 330.0);
        assert_eq!(v("-2.5"), -2.5);
        assert!(parse_value("abc").is_none());
        assert!(parse_value("10q").is_none());
        assert!(parse_value("1x8").is_none());
    }
    #[test]
    fn formats() {
        assert_eq!(fmt_si(4700.0, ""), "4.7k");
        assert_eq!(fmt_si(100e-9, "F"), "100nF");
        assert_eq!(fmt_si(1e6, ""), "1M");
        assert_eq!(fmt_si(0.00123, "s"), "1.23ms");
        assert_eq!(fmt_mm(1.50), "1.5");
    }
    #[test]
    fn e_series_values() {
        assert!((e_series(4600.0, 12) - 4700.0).abs() < 1e-6);
        assert!((e_series(5000.0, 24) - 5100.0).abs() < 1e-6);
        assert!((e_series(10_100.0, 96) - 10_200.0).abs() < 1e-6);
        assert!((e_series(9.8, 12) - 10.0).abs() < 1e-9);
    }
}
