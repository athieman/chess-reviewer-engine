//! Scan PGN files for the first mistake/blunder of each game — the store
//! screenshot wanted a REAL game with a REAL blunder, and the previous
//! Carlsen–Nakamura pick turned out to contain neither. Run:
//!
//!   cargo run --release --example scan_blunders -- <movetime_ms> <pgn>...
//!
//! Prints one line per mistake/blunder (`ply`, mover, SAN, cp loss) plus a
//! per-game summary, so the game with the earliest, worst error stands out.

use chess_analyzer_engine::analysis::classification::MoveClassification;
use chess_analyzer_engine::analysis::pgn::parse_pgn;
use chess_analyzer_engine::ffi::{analyze_game, AnalysisProgressListener};

struct Noop;
impl AnalysisProgressListener for Noop {
    fn on_progress(&self, _completed: u32, _total: u32) {}
}

fn name(c: &MoveClassification) -> &'static str {
    match c {
        MoveClassification::Book => "book",
        MoveClassification::Brilliant => "brilliant",
        MoveClassification::Best => "best",
        MoveClassification::Excellent => "excellent",
        MoveClassification::Good => "good",
        MoveClassification::Inaccuracy => "inaccuracy",
        MoveClassification::Mistake => "MISTAKE",
        MoveClassification::Blunder => "BLUNDER",
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let movetime: u64 = args.first().and_then(|a| a.parse().ok()).unwrap_or(150);
    for path in &args[1..] {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => { println!("{path}\tREAD-ERROR\t{e}"); continue; }
        };
        let doc = parse_pgn(&text);
        let white = doc.headers.get("White").cloned().unwrap_or_default();
        let black = doc.headers.get("Black").cloned().unwrap_or_default();
        let date = doc.headers.get("UTCDate").or_else(|| doc.headers.get("Date"))
            .cloned().unwrap_or_default();
        let analysis = match analyze_game(doc.headers.get("FEN").cloned(), doc.moves.clone(), movetime, Box::new(Noop)) {
            Ok(a) => a,
            Err(e) => { println!("{path}\tANALYZE-ERROR\t{e:?}"); continue; }
        };
        let mut bad = 0;
        let mut inacc = 0;
        for p in &analysis.plies {
            match p.classification.as_ref() {
                Some(c @ (MoveClassification::Mistake | MoveClassification::Blunder)) => {
                    bad += 1;
                    println!("{path}\t{date}\t{white} vs {black}\tply {} ({}) {} ={} (+{}cp)",
                             p.ply, p.color, p.san, name(c), p.cp_loss);
                }
                Some(MoveClassification::Inaccuracy) => { inacc += 1; }
                _ => {}
            }
        }
        println!("{path}\tSUMMARY\t{white} vs {black}\t{date}\tmoves={} mistakes/blunders={} inaccuracies={}",
                 analysis.plies.len(), bad, inacc);
    }
}
