//! tinyeda: a tiny headless electronics design engine.
//!
//! Circuit script -> checked netlist -> schematic -> simulation -> placed and routed 2-layer board
//! -> design rule check -> Gerber, Excellon, BOM, pick-and-place, KiCad and SPICE files.
//! The library does no I/O: every entry point takes text and returns text or bytes.

pub mod board;
pub mod cli;
pub mod diag;
pub mod draw;
pub mod drc;
pub mod elab;
pub mod erc;
pub mod fab;
pub mod font;
mod font_data;
pub mod footprint;
pub mod geom;
pub mod gerber;
pub mod json;
pub mod kicad;
pub mod library;
pub mod mcp;
pub mod model;
pub mod netlist;
pub mod parser;
pub mod pcb;
pub mod pkg;
pub mod raster;
pub mod roles;
pub mod route;
pub mod schcheck;
pub mod schematic;
pub mod sim;
pub mod spec;
pub mod spice;
pub mod symbols;
pub mod units;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const NAME: &str = env!("CARGO_PKG_NAME");
