//! Golden-file classification harness.
//!
//! Each JSON file in `tests/goldens/` is a fully scripted game: moves,
//! per-position FENs, per-position engine evaluations (including the
//! second-best margin the brilliant-necessity check reads), and the
//! EXPECTED analysis output — classifications, accuracies, key moments,
//! theory deviation. `build_analysis` is pure, so these snapshots are
//! deterministic and machine-independent (unlike searching a real engine).
//!
//! The point is regression safety for the classification bands: when a
//! threshold moves (like the brilliant rules did), the golden diff shows
//! exactly which moves changed label and by how much the numbers moved.
//!
//! Regenerate after an intentional change:
//!
//! ```sh
//! BLESS_GOLDEN=1 cargo test --test golden_classification
//! ```
//!
//! …and REVIEW the diff before committing. A golden update is a statement
//! about how the engine now judges moves.

use chess_analyzer_engine::analysis::pipeline::{
    build_analysis, AnalyzedMove, PositionEvaluation,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Deserialize, Serialize)]
struct GoldenEval {
    best_uci: String,
    #[serde(default)]
    best_san: Option<String>,
    best_score_cp: i32,
    depth: i32,
    #[serde(default)]
    second_best_margin_cp: Option<i32>,
}

#[derive(Deserialize, Serialize)]
struct GoldenMove {
    uci: String,
    san: String,
}

#[derive(Deserialize, Serialize, Debug)]
struct GoldenMoment {
    ply: u32,
    san: String,
    classification: String,
    win_swing_pct: f64,
}

#[derive(Deserialize, Serialize)]
struct GoldenExpected {
    classifications: Vec<String>,
    accuracy_white: Option<f64>,
    accuracy_black: Option<f64>,
    key_moments: Vec<GoldenMoment>,
    theory_deviation_ply: Option<u32>,
}

#[derive(Deserialize, Serialize)]
struct Golden {
    name: String,
    moves: Vec<GoldenMove>,
    fens: Vec<String>,
    evals: Vec<GoldenEval>,
    expected: GoldenExpected,
}

fn goldens_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens")
}

fn eval_of(g: &GoldenEval) -> PositionEvaluation {
    PositionEvaluation {
        best_uci: g.best_uci.clone(),
        best_san: g.best_san.clone(),
        best_score_cp: g.best_score_cp,
        depth: g.depth,
        second_best_margin_cp: g.second_best_margin_cp,
    }
}

fn round4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

#[test]
fn golden_classification_snapshots() {
    let bless = std::env::var("BLESS_GOLDEN").is_ok();
    let dir = goldens_dir();
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no golden files found in {}", dir.display());

    for path in paths {
        let text = fs::read_to_string(&path).expect("golden reads");
        let mut golden: Golden = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{}: bad golden JSON: {e}", path.display()));

        let moves: Vec<AnalyzedMove> = golden
            .moves
            .iter()
            .map(|m| AnalyzedMove {
                uci: m.uci.clone(),
                san: m.san.clone(),
            })
            .collect();
        let evals: Vec<PositionEvaluation> = golden.evals.iter().map(eval_of).collect();
        let analysis = build_analysis(&moves, &golden.fens, &evals, "golden");

        let actual = GoldenExpected {
            classifications: analysis
                .plies
                .iter()
                .map(|p| {
                    p.classification
                        .map(|c| c.as_str().to_string())
                        .unwrap_or_else(|| "nil".to_string())
                })
                .collect(),
            accuracy_white: analysis.accuracy_white.map(round4),
            accuracy_black: analysis.accuracy_black.map(round4),
            key_moments: analysis
                .key_moments
                .iter()
                .map(|m| GoldenMoment {
                    ply: m.ply,
                    san: m.san.clone(),
                    classification: m.classification.as_str().to_string(),
                    win_swing_pct: round4(m.win_swing_pct),
                })
                .collect(),
            theory_deviation_ply: analysis.theory_deviation_ply,
        };

        if bless {
            golden.expected = actual;
            fs::write(&path, serde_json::to_string_pretty(&golden).unwrap() + "\n")
                .expect("bless writes");
            continue;
        }

        let expected = &golden.expected;
        assert_eq!(
            expected.classifications, actual.classifications,
            "{}: classifications changed",
            golden.name
        );
        for (side, (e, a)) in [
            ("white", (expected.accuracy_white, actual.accuracy_white)),
            ("black", (expected.accuracy_black, actual.accuracy_black)),
        ] {
            match (e, a) {
                (Some(e), Some(a)) => assert!(
                    (e - a).abs() < 0.005,
                    "{}: {side} accuracy changed: {e} -> {a}",
                    golden.name
                ),
                _ => assert_eq!(e, a, "{}: {side} accuracy presence changed", golden.name),
            }
        }
        assert_eq!(
            expected.key_moments.len(),
            actual.key_moments.len(),
            "{}: key-moment count changed: {:?} -> {:?}",
            golden.name,
            expected.key_moments,
            actual.key_moments
        );
        for (e, a) in expected.key_moments.iter().zip(actual.key_moments.iter()) {
            assert_eq!(e.ply, a.ply, "{}: key-moment ply changed", golden.name);
            assert_eq!(e.san, a.san, "{}: key-moment san changed", golden.name);
            assert_eq!(
                e.classification, a.classification,
                "{}: key-moment classification changed",
                golden.name
            );
            assert!(
                (e.win_swing_pct - a.win_swing_pct).abs() < 0.005,
                "{}: key-moment swing changed: {} -> {}",
                golden.name,
                e.win_swing_pct,
                a.win_swing_pct
            );
        }
        assert_eq!(
            expected.theory_deviation_ply, actual.theory_deviation_ply,
            "{}: theory deviation changed",
            golden.name
        );
    }
}