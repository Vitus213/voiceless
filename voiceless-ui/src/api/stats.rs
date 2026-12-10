//! Runtime usage statistics shared by the overview and command-line summary.

use std::collections::BTreeMap;

use serde::Deserialize;
use time::{Duration, OffsetDateTime, UtcOffset};

use super::client::ConsoleClient;
use crate::data::{self, DailyBucket, HistoryRow, StatsSnapshot, TypingDayStats};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsSource {
    Runtime,
    History,
}

impl StatsSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::History => "history",
        }
    }
}

/// Load stats through the console when available, otherwise read local history.
/// This is blocking and should run off the UI thread.
pub fn load_stats(
    client: Option<&ConsoleClient>,
    days: i64,
    recent_limit: i64,
) -> (StatsSnapshot, StatsSource) {
    let now = OffsetDateTime::now_utc().to_offset(data::local_utc_offset());
    load_stats_at(client, days, recent_limit, now, || {
        data::load_stats(days, recent_limit)
    })
}

fn load_stats_at(
    client: Option<&ConsoleClient>,
    days: i64,
    recent_limit: i64,
    now: OffsetDateTime,
    read_history: impl FnOnce() -> StatsSnapshot,
) -> (StatsSnapshot, StatsSource) {
    match client.and_then(|client| load_runtime_stats(client, days, recent_limit, now)) {
        Some(stats) => (stats, StatsSource::Runtime),
        None => (read_history(), StatsSource::History),
    }
}

fn load_runtime_stats(
    client: &ConsoleClient,
    days: i64,
    recent_limit: i64,
    now: OffsetDateTime,
) -> Option<StatsSnapshot> {
    let tz = now.offset().whole_minutes();
    let value = client
        .get(&format!("/api/stats?days={days}&tz={tz}"))
        .ok()?;
    let response: StatsResponse = serde_json::from_value(value).ok()?;
    let mut stats = response.into_snapshot(now)?;

    // The recent list is independent of the aggregate statistics.
    if recent_limit > 0
        && let Ok(value) = client.get(&format!("/api/records?limit={recent_limit}"))
        && let Ok(RecordsResponse { records }) = serde_json::from_value(value)
    {
        stats.recent = records
            .into_iter()
            .map(|record| HistoryRow {
                id: record.id,
                created_at: record.created_at,
                duration_seconds: record.duration_seconds.unwrap_or_default(),
                final_text: record.final_text,
                character_count: record.character_count,
                processing_mode: record.processing_mode.unwrap_or_else(|| "quick".to_owned()),
                asr_provider: record.asr_provider.unwrap_or_default(),
            })
            .collect();
    }
    Some(stats)
}

#[derive(Deserialize)]
struct StatsResponse {
    tz_offset_minutes: i32,
    totals: VoiceTotals,
    today: Option<String>,
    weeks: Option<VoiceWeeks>,
    daily: Vec<VoiceDay>,
    streak_current: i64,
    streak_longest: i64,
    active_days: i64,
    providers: BTreeMap<String, i64>,
    #[serde(default)]
    manual_typing: BTreeMap<String, TypingCounters>,
}

#[derive(Deserialize)]
struct VoiceWeeks {
    current: VoiceTotals,
    previous: VoiceTotals,
}

#[derive(Deserialize)]
struct VoiceTotals {
    records: i64,
    characters: i64,
    duration_seconds: f64,
}

#[derive(Deserialize)]
struct VoiceDay {
    date: String,
    #[serde(flatten)]
    counts: VoiceTotals,
}

#[derive(Deserialize)]
struct TypingCounters {
    ime_chars: i64,
    direct_chars: i64,
    commits: i64,
}

#[derive(Deserialize)]
struct RecordsResponse {
    records: Vec<RecentRecord>,
}

#[derive(Deserialize)]
struct RecentRecord {
    id: String,
    created_at: String,
    duration_seconds: Option<f64>,
    final_text: String,
    #[serde(default)]
    character_count: i64,
    processing_mode: Option<String>,
    asr_provider: Option<String>,
}

impl StatsResponse {
    fn into_snapshot(self, now: OffsetDateTime) -> Option<StatsSnapshot> {
        let offset = UtcOffset::from_whole_seconds(self.tz_offset_minutes.checked_mul(60)?).ok()?;
        let today = now.to_offset(offset).date();
        let today_key = self.today.unwrap_or_else(|| data::format_ymd(today));
        let week_start = data::format_ymd(today - Duration::days(6));
        let prev_week_start = data::format_ymd(today - Duration::days(13));

        let mut providers: Vec<_> = self.providers.into_iter().collect();
        providers.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut stats = StatsSnapshot {
            total_records: self.totals.records,
            total_chars: self.totals.characters,
            total_duration: self.totals.duration_seconds,
            streak_current: self.streak_current,
            streak_longest: self.streak_longest,
            active_days: self.active_days,
            daily: Vec::with_capacity(self.daily.len()),
            providers,
            ..StatsSnapshot::default()
        };
        for VoiceDay { date, counts } in self.daily {
            if date == today_key {
                stats.today_chars = counts.characters;
                stats.today_records = counts.records;
                stats.today_duration = counts.duration_seconds;
            }
            if self.weeks.is_none() {
                if date >= week_start && date <= today_key {
                    stats.week_chars += counts.characters;
                    stats.week_records += counts.records;
                } else if date >= prev_week_start && date < week_start {
                    stats.prev_week_chars += counts.characters;
                }
            }
            stats.daily.push(DailyBucket {
                date,
                records: counts.records,
                characters: counts.characters,
                duration_seconds: counts.duration_seconds,
                manual_chars: 0,
                manual_ime_chars: 0,
                manual_direct_chars: 0,
            });
        }
        if let Some(weeks) = self.weeks {
            stats.week_chars = weeks.current.characters;
            stats.week_records = weeks.current.records;
            stats.prev_week_chars = weeks.previous.characters;
        }

        let typing = self
            .manual_typing
            .into_iter()
            .map(|(date, counters)| {
                let day = TypingDayStats {
                    ime_chars: counters.ime_chars,
                    direct_chars: counters.direct_chars,
                    commits: counters.commits,
                };
                (date, day)
            })
            .collect();
        data::merge_typing_stats(&mut stats, &typing, today);
        Some(stats)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use time::format_description::well_known::Rfc3339;

    use super::*;
    use crate::api::client::Endpoint;
    use crate::api::fake::{Answer, FakeConsole};

    const STATS_REQUEST: &str = "GET http://127.0.0.1:8790/api/stats?days=30&tz=480";
    const RECORDS_REQUEST: &str = "GET http://127.0.0.1:8790/api/records?limit=6";

    fn fake_client(answers: impl IntoIterator<Item = (&'static str, Answer)>) -> ConsoleClient {
        ConsoleClient::new(
            Endpoint {
                base: "http://127.0.0.1:8790".to_owned(),
                token: "test-token".to_owned(),
            },
            Arc::new(FakeConsole::new(answers, [])),
        )
    }

    fn local_now() -> OffsetDateTime {
        OffsetDateTime::parse("2026-01-15T00:30:00+08:00", &Rfc3339).unwrap()
    }

    #[test]
    fn parses_console_contract_for_overview_and_summary() {
        let client = fake_client([
            (
                STATS_REQUEST,
                Answer::Json(
                    200,
                    json!({
                        "days": 30, "tz_offset_minutes": 480,
                        "totals": { "records": 9, "characters": 125, "duration_seconds": 16.0 },
                        "daily": [
                            { "date": "2026-01-01", "records": 1, "characters": 10, "duration_seconds": 1.0 },
                            { "date": "2026-01-02", "records": 1, "characters": 2, "duration_seconds": 1.0 },
                            { "date": "2026-01-08", "records": 1, "characters": 40, "duration_seconds": 4.0 },
                            { "date": "2026-01-09", "records": 1, "characters": 11, "duration_seconds": 2.0 },
                            { "date": "2026-01-15", "records": 1, "characters": 6, "duration_seconds": 0.016 }
                        ],
                        "streak_current": 1, "streak_longest": 3, "active_days": 8,
                        "providers": { "doubao": 1, "local-offline": 4 }, "modes": { "quick": 5 },
                        "manual_typing": {
                            "2025-12-01": { "ime_chars": 10, "direct_chars": 0, "commits": 1, "manual_chars": 10 },
                            "2026-01-10": { "ime_chars": 20, "direct_chars": 5, "commits": 2, "manual_chars": 25 },
                            "2026-01-15": { "ime_chars": 800, "direct_chars": 200, "commits": 142, "manual_chars": 1000 }
                        }
                    }),
                ),
            ),
            (
                RECORDS_REQUEST,
                Answer::Json(
                    200,
                    json!({
                        "records": [{
                            "id": "0186c9a5-28f7-4f6f-a843-fed53a65063b",
                            "created_at": "2026-01-14T16:29:00Z",
                            "duration_seconds": null,
                            "raw_text": "Hello!",
                            "processing_mode": null,
                            "processed_text": null,
                            "final_text": "Hello!",
                            "status": "completed",
                            "character_count": 6,
                            "asr_provider": null,
                            "asr_model": null,
                            "audio_path": null,
                            "has_audio": false,
                            "app_id": null
                        }],
                        "next_cursor": null
                    }),
                ),
            ),
        ]);

        let (stats, source) = load_stats_at(Some(&client), 30, 6, local_now(), || {
            panic!("history consulted despite a valid runtime response")
        });
        assert_eq!(source.as_str(), "runtime");
        assert_eq!(
            (stats.today_chars, stats.today_records, stats.today_duration),
            (6, 1, 0.016)
        );
        assert_eq!(
            (stats.total_chars, stats.total_records, stats.total_duration),
            (125, 9, 16.0)
        );
        assert_eq!(
            (stats.week_chars, stats.week_records, stats.prev_week_chars),
            (17, 2, 42)
        );
        assert_eq!(
            (
                stats.streak_current,
                stats.streak_longest,
                stats.active_days
            ),
            (1, 3, 8)
        );
        assert_eq!(
            (stats.manual_today_ime, stats.manual_today_direct),
            (800, 200)
        );
        assert_eq!(
            (
                stats.manual_today_chars,
                stats.manual_week_chars,
                stats.manual_total_chars
            ),
            (1000, 1025, 1035)
        );
        assert_eq!(
            stats.providers,
            [("local-offline".to_owned(), 4), ("doubao".to_owned(), 1)]
        );
        let manual_day = stats
            .daily
            .iter()
            .find(|day| day.date == "2026-01-10")
            .unwrap();
        assert_eq!((manual_day.characters, manual_day.manual_chars), (0, 25));
        assert_eq!(stats.recent.len(), 1);
        assert_eq!(stats.recent[0].processing_mode, "quick");
        assert_eq!(stats.recent[0].duration_seconds, 0.0);
        assert!(stats.recent[0].asr_provider.is_empty());

        let summary = data::build_summary_json("idle", &stats, &data::ConfigSnapshot::default());
        assert_eq!(summary["manual_today_chars"], 1000);
        assert_eq!(summary["recent"][0]["text"], "Hello!");
    }

    #[test]
    fn unavailable_or_invalid_runtime_stats_use_history_source() {
        let refused = fake_client([]);
        let unsupported = fake_client([(STATS_REQUEST, Answer::Json(404, json!({})))]);
        let malformed = fake_client([(STATS_REQUEST, Answer::Json(200, json!({})))]);
        for client in [None, Some(&refused), Some(&unsupported), Some(&malformed)] {
            let (stats, source) = load_stats_at(client, 30, 6, local_now(), || StatsSnapshot {
                total_records: 12,
                ..StatsSnapshot::default()
            });
            assert_eq!(source.as_str(), "history");
            assert_eq!(stats.total_records, 12);
        }
    }
}
