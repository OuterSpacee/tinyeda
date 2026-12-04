//! Package names and their pad lists. Geometry lives in `footprint.rs`.

#[derive(Clone, Debug, PartialEq)]
pub enum Pkg {
    /// 0402 / 0603 / 0805 / 1206 chip (metric 1005 / 1608 / 2012 / 3216)
    Chip {
        code: u32,
    },
    Sot23 {
        pins: u32,
    },
    Sot223,
    Sod123,
    Sma,
    Soic {
        pins: u32,
    },
    Tssop {
        pins: u32,
    },
    Qfn {
        pins: u32,
        body: f64,
        pitch: f64,
    },
    Qfp {
        pins: u32,
        body: f64,
        pitch: f64,
        name: &'static str,
    },
    Dip {
        pins: u32,
    },
    Header {
        rows: u32,
        cols: u32,
    },
    Axial {
        pitch: f64,
    },
    Radial {
        pitch: f64,
    },
    LedTh {
        dia: f64,
    },
    To220,
    UsbC,
    Barrel,
    Terminal {
        n: u32,
    },
    Hc49,
    Xtal3225,
    Sw6mm,
    Hole {
        m: f64,
    },
    /// simulation-only parts (sources) have no footprint
    Virtual,
}

impl Pkg {
    pub fn parse(name: &str) -> Option<Pkg> {
        let n = name.trim();
        let up = n.to_ascii_uppercase();
        let num_after = |p: &str| -> Option<u32> { up.strip_prefix(p).and_then(|r| r.parse::<u32>().ok()) };
        match up.as_str() {
            "0402" => return Some(Pkg::Chip { code: 402 }),
            "0603" => return Some(Pkg::Chip { code: 603 }),
            "0805" => return Some(Pkg::Chip { code: 805 }),
            "1206" => return Some(Pkg::Chip { code: 1206 }),
            "SOT-23" | "SOT-23-3" => return Some(Pkg::Sot23 { pins: 3 }),
            "SOT-23-5" => return Some(Pkg::Sot23 { pins: 5 }),
            "SOT-23-6" => return Some(Pkg::Sot23 { pins: 6 }),
            "SOT-223" => return Some(Pkg::Sot223),
            "SOD-123" => return Some(Pkg::Sod123),
            "SMA" => return Some(Pkg::Sma),
            "QFN-16" => return Some(Pkg::Qfn { pins: 16, body: 3.0, pitch: 0.5 }),
            "QFN-20" => return Some(Pkg::Qfn { pins: 20, body: 4.0, pitch: 0.5 }),
            "QFN-24" => return Some(Pkg::Qfn { pins: 24, body: 4.0, pitch: 0.5 }),
            "QFN-32" => return Some(Pkg::Qfn { pins: 32, body: 5.0, pitch: 0.5 }),
            "QFN-48" => return Some(Pkg::Qfn { pins: 48, body: 7.0, pitch: 0.5 }),
            "TQFP-32" => return Some(Pkg::Qfp { pins: 32, body: 7.0, pitch: 0.8, name: "TQFP-32" }),
            "TQFP-44" => return Some(Pkg::Qfp { pins: 44, body: 10.0, pitch: 0.8, name: "TQFP-44" }),
            "LQFP-48" => return Some(Pkg::Qfp { pins: 48, body: 7.0, pitch: 0.5, name: "LQFP-48" }),
            "LQFP-64" => return Some(Pkg::Qfp { pins: 64, body: 10.0, pitch: 0.5, name: "LQFP-64" }),
            "TQFP-64" => return Some(Pkg::Qfp { pins: 64, body: 10.0, pitch: 0.5, name: "TQFP-64" }),
            "AXIAL" => return Some(Pkg::Axial { pitch: 10.16 }),
            "AXIAL-7.62" => return Some(Pkg::Axial { pitch: 7.62 }),
            "RADIAL-2.5" | "RADIAL" => return Some(Pkg::Radial { pitch: 2.5 }),
            "RADIAL-5" => return Some(Pkg::Radial { pitch: 5.0 }),
            "LED-3MM" => return Some(Pkg::LedTh { dia: 3.0 }),
            "LED-5MM" => return Some(Pkg::LedTh { dia: 5.0 }),
            "TO-220" => return Some(Pkg::To220),
            "USB-C" => return Some(Pkg::UsbC),
            "BARREL" => return Some(Pkg::Barrel),
            "HC49" => return Some(Pkg::Hc49),
            "XTAL-3225" => return Some(Pkg::Xtal3225),
            "SW-6MM" => return Some(Pkg::Sw6mm),
            "MH-M2" => return Some(Pkg::Hole { m: 2.0 }),
            "MH-M2.5" => return Some(Pkg::Hole { m: 2.5 }),
            "MH-M3" => return Some(Pkg::Hole { m: 3.0 }),
            "VIRTUAL" => return Some(Pkg::Virtual),
            _ => {}
        }
        if let Some(p) = num_after("SOIC-") {
            if (4..=28).contains(&p) && p % 2 == 0 {
                return Some(Pkg::Soic { pins: p });
            }
        }
        if let Some(p) = num_after("TSSOP-") {
            if (8..=38).contains(&p) && p % 2 == 0 {
                return Some(Pkg::Tssop { pins: p });
            }
        }
        if let Some(p) = num_after("DIP-") {
            if (4..=40).contains(&p) && p % 2 == 0 {
                return Some(Pkg::Dip { pins: p });
            }
        }
        if let Some(p) = num_after("TERM-") {
            if (2..=12).contains(&p) {
                return Some(Pkg::Terminal { n: p });
            }
        }
        let hdr = up.strip_prefix("HDR-").unwrap_or(&up);
        if let Some((r, c)) = hdr.split_once('X') {
            if let (Ok(r), Ok(c)) = (r.parse::<u32>(), c.parse::<u32>()) {
                if (1..=2).contains(&r) && (1..=40).contains(&c) {
                    return Some(Pkg::Header { rows: r, cols: c });
                }
            }
        }
        None
    }

    /// Canonical name used in outputs.
    pub fn name(&self) -> String {
        match self {
            Pkg::Chip { code } => format!("{:04}", code),
            Pkg::Sot23 { pins: 3 } => "SOT-23".into(),
            Pkg::Sot23 { pins } => format!("SOT-23-{}", pins),
            Pkg::Sot223 => "SOT-223".into(),
            Pkg::Sod123 => "SOD-123".into(),
            Pkg::Sma => "SMA".into(),
            Pkg::Soic { pins } => format!("SOIC-{}", pins),
            Pkg::Tssop { pins } => format!("TSSOP-{}", pins),
            Pkg::Qfn { pins, .. } => format!("QFN-{}", pins),
            Pkg::Qfp { name, .. } => name.to_string(),
            Pkg::Dip { pins } => format!("DIP-{}", pins),
            Pkg::Header { rows, cols } => format!("HDR-{}x{}", rows, cols),
            Pkg::Axial { pitch } => {
                if (*pitch - 10.16).abs() < 1e-6 {
                    "AXIAL".into()
                } else {
                    format!("AXIAL-{}", pitch)
                }
            }
            Pkg::Radial { pitch } => format!("RADIAL-{}", pitch),
            Pkg::LedTh { dia } => format!("LED-{}MM", dia),
            Pkg::To220 => "TO-220".into(),
            Pkg::UsbC => "USB-C".into(),
            Pkg::Barrel => "BARREL".into(),
            Pkg::Terminal { n } => format!("TERM-{}", n),
            Pkg::Hc49 => "HC49".into(),
            Pkg::Xtal3225 => "XTAL-3225".into(),
            Pkg::Sw6mm => "SW-6MM".into(),
            Pkg::Hole { m } => format!("MH-M{}", m),
            Pkg::Virtual => "VIRTUAL".into(),
        }
    }

    /// Pad numbers in order. Pads that share a number are one electrical pad group.
    pub fn pads(&self) -> Vec<String> {
        let seq = |n: u32| (1..=n).map(|i| i.to_string()).collect::<Vec<_>>();
        match self {
            Pkg::Chip { .. } | Pkg::Sod123 | Pkg::Sma | Pkg::Axial { .. } | Pkg::Radial { .. } | Pkg::LedTh { .. } | Pkg::Hc49 => seq(2),
            Pkg::Sot23 { pins } => seq(*pins),
            Pkg::Sot223 => seq(4),
            Pkg::Soic { pins } | Pkg::Tssop { pins } | Pkg::Dip { pins } => seq(*pins),
            Pkg::Qfn { pins, .. } => {
                let mut v = seq(*pins);
                v.push("EP".into());
                v
            }
            Pkg::Qfp { pins, .. } => seq(*pins),
            Pkg::Header { rows, cols } => seq(rows * cols),
            Pkg::To220 => seq(3),
            Pkg::UsbC => ["A5", "B5", "A9", "B9", "A12", "B12", "S1"].iter().map(|s| s.to_string()).collect(),
            Pkg::Barrel => seq(3),
            Pkg::Terminal { n } => seq(*n),
            Pkg::Xtal3225 => seq(4),
            Pkg::Sw6mm => seq(4),
            Pkg::Hole { .. } => Vec::new(),
            Pkg::Virtual => Vec::new(),
        }
    }

    pub fn is_virtual(&self) -> bool {
        matches!(self, Pkg::Virtual)
    }

    /// Footprints whose geometry is generic and must be checked against the real part's datasheet.
    pub fn is_generic(&self) -> bool {
        matches!(self, Pkg::UsbC | Pkg::Barrel)
    }

    pub fn is_smd(&self) -> bool {
        matches!(
            self,
            Pkg::Chip { .. }
                | Pkg::Sot23 { .. }
                | Pkg::Sot223
                | Pkg::Sod123
                | Pkg::Sma
                | Pkg::Soic { .. }
                | Pkg::Tssop { .. }
                | Pkg::Qfn { .. }
                | Pkg::Qfp { .. }
                | Pkg::Xtal3225
                | Pkg::UsbC
        )
    }
}

/// All package families, for `tinyeda parts` and the spec.
pub const PKG_HELP: &str = "0402 0603 0805 1206 SOT-23 SOT-23-5 SOT-23-6 SOT-223 SOD-123 SMA SOIC-N TSSOP-N QFN-16/20/24/32/48 TQFP-32/44/64 LQFP-48/64 DIP-N 1xN 2xN AXIAL RADIAL-2.5 RADIAL-5 LED-3MM LED-5MM TO-220 USB-C BARREL TERM-N HC49 XTAL-3225 SW-6MM MH-M2 MH-M2.5 MH-M3";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_names() {
        assert_eq!(Pkg::parse("SOIC-8"), Some(Pkg::Soic { pins: 8 }));
        assert_eq!(Pkg::parse("1x4"), Some(Pkg::Header { rows: 1, cols: 4 }));
        assert_eq!(Pkg::parse("HDR-2x5").unwrap().pads().len(), 10);
        assert_eq!(Pkg::parse("QFN-16").unwrap().pads().len(), 17);
        assert_eq!(Pkg::parse("0805").unwrap().name(), "0805");
        assert!(Pkg::parse("SOIC-7").is_none());
        assert!(Pkg::parse("red").is_none());
    }
}
