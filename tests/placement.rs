//! Placement follows basic layout practice on every example: support parts sit next to the pin
//! they serve, and connectors sit at a board edge with their mouth facing out.

use std::path::Path;
use tinyeda::board::{rotate, Board};
use tinyeda::roles::{anchors, Role};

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

/// Largest allowed centre distance (mm) from a support part's pad to the pin it serves.
fn limit(r: Role) -> f64 {
    match r {
        Role::Decoupling => 3.5,
        Role::RegulatorCap => 4.0,
        Role::Crystal => 4.0,
        Role::CrystalLoad => 5.0,
        Role::Support => 6.0,
        Role::Series => 6.0,
    }
}

fn pad_dist(b: &Board, part: usize, pin: usize, host: usize, host_pin: usize) -> f64 {
    let mine: Vec<_> = b.pads.iter().filter(|p| p.part == part && p.pin == Some(pin)).collect();
    let theirs: Vec<_> = b.pads.iter().filter(|p| p.part == host && p.pin == Some(host_pin)).collect();
    let mut best = f64::MAX;
    for a in &mine {
        for c in &theirs {
            best = best.min((a.at.0 - c.at.0).hypot(a.at.1 - c.at.1));
        }
    }
    best
}

#[test]
fn support_parts_sit_next_to_the_pin_they_serve() {
    let mut report = String::new();
    let mut bad = Vec::new();
    let mut counted = 0;
    for (name, src) in examples() {
        let d = tinyeda::elab::elaborate(&src).unwrap_or_else(|e| panic!("{}: {:?}", name, e));
        let l = tinyeda::pcb::layout(&d).unwrap();
        for a in anchors(&d).into_iter().flatten() {
            // parts with a placement statement are where the author put them
            if d.places.iter().any(|p| p.part == a.part) {
                continue;
            }
            let dist = pad_dist(&l.board, a.part, a.own_pin, a.host, a.host_pin);
            let line = format!(
                "{}: {} ({}) to {}.{}: {:.2} mm\n",
                name,
                d.parts[a.part].refdes,
                a.role.name(),
                d.parts[a.host].refdes,
                d.parts[a.host].pins[a.host_pin].name,
                dist
            );
            report.push_str(&line);
            counted += 1;
            if dist > limit(a.role) {
                bad.push(line);
            }
        }
    }
    println!("{}", report);
    assert!(counted >= 30, "only {} support parts measured", counted);
    assert!(bad.is_empty(), "too far:\n{}", bad.concat());
}

#[test]
fn connectors_sit_on_an_edge_facing_out() {
    for (name, src) in examples() {
        let d = tinyeda::elab::elaborate(&src).unwrap();
        let l = tinyeda::pcb::layout(&d).unwrap();
        let b = &l.board;
        for pp in &b.parts {
            let part = &d.parts[pp.part];
            if part.ty.cat != tinyeda::library::Category::Connector || d.places.iter().any(|p| p.part == pp.part) {
                continue;
            }
            let c = pp.courtyard();
            let gaps = [c.0, c.1, b.w - c.2, b.h - c.3];
            let (side, gap) = gaps.iter().enumerate().fold((0, f64::MAX), |m, (i, g)| if *g < m.1 { (i, *g) } else { m });
            assert!(gap < 0.6, "{}: {} is {:.2} mm from the nearest edge", name, part.refdes, gap);
            if let Some(m) = pp.fp.mouth {
                let v = rotate(m, pp.rot);
                let out = [(-1.0, 0.0), (0.0, -1.0), (1.0, 0.0), (0.0, 1.0)][side];
                assert!((v.0 - out.0).abs() < 1e-9 && (v.1 - out.1).abs() < 1e-9, "{}: {} faces {:?}, not out of the board", name, part.refdes, v);
            }
        }
    }
}
