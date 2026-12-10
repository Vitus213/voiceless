//! Direct SQLite history & config reader/writer + D-Bus daemon client.
//!
//! Talks directly to `~/.local/share/voiceless/history.sqlite3` (WAL),
//! `~/.config/voiceless/config.toml`, and `dev.voiceless.Daemon` on the
//! user D-Bus session bus — zero HTTP overhead.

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

#[derive(Debug, Clone, Default)]
pub struct TypingDayStats {
    pub ime_chars: i64,
    pub direct_chars: i64,
    #[allow(dead_code)]
    pub commits: i64,
}

impl TypingDayStats {
    pub fn total_chars(&self) -> i64 {
        self.ime_chars.saturating_add(self.direct_chars)
    }
}

#[derive(Debug, Clone)]
pub struct DailyBucket {
    pub date: String,
    pub records: i64,
    pub characters: i64,
    pub duration_seconds: f64,
    pub manual_chars: i64,
    pub manual_ime_chars: i64,
    pub manual_direct_chars: i64,
}

#[derive(Debug, Clone)]
pub struct HistoryRow {
    pub id: String,
    pub created_at: String,
    pub duration_seconds: f64,
    pub final_text: String,
    pub character_count: i64,
    pub processing_mode: String,
    pub asr_provider: String,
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
    pub daily: Vec<DailyBucket>,
    pub providers: Vec<(String, i64)>,
    pub recent: Vec<HistoryRow>,
}
#[derive(Debug, Clone, Default)]
pub struct ConfigSnapshot {
    pub streaming_backend: String,
    pub local_model: String,
    pub hotkey: String,
    pub inject_prefer: String,
    pub save_history: bool,
    pub save_audio: bool,
    pub remove_fillers: bool,
    pub strip_trailing_period: bool,
    pub pause_media: bool,
    pub cues: bool,
}

#[derive(Debug, Clone)]
pub enum DaemonEvent {
    Connected(String),
    Disconnected,
    State {
        state: String,
        mode: String,
    },
    Level(f32),
    Transcript {
        confirmed: String,
        partial: String,
        is_final: bool,
    },
    Finalized {
        ok: bool,
        method: String,
    },
    SessionDone,
    Message(String),
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("voiceless")
}

pub fn config_path() -> PathBuf {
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

fn parse_ymd(value: &str) -> Option<Date> {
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
#[derive(Debug, Deserialize)]
struct RawTypingStatsFile {
    #[serde(default)]
    days: BTreeMap<String, RawTypingDay>,
}

#[derive(Debug, Deserialize)]
struct RawTypingDay {
    #[serde(default)]
    ime_chars: i64,
    #[serde(default)]
    direct_chars: i64,
    #[serde(default)]
    commits: i64,
}

/// Parse `typing_stats.json` (or `GetTypingStats` D-Bus payload) into a date-keyed map.
/// Malformed or empty payloads degrade gracefully to an empty map.
pub fn parse_typing_stats_json(raw: &str) -> BTreeMap<String, TypingDayStats> {
    let Ok(parsed) = serde_json::from_str::<RawTypingStatsFile>(raw) else {
        return BTreeMap::new();
    };
    parsed
        .days
        .into_iter()
        .map(|(k, v)| {
            (
                k,
                TypingDayStats {
                    ime_chars: v.ime_chars.max(0),
                    direct_chars: v.direct_chars.max(0),
                    commits: v.commits.max(0),
                },
            )
        })
        .collect()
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
    typing: &BTreeMap<String, TypingDayStats>,
    today: Date,
) {
    if typing.is_empty() {
        return;
    }
    let today_key = format_ymd(today);
    if let Some(t) = typing.get(&today_key) {
        snap.manual_today_ime = t.ime_chars;
        snap.manual_today_direct = t.direct_chars;
        snap.manual_today_chars = t.total_chars();
    }
    snap.manual_total_chars = typing.values().map(TypingDayStats::total_chars).sum();
    snap.manual_week_chars = (0..7_i64)
        .filter_map(|i| typing.get(&format_ymd(today - Duration::days(i))))
        .map(TypingDayStats::total_chars)
        .sum();

    let mut by_date: BTreeMap<String, DailyBucket> =
        snap.daily.drain(..).map(|d| (d.date.clone(), d)).collect();
    for (date, td) in typing {
        let entry = by_date.entry(date.clone()).or_insert_with(|| DailyBucket {
            date: date.clone(),
            records: 0,
            characters: 0,
            duration_seconds: 0.0,
            manual_chars: 0,
            manual_ime_chars: 0,
            manual_direct_chars: 0,
        });
        entry.manual_ime_chars = td.ime_chars;
        entry.manual_direct_chars = td.direct_chars;
        entry.manual_chars = td.total_chars();
    }
    snap.daily = by_date.into_values().collect();
}

pub fn load_stats(days: i64, recent_limit: i64) -> StatsSnapshot {
    let days = days.clamp(30, 365);
    let mut snap = StatsSnapshot::default();
    let offset = local_utc_offset();
    let today = OffsetDateTime::now_utc().to_offset(offset).date();
    let typing = load_typing_stats();
    let Some(conn) = open_db() else {
        merge_typing_stats(&mut snap, &typing, today);
        return snap;
    };
    if let Ok((recs, chars, dur)) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(character_count), 0), COALESCE(SUM(duration_seconds), 0.0) FROM recognition_history",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?)),
    ) {
        snap.total_records = recs;
        snap.total_chars = chars;
        snap.total_duration = dur;
    }

    let offset = local_utc_offset();
    let tz_mins = offset.whole_minutes();
    let tz_mod = format!("{tz_mins:+} minutes");
    let today = OffsetDateTime::now_utc().to_offset(offset).date();
    let start_date = today - Duration::days(days - 1);
    let start_str = format_ymd(start_date);
    let utc_cutoff = (OffsetDateTime::now_utc() - Duration::days(days + 1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();

    let mut by_date: BTreeMap<String, DailyBucket> = BTreeMap::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT substr(datetime(created_at, ?1), 1, 10) AS day,
                COUNT(*), COALESCE(SUM(character_count), 0), COALESCE(SUM(duration_seconds), 0.0)
         FROM recognition_history
         WHERE created_at >= ?2
         GROUP BY day HAVING day >= ?3 ORDER BY day ASC",
    ) && let Ok(rows) = stmt.query_map(params![tz_mod, utc_cutoff, start_str], |r| {
        Ok(DailyBucket {
            date: r.get(0)?,
            records: r.get(1)?,
            characters: r.get(2)?,
            duration_seconds: r.get(3)?,
            manual_chars: 0,
            manual_ime_chars: 0,
            manual_direct_chars: 0,
        })
    }) {
        for b in rows.flatten() {
            by_date.insert(b.date.clone(), b);
        }
    }

    let today_key = format_ymd(today);
    if let Some(t) = by_date.get(&today_key) {
        snap.today_chars = t.characters;
        snap.today_records = t.records;
        snap.today_duration = t.duration_seconds;
    }

    for i in 0..7_i64 {
        if let Some(d) = by_date.get(&format_ymd(today - Duration::days(i))) {
            snap.week_chars += d.characters;
            snap.week_records += d.records;
        }
        if let Some(d) = by_date.get(&format_ymd(today - Duration::days(i + 7))) {
            snap.prev_week_chars += d.characters;
        }
    }
    snap.daily = by_date.into_values().collect();
    merge_typing_stats(&mut snap, &typing, today);
    let mut providers: Vec<(String, i64)> = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT COALESCE(asr_provider, ''), COUNT(*) FROM recognition_history
         WHERE created_at >= ?2 AND substr(datetime(created_at, ?1), 1, 10) >= ?3
         GROUP BY 1 ORDER BY 2 DESC",
    ) && let Ok(rows) = stmt.query_map(params![tz_mod, utc_cutoff, start_str], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    }) {
        for (k, n) in rows.flatten() {
            if !k.is_empty() {
                providers.push((k, n));
            }
        }
    }
    snap.providers = providers;

    // Streaks over all dates
    let mut all_dates = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT substr(datetime(created_at, ?1), 1, 10) AS day
         FROM recognition_history WHERE day IS NOT NULL ORDER BY day ASC",
    ) && let Ok(rows) = stmt.query_map(params![tz_mod], |r| r.get::<_, String>(0))
    {
        for s in rows.flatten() {
            if let Some(d) = parse_ymd(&s) {
                all_dates.push(d);
            }
        }
    }
    snap.active_days = all_dates.len() as i64;
    if !all_dates.is_empty() {
        let mut longest = 1_i64;
        let mut run = 1_i64;
        for w in all_dates.windows(2) {
            if w[0].next_day() == Some(w[1]) {
                run += 1;
                longest = longest.max(run);
            } else {
                run = 1;
            }
        }
        let last = *all_dates.last().unwrap();
        snap.streak_longest = longest;
        snap.streak_current = if last == today || last.next_day() == Some(today) {
            run
        } else {
            0
        };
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
            final_text: r.get(3)?,
            character_count: r.get(4)?,
            processing_mode: r.get(5)?,
            asr_provider: r.get(6)?,
        })
    }) {
        snap.recent = rows.flatten().collect();
    }

    snap
}

pub fn delete_record(id: &str) -> bool {
    let Some(conn) = open_db() else {
        return false;
    };
    let audio: Option<String> = conn
        .query_row(
            "SELECT audio_path FROM recognition_history WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    let ok = conn
        .execute("DELETE FROM recognition_history WHERE id = ?1", params![id])
        .is_ok_and(|n| n > 0);
    if ok && let Some(path) = audio {
        let _ = std::fs::remove_file(path);
    }
    ok
}

pub fn load_config() -> ConfigSnapshot {
    let path = config_path();
    let mut cfg = ConfigSnapshot {
        streaming_backend: "local-offline".to_owned(),
        local_model: "qwen3-asr-1.7b-gguf".to_owned(),
        hotkey: "未设置".to_owned(),
        inject_prefer: "fcitx5".to_owned(),
        save_history: true,
        save_audio: false,
        remove_fillers: true,
        strip_trailing_period: false,
        pause_media: false,
        cues: true,
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return cfg;
    };
    let Ok(doc) = raw.parse::<toml::Table>() else {
        return cfg;
    };
    if let Some(t) = doc.get("asr").and_then(|v| v.as_table())
        && let Some(s) = t.get("streaming_backend").and_then(|v| v.as_str())
    {
        cfg.streaming_backend = s.to_owned();
    }
    if let Some(t) = doc.get("local").and_then(|v| v.as_table())
        && let Some(s) = t.get("model").and_then(|v| v.as_str())
    {
        cfg.local_model = s.to_owned();
    }
    if let Some(t) = doc.get("hotkey").and_then(|v| v.as_table())
        && let Some(s) = t.get("key").and_then(|v| v.as_str())
    {
        cfg.hotkey = s.strip_prefix("KEY_").unwrap_or(s).to_owned();
    }
    if let Some(t) = doc.get("inject").and_then(|v| v.as_table())
        && let Some(s) = t.get("prefer").and_then(|v| v.as_str())
    {
        cfg.inject_prefer = s.to_owned();
    }
    if let Some(t) = doc.get("history").and_then(|v| v.as_table()) {
        if let Some(b) = t.get("enabled").and_then(|v| v.as_bool()) {
            cfg.save_history = b;
        }
        if let Some(b) = t.get("save_audio").and_then(|v| v.as_bool()) {
            cfg.save_audio = b;
        }
    }
    if let Some(t) = doc.get("text").and_then(|v| v.as_table()) {
        if let Some(b) = t.get("remove_fillers").and_then(|v| v.as_bool()) {
            cfg.remove_fillers = b;
        }
        if let Some(b) = t.get("strip_trailing_period").and_then(|v| v.as_bool()) {
            cfg.strip_trailing_period = b;
        }
    }
    if let Some(t) = doc.get("audio").and_then(|v| v.as_table()) {
        if let Some(b) = t.get("pause_media").and_then(|v| v.as_bool()) {
            cfg.pause_media = b;
        }
        if let Some(b) = t.get("cues").and_then(|v| v.as_bool()) {
            cfg.cues = b;
        }
    }
    cfg
}

/// Patch one boolean key inside `[section]` of `config.toml`, preserving comments.
pub fn patch_bool_config(section: &str, key: &str, value: bool) -> Result<(), String> {
    let path = config_path();
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut doc = existing
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| e.to_string())?;
    if !doc.contains_key(section) {
        doc[section] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    doc[section][key] = toml_edit::value(value);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, doc.to_string()).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Patch one string key inside `[section]` of `config.toml`, preserving comments.
pub fn patch_str_config(section: &str, key: &str, value: &str) -> Result<(), String> {
    let path = config_path();
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut doc = existing
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| e.to_string())?;
    if !doc.contains_key(section) {
        doc[section] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    doc[section][key] = toml_edit::value(value);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, doc.to_string()).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[derive(Deserialize)]
struct RawTranscript {
    #[serde(default)]
    authoritative_text: String,
    #[serde(default)]
    partial_text: String,
    #[serde(default)]
    confirmed_segments: Vec<String>,
    #[serde(default)]
    is_final: bool,
}

#[derive(Deserialize)]
struct RawInjection {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    method: String,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RawEvent {
    State {
        state: String,
        #[serde(default)]
        mode: String,
    },
    Level {
        rms: f32,
    },
    Transcript {
        transcript: RawTranscript,
    },
    Finalized {
        injection: Option<RawInjection>,
    },
    Session {},
    Completed,
    Cancelled,
    Warning {
        message: String,
    },
    Error {
        message: String,
    },
    #[serde(other)]
    Other,
}

pub enum DaemonCmd {
    Toggle(String),
    Stop,
    Cancel,
}

/// Fast synchronous one-shot D-Bus `Status` probe at startup so the UI opens
/// immediately with `"idle"` / `"recording"` / `"down"` instead of flickering
/// `"连接中"`.
pub fn query_initial_daemon_state() -> String {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return "down".to_owned();
    };
    rt.block_on(async {
        let fut = async {
            let conn = zbus::Connection::session().await.ok()?;
            let reply = conn
                .call_method(Some(BUS_NAME), OBJECT_PATH, Some(INTERFACE), "Status", &())
                .await
                .ok()?;
            reply.body().deserialize::<String>().ok()
        };
        match tokio::time::timeout(std::time::Duration::from_millis(350), fut).await {
            Ok(Some(state)) => state,
            _ => "down".to_owned(),
        }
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
    let by_date: BTreeMap<&str, (i64, i64)> = stats
        .daily
        .iter()
        .map(|d| (d.date.as_str(), (d.characters, d.manual_chars)))
        .collect();
    let spark7: Vec<i64> = (0..7_i64)
        .rev()
        .map(|i| {
            let key = format_ymd(today - Duration::days(i));
            by_date.get(key.as_str()).map_or(0, |v| v.0)
        })
        .collect();
    let spark7_manual: Vec<i64> = (0..7_i64)
        .rev()
        .map(|i| {
            let key = format_ymd(today - Duration::days(i));
            by_date.get(key.as_str()).map_or(0, |v| v.1)
        })
        .collect();
    let today_combined = stats.today_chars + stats.manual_today_chars;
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
                "text": r.final_text,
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
        "voice_share_pct": voice_share_pct,
        "streak": stats.streak_current,
        "streak_longest": stats.streak_longest,
        "active_days": stats.active_days,
        "avg_cpm": avg_cpm,
        "backend": backend_label(&cfg.streaming_backend),
        "hotkey": cfg.hotkey,
        "spark7": spark7,
        "spark7_manual": spark7_manual,
        "providers": providers,
        "recent": recent,
    })
}

/// Spawn a lightweight Tokio worker thread to watch D-Bus `Event` signals
/// and dispatch `Toggle`/`Stop`/`Cancel` calls to `dev.voiceless.Daemon`.
pub fn spawn_daemon_bridge(
    tx: std::sync::mpsc::Sender<DaemonEvent>,
) -> std::sync::mpsc::Sender<DaemonCmd> {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<DaemonCmd>();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio rt");
        rt.block_on(async move {
            let Ok(conn) = zbus::Connection::session().await else {
                let _ = tx.send(DaemonEvent::Disconnected);
                return;
            };

            // Initial status query
            if let Ok(reply) = conn
                .call_method(Some(BUS_NAME), OBJECT_PATH, Some(INTERFACE), "Status", &())
                .await
            {
                if let Ok(st) = reply.body().deserialize::<String>() {
                    let _ = tx.send(DaemonEvent::Connected(st));
                }
            } else {
                let _ = tx.send(DaemonEvent::Disconnected);
            }

            // Command dispatch task
            let cmd_conn = conn.clone();
            let cmd_tx_ev = tx.clone();
            tokio::task::spawn_blocking(move || {
                while let Ok(cmd) = cmd_rx.recv() {
                    let c = cmd_conn.clone();
                    let ev = cmd_tx_ev.clone();
                    tokio::runtime::Handle::current().spawn(async move {
                        let res = match cmd {
                            DaemonCmd::Toggle(mode) => {
                                c.call_method(
                                    Some(BUS_NAME),
                                    OBJECT_PATH,
                                    Some(INTERFACE),
                                    "Toggle",
                                    &(mode,),
                                )
                                .await
                            }
                            DaemonCmd::Stop => {
                                c.call_method(
                                    Some(BUS_NAME),
                                    OBJECT_PATH,
                                    Some(INTERFACE),
                                    "Stop",
                                    &(),
                                )
                                .await
                            }
                            DaemonCmd::Cancel => {
                                c.call_method(
                                    Some(BUS_NAME),
                                    OBJECT_PATH,
                                    Some(INTERFACE),
                                    "Cancel",
                                    &(),
                                )
                                .await
                            }
                        };
                        if let Err(err) = res {
                            let _ = ev.send(DaemonEvent::Message(format!("控制失败: {err}")));
                        }
                    });
                }
            });

            // Subscribe to D-Bus Event signal stream
            let Ok(rule) = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface(INTERFACE)
                .and_then(|b| b.member("Event"))
                .and_then(|b| b.path(OBJECT_PATH))
                .map(|b| b.build())
            else {
                return;
            };
            let Ok(mut stream) = zbus::MessageStream::for_match_rule(rule, &conn, None).await
            else {
                return;
            };
            while let Some(Ok(msg)) = stream.next().await {
                let Ok(line) = msg.body().deserialize::<String>() else {
                    continue;
                };
                let Ok(parsed) = serde_json::from_str::<RawEvent>(&line) else {
                    continue;
                };
                let mapped = match parsed {
                    RawEvent::State { state, mode } => Some(DaemonEvent::State { state, mode }),
                    RawEvent::Level { rms } => Some(DaemonEvent::Level(rms)),
                    RawEvent::Transcript { transcript } => {
                        let mut confirmed = transcript.confirmed_segments.join("");
                        let mut partial = transcript.partial_text;
                        if transcript.is_final {
                            if !transcript.authoritative_text.is_empty() {
                                confirmed = transcript.authoritative_text;
                            } else {
                                confirmed.push_str(&partial);
                            }
                            partial.clear();
                        } else if confirmed.is_empty() && partial.is_empty() {
                            confirmed = transcript.authoritative_text;
                        }
                        Some(DaemonEvent::Transcript {
                            confirmed,
                            partial,
                            is_final: transcript.is_final,
                        })
                    }
                    RawEvent::Finalized { injection } => {
                        injection.map(|inj| DaemonEvent::Finalized {
                            ok: inj.ok,
                            method: inj.method,
                        })
                    }
                    RawEvent::Session {} | RawEvent::Completed => Some(DaemonEvent::SessionDone),
                    RawEvent::Cancelled => Some(DaemonEvent::Message("已取消".to_owned())),
                    RawEvent::Warning { message } | RawEvent::Error { message } => {
                        Some(DaemonEvent::Message(message))
                    }
                    RawEvent::Other => None,
                };
                if let Some(ev) = mapped
                    && tx.send(ev).is_err()
                {
                    break;
                }
            }
        });
    });
    cmd_tx
}
