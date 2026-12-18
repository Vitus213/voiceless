//! Reads the Fcitx5 bridge's local-date counters for the console.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use serde::{Deserialize, Serialize};
use time::{format_description::well_known::Iso8601, Date};

/// The bridge records counters by local date, without retaining typed text.
/// `manual_chars` is `ime_chars + direct_chars` (key-by-key typing);
/// `paste_chars` is text pasted or expanded through Fcitx5 and is never
/// part of it.
#[derive(Serialize)]
pub(crate) struct TypingDayStats {
    pub ime_chars: i64,
    pub direct_chars: i64,
    pub commits: i64,
    pub manual_chars: i64,
    pub paste_chars: i64,
}

#[derive(Deserialize)]
struct Snapshot {
    days: BTreeMap<String, Counters>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Counters {
    ime_chars: i64,
    direct_chars: i64,
    commits: i64,
    /// Absent in files written by a bridge older than 0.2.2; reads as 0.
    paste_chars: i64,
}

/// Read a bridge snapshot without contacting Fcitx5. The bridge writes
/// atomically, so a concurrent flush leaves a complete snapshot to read.
pub(crate) fn load_typing_stats(path: &Path) -> BTreeMap<String, TypingDayStats> {
    let Ok(file) = File::open(path) else {
        return BTreeMap::new();
    };
    let Ok(snapshot) = serde_json::from_reader::<_, Snapshot>(BufReader::new(file)) else {
        return BTreeMap::new();
    };
    snapshot
        .days
        .into_iter()
        .filter(|(date, _)| date.len() == 10 && Date::parse(date, &Iso8601::DATE).is_ok())
        .map(|(date, counters)| {
            let ime_chars = counters.ime_chars.max(0);
            let direct_chars = counters.direct_chars.max(0);
            let day = TypingDayStats {
                ime_chars,
                direct_chars,
                commits: counters.commits.max(0),
                manual_chars: ime_chars.saturating_add(direct_chars),
                paste_chars: counters.paste_chars.max(0),
            };
            (date, day)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_stats_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_typing_stats(&dir.path().join("typing_stats.json")).is_empty());
    }

    #[test]
    fn typing_stats_malformed_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("typing_stats.json");
        for raw in [
            "{",
            r#"{"days":{"2026-02-28":{"ime_chars":"800"}}}"#,
            r#"{"days":{"not a date":{"ime_chars":800}}}"#,
        ] {
            std::fs::write(&path, raw).unwrap();
            assert!(load_typing_stats(&path).is_empty());
        }
    }

    #[test]
    fn typing_stats_adds_only_character_counters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("typing_stats.json");
        std::fs::write(
            &path,
            r#"{"version":1,"days":{
                "2026-02-28":{"ime_chars":800,"direct_chars":200,"commits":142,"paste_chars":500},
                "2026-03-01":{"ime_chars":-1,"direct_chars":4,"paste_chars":-9},
                "2026-03-02":{"ime_chars":5,"direct_chars":1,"commits":2}
            }}"#,
        )
        .unwrap();
        let days = load_typing_stats(&path);
        assert_eq!(days.len(), 3);
        let day = &days["2026-02-28"];
        assert_eq!(
            (
                day.ime_chars,
                day.direct_chars,
                day.commits,
                day.manual_chars,
                day.paste_chars
            ),
            // Paste is its own number and never part of manual.
            (800, 200, 142, 1000, 500)
        );
        let next = &days["2026-03-01"];
        assert_eq!(
            (
                next.ime_chars,
                next.direct_chars,
                next.commits,
                next.manual_chars,
                next.paste_chars
            ),
            (0, 4, 0, 4, 0)
        );
        // A day written by an older bridge has no `paste_chars`: zero.
        let older = &days["2026-03-02"];
        assert_eq!(
            (
                older.ime_chars,
                older.direct_chars,
                older.commits,
                older.manual_chars,
                older.paste_chars
            ),
            (5, 1, 2, 6, 0)
        );
    }
}
