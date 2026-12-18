//! Local history and settings fallback, tray statistics and the D-Bus bridge.

use std::collections::BTreeMap;
use std::path::PathBuf;

use futures_util::StreamExt;
use rusqlite::{Connection, params};
use serde::Deserialize;
use time::{Date, Duration, Month, OffsetDateTime, UtcOffset};

pub const BUS_NAME: &str = "dev.voiceless.Daemon";
pub const OBJECT_PATH: &str = "/dev/voiceless/Daemon";
pub const INTERFACE: &str = "dev.voiceless.Daemon.Controller";

pub const FCITX5_BUS_NAME: &str = "org.fcitx.Fcitx5";
pub const FCITX5_BRIDGE_PATH: &str = "/voiceless";
pub const FCITX5_BRIDGE_INTERFACE: &str = "dev.voiceless.Fcitx5Bridge1";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TypingDayStats {
    pub ime_chars: i64,
    pub direct_chars: i64,
    pub commits: i64,
    /// Text that reached the field through a paste. Reported on its own;
    /// never part of [`TypingDayStats::total_chars`].
    pub paste_chars: i64,
}

impl TypingDayStats {
    pub fn total_chars(&self) -> i64 {
        self.ime_chars.saturating_add(self.direct_chars)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DailyBucket {
    pub date: String,
    pub records: i64,
    pub characters: i64,
    pub duration_seconds: f64,
    #[serde(skip)]
    pub manual_chars: i64,
    #[serde(skip)]
    pub manual_ime_chars: i64,
    #[serde(skip)]
    pub manual_direct_chars: i64,
    /// Pasted characters of that day, next to the manual split and apart from it.
    #[serde(skip)]
    pub manual_paste_chars: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HistoryRow {
    pub id: String,
    pub created_at: String,
    #[serde(default, deserialize_with = "null_default")]
    pub duration_seconds: f64,
    pub final_text: std::sync::Arc<str>,
    #[serde(default, deserialize_with = "null_default")]
    pub character_count: i64,
    #[serde(default = "quick_mode", deserialize_with = "record_mode")]
    pub processing_mode: String,
    #[serde(default, deserialize_with = "null_default")]
    pub asr_provider: String,
}

fn null_default<'de, D: serde::Deserializer<'de>, T: Deserialize<'de> + Default>(
    d: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

fn quick_mode() -> String {
    "quick".into()
}

fn record_mode<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_else(quick_mode))
}

#[derive(Debug, Clone, Default)]
pub struct StatsSnapshot {
    pub total_records: i64,
    pub total_chars: i64,
    pub total_duration: f64,
    pub today_chars: i64,
    pub today_records: i64,
    pub today_duration: f64,
    pub week_chars: i64,
    pub week_records: i64,
    pub prev_week_chars: i64,
    pub streak_current: i64,
    pub streak_longest: i64,
    pub active_days: i64,
    pub manual_today_chars: i64,
    pub manual_today_ime: i64,
    pub manual_today_direct: i64,
    pub manual_week_chars: i64,
    pub manual_total_chars: i64,
    /// Pasted characters over the same today / rolling week / all-time windows
    /// as the manual fields; zero when the stats carry no `paste_chars`.
    pub paste_today_chars: i64,
    pub paste_week_chars: i64,
    pub paste_total_chars: i64,
    pub daily: Vec<DailyBucket>,
    pub providers: Vec<(String, i64)>,
    pub recent: Vec<HistoryRow>,
}
#[derive(Debug, Clone, Default)]
pub struct ConfigSnapshot {
    pub streaming_backend: String,
    pub hotkey: String,
    pub console_enabled: bool,
    pub console_host: String,
    pub console_port: u16,
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("voiceless")
}

fn config_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("voiceless/config.toml")
}

pub fn local_utc_offset() -> UtcOffset {
    UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC)
}

pub fn format_ymd(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

pub(crate) fn parse_ymd(value: &str) -> Option<Date> {
    let mut parts = value.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month = Month::try_from(parts.next()?.parse::<u8>().ok()?).ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

pub fn fmt_num(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn fmt_duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "0:00".to_owned();
    }
    let s = seconds.round() as u64;
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let rem = s % 60;
    if h > 0 {
        format!("{h}:{m:02}:{rem:02}")
    } else {
        format!("{m}:{rem:02}")
    }
}

pub fn backend_label(id: &str) -> &str {
    match id {
        "local-offline" => "本地离线",
        "doubao-realtime" => "豆包",
        "cloud-realtime" => "百炼",
        "local-streaming" => "本地流式",
        "" => "未知",
        other => other,
    }
}

pub fn fmt_short_time(rfc3339: &str) -> String {
    let Ok(dt) = OffsetDateTime::parse(rfc3339, &time::format_description::well_known::Rfc3339)
    else {
        return String::new();
    };
    let local = dt.to_offset(local_utc_offset());
    format!(
        "{:02}/{:02} {:02}:{:02}",
        u8::from(local.month()),
        local.day(),
        local.hour(),
        local.minute()
    )
}

fn open_db() -> Option<Connection> {
    let path = data_dir().join("history.sqlite3");
    if !path.exists() {
        return None;
    }
    let conn = Connection::open(path).ok()?;
    let _ = conn.pragma_update(None, "busy_timeout", 3_000);
    Some(conn)
}

/// Apply the daemon's calendar and counter rules to bridge and console data alike.
pub(crate) fn typing_days<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<String, TypingDayStats>, D::Error> {
    let mut days = BTreeMap::<String, TypingDayStats>::deserialize(input)?;
    days.retain(|date, day| {
        day.ime_chars = day.ime_chars.max(0);
        day.direct_chars = day.direct_chars.max(0);
        day.commits = day.commits.max(0);
        day.paste_chars = day.paste_chars.max(0);
        date.len() == 10
            && Date::parse(date, &time::format_description::well_known::Iso8601::DATE).is_ok()
    });
    Ok(days)
}

pub fn parse_typing_stats_json(raw: &str) -> BTreeMap<String, TypingDayStats> {
    #[derive(Deserialize)]
    struct Snapshot {
        #[serde(deserialize_with = "typing_days")]
        days: BTreeMap<String, TypingDayStats>,
    }
    serde_json::from_str::<Snapshot>(raw)
        .map(|s| s.days)
        .unwrap_or_default()
}

/// Query live manual typing stats from the Fcitx5 bridge via D-Bus with a short
/// timeout, falling back to `$XDG_DATA_HOME/voiceless/typing_stats.json`.
pub fn load_typing_stats() -> BTreeMap<String, TypingDayStats> {
    if let Some(json) = query_fcitx5_typing_stats() {
        let map = parse_typing_stats_json(&json);
        if !map.is_empty() {
            return map;
        }
    }
    let path = data_dir().join("typing_stats.json");
    if let Ok(raw) = std::fs::read_to_string(path) {
        return parse_typing_stats_json(&raw);
    }
    BTreeMap::new()
}

fn query_fcitx5_typing_stats() -> Option<String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        let fut = async {
            let conn = zbus::Connection::session().await.ok()?;
            let reply = conn
                .call_method(
                    Some(FCITX5_BUS_NAME),
                    FCITX5_BRIDGE_PATH,
                    Some(FCITX5_BRIDGE_INTERFACE),
                    "GetTypingStats",
                    &(),
                )
                .await
                .ok()?;
            let (ok, payload): (bool, String) = reply.body().deserialize().ok()?;
            ok.then_some(payload)
        };
        tokio::time::timeout(std::time::Duration::from_millis(250), fut)
            .await
            .unwrap_or_default()
    })
}

/// Merge manual Fcitx5 typing stats into a `StatsSnapshot` for `today`.
pub fn merge_typing_stats(
    snap: &mut StatsSnapshot,
    typing: BTreeMap<String, TypingDayStats>,
    today: Date,
    start: Date,
) {
    if typing.is_empty() {
        return;
    }
    let today_key = format_ymd(today);
    if let Some(t) = typing.get(&today_key) {
        snap.manual_today_ime = t.ime_chars;
        snap.manual_today_direct = t.direct_chars;
        snap.manual_today_chars = t.total_chars();
        snap.paste_today_chars = t.paste_chars;
    }
    let first = format_ymd(start);
    let week = format_ymd(today - Duration::days(6));
    // Both SQLite and the console supply sorted voice days. Search only this
    // prefix while appending manual-only days, then restore chronological order.
    let voice_days = snap.daily.len();
    for (date, counts) in typing {
        let total = counts.total_chars();
        snap.manual_total_chars = snap.manual_total_chars.saturating_add(total);
        snap.paste_total_chars = snap.paste_total_chars.saturating_add(counts.paste_chars);
        if date >= week && date <= today_key {
            snap.manual_week_chars = snap.manual_week_chars.saturating_add(total);
            snap.paste_week_chars = snap.paste_week_chars.saturating_add(counts.paste_chars);
        }
        if date < first || date > today_key {
            continue;
        }
        let day = match snap.daily[..voice_days].binary_search_by(|day| day.date.cmp(&date)) {
            Ok(i) => &mut snap.daily[i],
            Err(_) => snap.daily.push_mut(DailyBucket {
                date,
                ..Default::default()
            }),
        };
        day.manual_ime_chars = counts.ime_chars;
        day.manual_direct_chars = counts.direct_chars;
        day.manual_chars = total;
        day.manual_paste_chars = counts.paste_chars;
    }
    if snap.daily.len() != voice_days {
        snap.daily.sort_unstable_by(|a, b| a.date.cmp(&b.date));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_typing_ignores_impossible_dates_and_keeps_leap_days() {
        let days = parse_typing_stats_json(
            r#"{"days":{
                "2024-02-29":{"ime_chars":-5,"direct_chars":7,"paste_chars":-9},
                "2025-02-29":{"ime_chars":100},
                "2025-01-02-extra":{"direct_chars":50}
            }}"#,
        );
        assert_eq!(days.len(), 1);
        assert_eq!(days["2024-02-29"].total_chars(), 7);
        // Paste is its own counter: clamped like the others and never part of the manual total.
        assert_eq!(days["2024-02-29"].paste_chars, 0);
    }

    #[test]
    fn typing_days_without_paste_chars_load_with_zero_paste() {
        let days = parse_typing_stats_json(
            r#"{"days":{"2025-02-28":{"ime_chars":30,"direct_chars":2,"commits":4},
                            "2025-03-01":{"ime_chars":5,"direct_chars":5,"commits":1,"paste_chars":120}}}"#,
        );
        assert_eq!(days["2025-02-28"].paste_chars, 0);
        assert_eq!(days["2025-03-01"].paste_chars, 120);
        assert_eq!(days["2025-03-01"].total_chars(), 10);
    }

    #[test]
    fn merge_keeps_paste_apart_from_manual_totals_and_daily_buckets() {
        let mut snap = StatsSnapshot::default();
        // Windows under test (today = 01-15): week = 01-09..01-15, chart = 12-17..01-15.
        // 01-01 is before both, 01-08 is in the chart but before the week.
        let typing = parse_typing_stats_json(
            r#"{"days":{
                "2026-01-01":{"ime_chars":10,"direct_chars":0,"commits":1,"paste_chars":1000},
                "2026-01-08":{"ime_chars":20,"direct_chars":5,"commits":2,"paste_chars":300},
                "2026-01-10":{"ime_chars":20,"direct_chars":5,"commits":2,"paste_chars":40},
                "2026-01-15":{"ime_chars":800,"direct_chars":200,"commits":9,"paste_chars":500}
            }}"#,
        );
        let today = Date::from_calendar_date(2026, Month::January, 15).unwrap();
        let start = today - Duration::days(29);
        merge_typing_stats(&mut snap, typing, today, start);
        assert_eq!(
            (
                snap.manual_today_chars,
                snap.manual_today_ime,
                snap.manual_today_direct
            ),
            (1000, 800, 200)
        );
        // Paste uses exactly the manual windows: week = 01-10 + 01-15, all = every day.
        assert_eq!(
            (
                snap.paste_today_chars,
                snap.paste_week_chars,
                snap.paste_total_chars
            ),
            (500, 540, 1840)
        );
        assert_eq!(
            (snap.manual_week_chars, snap.manual_total_chars),
            (1025, 1060)
        );
        let by_date =
            |date: &str| snap.daily.iter().find(|day| day.date == date).unwrap();
        assert_eq!(
            (
                by_date("2026-01-01").manual_paste_chars,
                by_date("2026-01-08").manual_paste_chars,
                by_date("2026-01-10").manual_paste_chars,
                by_date("2026-01-15").manual_paste_chars
            ),
            (1000, 300, 40, 500)
        );
        // Paste never enters the manual number of a day.
        assert_eq!(
            (
                by_date("2026-01-15").manual_chars,
                by_date("2026-01-15").manual_ime_chars,
                by_date("2026-01-15").manual_direct_chars
            ),
            (1000, 800, 200)
        );

        let json = build_summary_json("idle", &snap, &ConfigSnapshot::default());
        assert_eq!(json["paste_today_chars"], 500);
        assert_eq!(json["paste_week_chars"], 540);
        assert_eq!(json["paste_total_chars"], 1840);
        // `spark7_*` are relative to the real clock, so only the array shape is stable here.
        assert_eq!(json["spark7_paste"].as_array().unwrap().len(), 7);
    }

    #[test]
    fn local_totals_keep_old_records_and_streaks_across_the_chart_boundary() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE recognition_history(created_at TEXT, character_count INTEGER, duration_seconds REAL);
             INSERT INTO recognition_history VALUES
             ('2026-01-01T02:00:00Z', 100, 10), ('2026-01-09T23:00:00Z', 8, 1),
             ('2026-01-10T23:00:00Z', 12, 2), ('2026-01-11T23:00:00Z', 15, 3),
             ('2026-01-12T04:00:00Z', 5, 4), ('unknown', 1, NULL);",
        )
        .unwrap();
        let today = Date::from_calendar_date(2026, Month::January, 12).unwrap();
        let stats = history_totals(&conn, today, today, "+60 minutes");
        assert_eq!(
            (stats.total_chars, stats.total_records, stats.total_duration),
            (141, 6, 20.)
        );
        assert_eq!(
            (stats.today_chars, stats.today_records, stats.today_duration),
            (20, 2, 7.)
        );
        assert_eq!(
            (stats.week_chars, stats.week_records, stats.prev_week_chars),
            (40, 4, 100)
        );
        assert_eq!(
            (
                stats.active_days,
                stats.streak_current,
                stats.streak_longest
            ),
            (4, 3, 3)
        );
        assert_eq!(stats.daily.len(), 1);
        assert_eq!(stats.daily[0].date, "2026-01-12");
    }
}

/// One chronological scan supplies totals and streaks, including history before
/// the chart window. Undated rows still contribute to lifetime totals.
fn history_totals(conn: &Connection, today: Date, start: Date, tz: &str) -> StatsSnapshot {
    let mut snap = StatsSnapshot::default();
    let mut previous: Option<Date> = None;
    let mut run = 0;
    if let Ok(mut stmt) = conn.prepare(
        "SELECT COALESCE(date(created_at, ?1), '') AS day,
                COUNT(*), COALESCE(SUM(character_count), 0), COALESCE(SUM(duration_seconds), 0.0)
         FROM recognition_history GROUP BY day ORDER BY day",
    ) && let Ok(rows) = stmt.query_map([tz], |row| {
        Ok(DailyBucket {
            date: row.get(0)?,
            records: row.get(1)?,
            characters: row.get(2)?,
            duration_seconds: row.get(3)?,
            ..Default::default()
        })
    }) {
        for day in rows.flatten() {
            snap.total_records += day.records;
            snap.total_chars += day.characters;
            snap.total_duration += day.duration_seconds;
            let Some(date) = parse_ymd(&day.date) else {
                continue;
            };
            run = if previous.and_then(Date::next_day) == Some(date) {
                run + 1
            } else {
                1
            };
            previous = Some(date);
            snap.active_days += 1;
            snap.streak_longest = snap.streak_longest.max(run);
            if date == today {
                snap.today_chars = day.characters;
                snap.today_records = day.records;
                snap.today_duration = day.duration_seconds;
            }
            match (today - date).whole_days() {
                0..=6 => {
                    snap.week_chars += day.characters;
                    snap.week_records += day.records;
                }
                7..=13 => snap.prev_week_chars += day.characters,
                _ => {}
            }
            if date >= start {
                snap.daily.push(day);
            }
        }
    }
    if previous == Some(today) || previous.and_then(Date::next_day) == Some(today) {
        snap.streak_current = run;
    }
    snap
}

/// Tray tooltips need only voice totals. Skip manual typing, providers and recent text.
pub fn load_tray_stats() -> StatsSnapshot {
    let offset = local_utc_offset();
    let today = OffsetDateTime::now_utc().to_offset(offset).date();
    let tz = format!("{:+} minutes", offset.whole_minutes());
    open_db().map_or_else(StatsSnapshot::default, |conn| {
        history_totals(&conn, today, today, &tz)
    })
}

pub fn load_stats(days: i64, recent_limit: i64) -> StatsSnapshot {
    let days = days.clamp(30, 365);
    let offset = local_utc_offset();
    let today = OffsetDateTime::now_utc().to_offset(offset).date();
    let start_date = today - Duration::days(days - 1);
    let tz_mod = format!("{:+} minutes", offset.whole_minutes());
    let conn = open_db();
    let mut snap = conn.as_ref().map_or_else(StatsSnapshot::default, |conn| {
        history_totals(conn, today, start_date, &tz_mod)
    });
    merge_typing_stats(&mut snap, load_typing_stats(), today, start_date);
    let Some(conn) = conn else { return snap };
    let start_str = format_ymd(start_date);
    let utc_cutoff = (OffsetDateTime::now_utc() - Duration::days(days + 1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();

    if let Ok(mut stmt) = conn.prepare(
        "SELECT COALESCE(asr_provider, ''), COUNT(*) FROM recognition_history
         WHERE created_at >= ?2 AND substr(datetime(created_at, ?1), 1, 10) >= ?3
         GROUP BY 1 ORDER BY 2 DESC",
    ) && let Ok(rows) = stmt.query_map(params![tz_mod, utc_cutoff, start_str], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    }) {
        for (k, n) in rows.flatten() {
            if !k.is_empty() {
                snap.providers.push((k, n));
            }
        }
    }
    if let Ok(mut stmt) = conn.prepare(
        "SELECT id, created_at, COALESCE(duration_seconds, 0.0), final_text,
                COALESCE(character_count, 0), COALESCE(processing_mode, 'quick'),
                COALESCE(asr_provider, '')
         FROM recognition_history ORDER BY created_at DESC, id DESC LIMIT ?1",
    ) && let Ok(rows) = stmt.query_map(params![recent_limit], |r| {
        Ok(HistoryRow {
            id: r.get(0)?,
            created_at: r.get(1)?,
            duration_seconds: r.get(2)?,
            final_text: r.get::<_, String>(3)?.into(),
            character_count: r.get(4)?,
            processing_mode: r.get(5)?,
            asr_provider: r.get(6)?,
        })
    }) {
        snap.recent = rows.flatten().collect();
    }

    snap
}

pub fn load_config() -> ConfigSnapshot {
    ConfigSnapshot::parse(&std::fs::read_to_string(config_path()).unwrap_or_default())
}

impl ConfigSnapshot {
    pub(crate) fn parse(raw: &str) -> Self {
        // Ignore vocabulary and credentials. Read each setting independently so
        // an invalid sibling cannot override an explicit console disable flag.
        #[derive(Default, Deserialize)]
        struct Sections {
            asr: Option<toml::Value>,
            hotkey: Option<toml::Value>,
            console: Option<toml::Value>,
        }
        let sections = toml::from_str::<Sections>(raw).unwrap_or_default();
        let console = |key: &str| sections.console.as_ref()?.get(key);
        let key = sections
            .hotkey
            .as_ref()
            .and_then(|s| s.get("key")?.as_str())
            .unwrap_or("未设置");
        Self {
            streaming_backend: sections
                .asr
                .as_ref()
                .and_then(|s| s.get("streaming_backend")?.as_str())
                .unwrap_or("local-offline")
                .into(),
            hotkey: key.strip_prefix("KEY_").unwrap_or(key).into(),
            console_enabled: console("enabled")
                .and_then(toml::Value::as_bool)
                .unwrap_or(true),
            console_host: console("host")
                .and_then(toml::Value::as_str)
                .unwrap_or("127.0.0.1")
                .into(),
            console_port: console("port")
                .and_then(toml::Value::as_integer)
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(8790),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RawTranscript {
    authoritative_text: String,
    partial_text: String,
    confirmed_segments: Vec<String>,
    is_final: bool,
}

/// The same two display runs serve snapshots, live events and the fallback bus.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(from = "RawTranscript")]
pub struct Transcript {
    pub confirmed: gpui::SharedString,
    pub partial: gpui::SharedString,
    pub is_final: bool,
}

impl From<RawTranscript> for Transcript {
    fn from(raw: RawTranscript) -> Self {
        let mut segments = raw.confirmed_segments.into_iter();
        let mut partial = raw.partial_text;
        let confirmed = if raw.is_final && !raw.authoritative_text.is_empty() {
            raw.authoritative_text
        } else {
            let mut text = segments.next().unwrap_or_default();
            text.extend(segments);
            if raw.is_final {
                text.push_str(&partial);
            } else if text.is_empty() && partial.is_empty() {
                text = raw.authoritative_text;
            }
            text
        };
        if raw.is_final {
            partial = String::new();
        }
        Self {
            confirmed: confirmed.into(),
            partial: partial.into(),
            is_final: raw.is_final,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct BusInjection {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub method: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonEvent {
    #[serde(skip)]
    Connected(String),
    #[serde(skip)]
    Disconnected,
    State {
        state: String,
        #[serde(default)]
        mode: String,
    },
    Paused {
        paused: bool,
    },
    Level {
        rms: f32,
    },
    Transcript {
        transcript: Transcript,
    },
    Finalized {
        injection: BusInjection,
    },
    #[serde(rename = "session", alias = "completed")]
    SessionDone {},
    Cancelled,
    #[serde(rename = "warning", alias = "error")]
    Message {
        message: String,
    },
    #[serde(other)]
    Other,
}

/// Synchronous status probe for CLI and background discovery.
pub fn query_initial_daemon_state() -> String {
    query_controller_string("Status").unwrap_or_else(|| "down".to_owned())
}

pub fn query_controller_string(method: &str) -> Option<String> {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return None;
    };
    rt.block_on(async {
        let fut = async {
            let conn = zbus::Connection::session().await.ok()?;
            let reply = conn
                .call_method(Some(BUS_NAME), OBJECT_PATH, Some(INTERFACE), method, &())
                .await
                .ok()?;
            reply.body().deserialize::<String>().ok()
        };
        tokio::time::timeout(std::time::Duration::from_millis(350), fut)
            .await
            .ok()
            .flatten()
    })
}

/// Build the compact JSON summary consumed by Noctalia's top-bar widget and
/// attached popup panel (`voiceless-ui --summary-json`).
pub fn build_summary_json(
    state: &str,
    stats: &StatsSnapshot,
    cfg: &ConfigSnapshot,
) -> serde_json::Value {
    let offset = local_utc_offset();
    let today = OffsetDateTime::now_utc().to_offset(offset).date();
    let mut spark7 = [0; 7];
    let mut spark7_manual = [0; 7];
    let mut spark7_paste = [0; 7];
    for day in stats.daily.iter().rev() {
        let Some(date) = parse_ymd(&day.date) else {
            continue;
        };
        let ago = (today - date).whole_days();
        if ago > 6 {
            break;
        }
        if ago >= 0 {
            let index = 6 - ago as usize;
            spark7[index] = day.characters;
            spark7_manual[index] = day.manual_chars;
            spark7_paste[index] = day.manual_paste_chars;
        }
    }
    let today_combined = stats.today_chars.saturating_add(stats.manual_today_chars);
    let voice_share_pct: i64 = if today_combined > 0 {
        ((stats.today_chars as f64 / today_combined as f64) * 100.0).round() as i64
    } else {
        0
    };
    let prov_total: i64 = stats.providers.iter().map(|(_, n)| *n).sum::<i64>().max(1);
    let providers: Vec<serde_json::Value> = stats
        .providers
        .iter()
        .take(5)
        .map(|(id, count)| {
            let pct = ((*count as f64 / prov_total as f64) * 100.0).round() as i64;
            serde_json::json!({
                "id": id,
                "label": backend_label(id),
                "count": count,
                "pct": pct,
            })
        })
        .collect();

    let recent: Vec<serde_json::Value> = stats
        .recent
        .iter()
        .take(15)
        .map(|r| {
            serde_json::json!({
                "id": r.id,
                "text": r.final_text.as_ref(),
                "chars": r.character_count,
                "time": fmt_short_time(&r.created_at),
                "duration": fmt_duration(r.duration_seconds),
                "provider": backend_label(&r.asr_provider),
            })
        })
        .collect();

    let avg_cpm = if stats.total_duration > 5.0 {
        ((stats.total_chars as f64 / stats.total_duration) * 60.0).round() as i64
    } else {
        0
    };

    serde_json::json!({
        "date": format_ymd(today),
        "state": state,
        "today_chars": stats.today_chars,
        "today_recs": stats.today_records,
        "today_dur": stats.today_duration,
        "week_chars": stats.week_chars,
        "week_recs": stats.week_records,
        "total_chars": stats.total_chars,
        "total_recs": stats.total_records,
        "manual_today_chars": stats.manual_today_chars,
        "manual_today_ime": stats.manual_today_ime,
        "manual_today_direct": stats.manual_today_direct,
        "manual_week_chars": stats.manual_week_chars,
        "manual_total_chars": stats.manual_total_chars,
        "paste_today_chars": stats.paste_today_chars,
        "paste_week_chars": stats.paste_week_chars,
        "paste_total_chars": stats.paste_total_chars,
        "voice_share_pct": voice_share_pct,
        "streak": stats.streak_current,
        "streak_longest": stats.streak_longest,
        "active_days": stats.active_days,
        "avg_cpm": avg_cpm,
        "backend": backend_label(&cfg.streaming_backend),
        "hotkey": cfg.hotkey,
        "spark7": spark7,
        "spark7_manual": spark7_manual,
        "spark7_paste": spark7_paste,
        "providers": providers,
        "recent": recent,
    })
}

async fn publish_bus_status(proxy: &zbus::Proxy<'_>, tx: &crate::inbox::Sender<DaemonEvent>) {
    let status = tokio::time::timeout(std::time::Duration::from_millis(500), async {
        let state: String = proxy.call("Status", &()).await?;
        let paused: bool = proxy.call("Paused", &()).await?;
        Ok::<_, zbus::Error>((state, paused))
    })
    .await;
    if let Ok(Ok((state, paused))) = status {
        let _ = tx.send(DaemonEvent::Connected(state));
        let _ = tx.send(DaemonEvent::Paused { paused });
    } else {
        let _ = tx.send(DaemonEvent::Disconnected);
    }
}

/// The window yields the bus subscription while it has a console snapshot.
pub fn spawn_daemon_bridge(
    tx: crate::inbox::Sender<DaemonEvent>,
) -> tokio::sync::watch::Sender<bool> {
    let (enabled, mut requested) = tokio::sync::watch::channel(true);
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("desktop bus runtime")
            .block_on(async move {
                while requested.wait_for(|enabled| *enabled).await.is_ok() {
                    tokio::select! {
                        result = requested.changed() => if result.is_err() { break; },
                        _ = watch_bus(&tx) => {
                            let _ = tx.send(DaemonEvent::Disconnected);
                            if requested.changed().await.is_err() { break; }
                        }
                    }
                }
            });
    });
    enabled
}

async fn watch_bus(tx: &crate::inbox::Sender<DaemonEvent>) -> zbus::Result<()> {
    let conn = zbus::Connection::session().await?;
    let proxy = zbus::Proxy::new(&conn, BUS_NAME, OBJECT_PATH, INTERFACE).await?;
    let mut stream = proxy.receive_signal("Event").await?;
    let mut owners = proxy.receive_owner_changed().await?;
    publish_bus_status(&proxy, tx).await;
    loop {
        tokio::select! {
            owner = owners.next() => {
                if owner.is_none() { break; }
                publish_bus_status(&proxy, tx).await;
            }
            message = stream.next() => {
                let Some(message) = message else { break };
                if let Ok(line) = message.body().deserialize::<&str>()
                    && let Ok(event) = serde_json::from_str::<DaemonEvent>(line)
                    && !matches!(event, DaemonEvent::Other)
                    && tx.send(event).is_err()
                {
                    break;
                }
            }
        }
    }
    Ok(())
}
