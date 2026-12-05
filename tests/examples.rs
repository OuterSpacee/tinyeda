//! End-to-end checks on every script in examples/: it elaborates without errors, its board
//! routes completely and passes its own DRC, and the outputs are byte-identical across runs.

use std::path::Path;

fn examples() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut v: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "eda").unwrap_or(false))
        .map(|p| (p.file_name().unwrap().to_string_lossy().to_string(), std::fs::read_to_string(&p).unwrap()))
        .collect();
    v.sort();
    v
}

#[test]
fn at_least_eight_examples() {
    assert!(examples().len() >= 8);
}

#[test]
fn every_board_routes_and_passes_drc() {
    for (name, src) in examples() {
        let d = tinyeda::elab::elaborate(&src).unwrap_or_else(|e| panic!("{}: {:?}", name, e));
        let l = tinyeda::pcb::layout(&d).unwrap_or_else(|e| panic!("{}: {:?}", name, e));
        let errors: Vec<String> = l.drc.iter().filter(|i| i.error).map(|i| i.render()).collect();
        assert!(errors.is_empty(), "{}: {:?}", name, errors);
        let (ok, total) = tinyeda::pcb::routed_connections(&l);
        assert_eq!(ok, total, "{}: not fully routed", name);
        assert!(total > 0, "{}: nothing to route", name);
    }
}

fn run(args: &[&str], src: &str) -> tinyeda::cli::Output {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let src = src.to_string();
    tinyeda::cli::run(&args, &mut |_| Ok(src.clone()))
}

#[test]
fn outputs_are_deterministic() {
    let src = examples().into_iter().find(|e| e.0 == "i2c-sensor.eda").unwrap().1;
    for args in [vec!["board", "x.eda", "-o", "b.svg"], vec!["schematic", "x.eda", "-o", "s.svg"]] {
        let a = run(&args, &src);
        let b = run(&args, &src);
        assert_eq!(a.code, 0, "{:?}: {}", args, a.stderr);
        assert!(!a.files.is_empty());
        assert_eq!(a.files, b.files, "{:?} differs between runs", args);
    }
}

#[test]
fn build_writes_every_output() {
    let src = examples().into_iter().find(|e| e.0 == "regulator-3v3.eda").unwrap().1;
    let o = run(&["build", "regulator-3v3.eda", "-o", "out"], &src);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let names: Vec<&str> = o.files.iter().map(|f| f.0.as_str()).collect();
    for want in [
        "out/gerber/regulator-3v3-F_Cu.gbr",
        "out/gerber/regulator-3v3-B_Cu.gbr",
        "out/gerber/regulator-3v3-Edge_Cuts.gbr",
        "out/gerber/regulator-3v3-PTH.drl",
        "out/regulator-3v3-bom.csv",
        "out/regulator-3v3-pnp.csv",
        "out/regulator-3v3.kicad_pcb",
        "out/regulator-3v3.kicad_sch",
        "out/regulator-3v3.kicad_pro",
        "out/sym-lib-table",
        "out/fp-lib-table",
        "out/tinyeda.kicad_sym",
        "out/tinyeda.pretty/0603.kicad_mod",
        "out/regulator-3v3.cir",
        "out/report.txt",
    ] {
        assert!(names.contains(&want), "missing {}", want);
    }
    let top = &o.files.iter().find(|f| f.0.ends_with("F_Cu.gbr")).unwrap().1;
    let top = String::from_utf8_lossy(top);
    assert!(top.contains("%TF.FileFunction,Copper,L1,Top*%"));
    assert!(top.contains("%FSLAX46Y46*%"));
    assert!(top.trim_end().ends_with("M02*"));
}

#[test]
fn export_single_formats() {
    let src = examples().into_iter().find(|e| e.0 == "sallen-key.eda").unwrap().1;
    let spice = run(&["export", "x.eda", "--format", "spice"], &src);
    assert_eq!(spice.code, 0);
    assert!(spice.stdout.contains(".subckt OPAMP"));
    assert!(spice.stdout.contains(".tran"));
    assert!(spice.stdout.trim_end().ends_with(".end"));
    let bom = run(&["export", "x.eda", "--format", "bom"], &src);
    assert!(bom.stdout.starts_with("Item,Qty,Reference"));
    let bad = run(&["export", "x.eda", "--format", "nope"], &src);
    assert_eq!(bad.code, 2);
}

/// What KiCad's own checks found when the examples were first opened in it (bench/kicad_check.py
/// runs them); each assertion is one of those findings.
#[test]
fn kicad_files_hold_what_kicad_checks() {
    for (name, src) in examples() {
        let d = tinyeda::elab::elaborate(&src).unwrap_or_else(|e| panic!("{}: {:?}", name, e));
        let l = tinyeda::pcb::layout(&d).unwrap_or_else(|e| panic!("{}: {:?}", name, e));
        let b = &l.board;
        let pcb = tinyeda::kicad::pcb(&d, b);
        let sch = tinyeda::kicad::schematic(&d, "x");
        // nets carry the same name in both files: global labels, never local ones
        assert!(!sch.contains("  (label "), "{}: local label", name);
        for net in &d.nets {
            let on_board = net.pins.iter().any(|&(p, k)| !d.parts[p].pins[k].pads.is_empty());
            if on_board {
                assert!(sch.contains(&format!("(global_label \"{}\"", net.name)), "{}: no label for {}", name, net.name);
                assert!(pcb.contains(&format!("\"{}\")\n", net.name)), "{}: net {} not on the board", name, net.name);
            }
        }
        // every pad of the schematic is connected, marked unconnected, or of type no_connect
        let pads: usize = d.parts.iter().map(|p| p.pins.iter().map(|pin| pin.pads.len()).sum::<usize>()).sum();
        let labels = sch.matches("  (global_label ").count() - sch.matches("(lib_id \"tinyeda:PWR_FLAG\")").count();
        assert_eq!(labels + sch.matches("  (no_connect ").count(), pads, "{}", name);
        // an unconnected pad has the net KiCad derives for it from the schematic
        assert_eq!(
            pcb.matches("  (net ").count(),
            1 + d.nets.len()
                + pcb.matches("\n  (net ").filter(|_| false).count()
                + pcb.lines().filter(|x| x.starts_with("  (net ") && x.contains("\"unconnected-(")).count()
        );
        // a part that is not on the board says so, and has no footprint in the schematic
        for p in d.parts.iter().filter(|p| p.is_virtual()) {
            assert!(!pcb.contains(&format!("fp_text reference \"{}\"", p.refdes)), "{}: {} on the board", name, p.refdes);
        }
        assert_eq!(sch.matches("(on_board no)").count(), d.parts.iter().filter(|p| p.is_virtual()).count(), "{}", name);
        // the library files name every symbol and footprint the two files use
        let files = tinyeda::kicad::project_files(&d, b, "x");
        let symbols = &files.iter().find(|f| f.0 == "tinyeda.kicad_sym").unwrap().1;
        for id in sch.split("(lib_id \"tinyeda:").skip(1).map(|t| t.split('"').next().unwrap()) {
            assert!(symbols.contains(&format!("(symbol \"{}\" ", id)), "{}: symbol {} not in the library", name, id);
        }
        for id in pcb.split("(footprint \"tinyeda:").skip(1).map(|t| t.split('"').next().unwrap()) {
            assert!(files.iter().any(|f| f.0 == format!("tinyeda.pretty/{}.kicad_mod", id)), "{}: footprint {} not in the library", name, id);
        }
        // every designator is on the silkscreen, on the board and on no pad or hole
        let labels = tinyeda::pcb::ref_labels(&d, b);
        assert_eq!(labels.len(), b.parts.len());
        for (pp, label) in b.parts.iter().zip(&labels) {
            let refdes = &d.parts[pp.part].refdes;
            let Some(label) = label else { panic!("{}: designator {} left off the silkscreen", name, refdes) };
            let r = label.rect;
            assert!(r.0 > 0.0 && r.1 > 0.0 && r.2 < b.w && r.3 < b.h, "{}: {} off the board", name, refdes);
            for pad in &b.pads {
                let (hw, hh) = (pad.size.0 / 2.0, pad.size.1 / 2.0);
                let hit = r.0 < pad.at.0 + hw && pad.at.0 - hw < r.2 && r.1 < pad.at.1 + hh && pad.at.1 - hh < r.3;
                assert!(!hit, "{}: designator {} is printed over a pad", name, refdes);
            }
            for (h, dia) in &b.holes {
                let rr = dia / 2.0;
                let hit = r.0 < h.0 + rr && h.0 - rr < r.2 && r.1 < h.1 + rr && h.1 - rr < r.3;
                assert!(!hit, "{}: designator {} is printed over a hole", name, refdes);
            }
        }
    }
}

/// KiCad counts a pad as unconnected when only the inside of the part joins it to its net, so
/// both pads of a push-button contact get copper.
#[test]
fn both_pads_of_a_button_contact_are_routed() {
    let src = "board 30x20\nnet VCC volt=5\nJ1 = Header(1x2)\nSW1 = Button()\nR1 = R(10k)\nJ1.1 ~ VCC ~ R1 ~ SW1 ~ GND\nJ1.2 ~ GND\n";
    let d = tinyeda::elab::elaborate(src).unwrap_or_else(|e| panic!("{:?}", e));
    let l = tinyeda::pcb::layout(&d).unwrap_or_else(|e| panic!("{:?}", e));
    let (ok, total) = tinyeda::pcb::routed_connections(&l);
    assert_eq!(ok, total);
    let sw = d.parts.iter().position(|p| p.refdes == "SW1").unwrap();
    let pads: Vec<_> = l.board.pads.iter().filter(|p| p.part == sw).collect();
    assert_eq!(pads.len(), 4);
    for n in pads.iter().filter_map(|p| p.net).collect::<std::collections::BTreeSet<_>>() {
        assert_eq!(tinyeda::drc::net_groups(&l.board, n).len(), 1, "net {} is in pieces", d.nets[n].name);
    }
}
