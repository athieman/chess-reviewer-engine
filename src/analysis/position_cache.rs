//! Persistent per-position evaluation cache.
//!
//! Game analyses share positions heavily — opening lines appear across many
//! games — so searching every position of every game is wasteful. This cache
//! stores search results keyed by `"FEN|movetime"` (the movetime is part of
//! the key because evaluations differ between search budgets) with a sliding
//! one-week expiry based on last use: an entry reused by a later analysis has
//! its expiry pushed out. Entries persist across launches in a single
//! TSV-backed file.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use super::pipeline::PositionEvaluation;

/// Entries expire one week after their last use.
pub const LIFETIME_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Entry cap; least-recently-used entries are evicted past this.
const MAX_ENTRIES: usize = 50_000;

#[derive(Clone)]
struct Entry {
    evaluation: PositionEvaluation,
    last_used_ms: i64,
}

pub struct PositionCache {
    path: PathBuf,
    entries: HashMap<String, Entry>,
    dirty: bool,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Identity of the engine build that produced entries: the crate version
/// plus the pinned Stockfish tag. Entries stamped differently are
/// invalidated on load, so search changes never serve stale evaluations —
/// bumping the version (or the Stockfish pin) invalidates the cache.
///
/// Shared with the FFI layer's `engine_build_stamp` so analyses and cache
/// entries always agree on identity.
pub(crate) fn engine_stamp() -> String {
    format!("{}+sf19", env!("CARGO_PKG_VERSION"))
}

impl PositionCache {
    /// Open (creating if needed) and load the cache file, dropping anything
    /// already expired.
    pub fn open(path: PathBuf) -> Self {
        let mut cache = Self {
            path,
            entries: HashMap::new(),
            dirty: false,
        };
        cache.load();
        cache.evict_expired(now_ms());
        cache
    }

    /// Look up a position, refreshing its expiry when found.
    pub fn get(&mut self, key: &str) -> Option<PositionEvaluation> {
        let now = now_ms();
        match self.entries.get_mut(key) {
            Some(entry) if now - entry.last_used_ms <= LIFETIME_MS => {
                entry.last_used_ms = now;
                self.dirty = true;
                Some(entry.evaluation.clone())
            }
            Some(_) => {
                self.entries.remove(key);
                self.dirty = true;
                None
            }
            None => None,
        }
    }

    /// Store a search result, evicting least-recently-used entries past the cap.
    pub fn put(&mut self, key: &str, evaluation: PositionEvaluation) {
        self.entries.insert(
            key.to_string(),
            Entry {
                evaluation,
                last_used_ms: now_ms(),
            },
        );
        self.dirty = true;
        if self.entries.len() > MAX_ENTRIES {
            self.evict_lru();
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        let stamp = engine_stamp();
        let mut out = String::with_capacity(self.entries.len() * 112);
        for (key, entry) in &self.entries {
            let san = entry.evaluation.best_san.as_deref().unwrap_or("-");
            out.push_str(&format!(
                "{key}\t{}\t{}\t{}\t{san}\t{}\t{stamp}\n",
                entry.last_used_ms,
                entry.evaluation.best_score_cp,
                entry.evaluation.best_uci,
                entry.evaluation.depth,
            ));
        }
        // Atomic replace so a crash mid-write cannot corrupt the cache.
        let tmp = self.path.with_extension("tmp");
        if fs::write(&tmp, out).is_ok() && fs::rename(&tmp, &self.path).is_ok() {
            self.dirty = false;
        }
    }

    fn load(&mut self) {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return;
        };
        let stamp = engine_stamp();
        for line in text.lines() {
            // key, last_used, score, best_uci, best_san (- = none), depth,
            // engine stamp. A missing or mismatched stamp invalidates the
            // entry.
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() != 7 || fields[6] != stamp {
                continue;
            }
            let (Ok(last_used), Ok(score), Ok(depth)) = (
                fields[1].parse::<i64>(),
                fields[2].parse::<i32>(),
                fields[5].parse::<i32>(),
            ) else {
                continue;
            };
            let best_san = if fields[4] == "-" || fields[4].is_empty() {
                None
            } else {
                Some(fields[4].to_string())
            };
            self.entries.insert(
                fields[0].to_string(),
                Entry {
                    evaluation: PositionEvaluation {
                        best_uci: fields[3].to_string(),
                        best_san,
                        best_score_cp: score,
                        depth,
                        // The second-best margin is not persisted: it is a
                        // property of the position + best-move pair, and the
                        // FFI layer re-derives it for brilliant candidates.
                        second_best_margin_cp: None,
                    },
                    last_used_ms: last_used,
                },
            );
        }
    }

    fn evict_expired(&mut self, now: i64) {
        let before = self.entries.len();
        self.entries.retain(|_, entry| now - entry.last_used_ms <= LIFETIME_MS);
        if self.entries.len() != before {
            self.dirty = true;
        }
    }

    fn evict_lru(&mut self) {
        let mut order: Vec<(i64, String)> = self
            .entries
            .iter()
            .map(|(key, entry)| (entry.last_used_ms, key.clone()))
            .collect();
        order.sort_unstable();
        let keep = MAX_ENTRIES * 4 / 5;
        for (_, key) in order.iter().take(order.len().saturating_sub(keep)) {
            self.entries.remove(key);
        }
    }
}

// MARK: - Global handle

static CACHE: OnceLock<Mutex<Option<PositionCache>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<PositionCache>> {
    CACHE.get_or_init(|| Mutex::new(None))
}

/// Install (or clear, with `None`) the process-wide cache. Called once at
/// startup by the client; safe to call again to relocate the file.
pub fn configure(path: Option<PathBuf>) {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    *guard = path.map(PositionCache::open);
}

/// Run `f` against the configured cache, if any.
pub fn with_cache<R>(f: impl FnOnce(&mut PositionCache) -> R) -> Option<R> {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    guard.as_mut().map(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evaluation(score: i32) -> PositionEvaluation {
        PositionEvaluation {
            best_uci: "e2e4".into(),
            best_san: Some("e4".into()),
            best_score_cp: score,
            depth: 20,
            second_best_margin_cp: None,
        }
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "chess-analyzer-engine-poscache-{}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn round_trip_and_refresh() {
        let path = temp_path("roundtrip");
        let _ = fs::remove_file(&path);

        {
            let mut cache = PositionCache::open(path.clone());
            cache.put("fen a|1000", evaluation(42));
            cache.save();
        }
        {
            let mut cache = PositionCache::open(path.clone());
            assert_eq!(cache.len(), 1);
            let hit = cache.get("fen a|1000").expect("hit");
            assert_eq!(hit.best_score_cp, 42);
            assert_eq!(hit.best_san.as_deref(), Some("e4"));
            cache.save();
        }
        // The file records the refreshed last-used time.
        let text = fs::read_to_string(&path).unwrap();
        let fields: Vec<&str> = text.trim().split('\t').collect();
        assert_eq!(fields[0], "fen a|1000");
        assert!(fields[1].parse::<i64>().unwrap() > 0);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn expired_entries_are_dropped_on_open() {
        let path = temp_path("expired");
        let _ = fs::remove_file(&path);
        let stale = now_ms() - LIFETIME_MS - 1000;
        fs::write(
            &path,
            format!(
                "old fen|1000\t{stale}\t10\te2e4\te4\t20\t{}\n",
                engine_stamp()
            ),
        )
        .unwrap();

        let cache = PositionCache::open(path.clone());
        assert_eq!(cache.len(), 0, "expired entry should be dropped on open");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn corrupt_lines_are_skipped() {
        let path = temp_path("corrupt");
        let _ = fs::remove_file(&path);
        fs::write(
            &path,
            format!(
                "good fen|1000\t{}\t30\te2e4\te4\t21\t{}\nbroken line\nalso|bad\n",
                now_ms(),
                engine_stamp()
            ),
        )
        .unwrap();

        let mut cache = PositionCache::open(path.clone());
        assert_eq!(cache.len(), 1);
        assert!(cache.get("good fen|1000").is_some());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn entries_from_other_engine_builds_are_invalidated() {
        let path = temp_path("stamp");
        let _ = fs::remove_file(&path);
        let now = now_ms();
        fs::write(
            &path,
            format!(
                "current fen|1000\t{now}\t30\te2e4\te4\t21\t{stamp}\n\
                 old fen|1000\t{now}\t40\te2e4\te4\t22\t3.9+deadbee\n\
                 legacy fen|1000\t{now}\t50\te2e4\te4\t23\n",
                stamp = engine_stamp()
            ),
        )
        .unwrap();

        let mut cache = PositionCache::open(path.clone());
        assert_eq!(cache.len(), 1, "only the current-build entry should survive");
        assert!(cache.get("current fen|1000").is_some());
        let _ = fs::remove_file(&path);
    }
}