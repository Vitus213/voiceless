//! One locked, validated writer for CLI, daemon and console settings.
//! Only keyed fingerprints survive in the bounded revision history. A file
//! editor bypasses the lock, so compare again before each atomic rename.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

use super::{read_private_text, AppConfig, ConfigError, SECRETS};

const REVISIONS_REMEMBERED: usize = 256;
const WRITER_WAIT: Duration = Duration::from_secs(5);
const WRITER_POLL: Duration = Duration::from_millis(5);
const ATTEMPTS: usize = 3;
const WRITERS_BUSY: &str = "another writer is saving config.toml; try again";

/// These settings require explicit activation before the next session.
pub(crate) fn needs_engine_reload(before: &AppConfig, after: &AppConfig) -> bool {
    before.asr.streaming_backend != after.asr.streaming_backend
        || (after.asr.streaming_backend == "local-streaming"
            && before.asr.local_model_dir != after.asr.local_model_dir)
        || before.local != after.local
        || before.text.hotwords != after.text.hotwords
        || before.hotkey != after.hotkey
        || before.audio.source != after.audio.source
}

/// Keep the original text for restoration and comment-preserving edits.
pub(crate) struct ConfigFile {
    pub(crate) revision: String,
    text: String,
    pub(crate) config: AppConfig,
}

impl ConfigFile {
    fn parse(text: String) -> Result<Self, ConfigError> {
        Ok(Self {
            config: AppConfig::from_toml(&text)?,
            revision: revision_of(&text),
            text,
        })
    }

    pub(crate) fn changed_on_disk(&self, path: &Path) -> Result<Option<Self>, ConfigError> {
        let text = read_text(path)?;
        (text != self.text).then(|| Self::parse(text)).transpose()
    }
}

fn read_text(path: &Path) -> Result<String, ConfigError> {
    match read_private_text(path) {
        Err(ConfigError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

pub(crate) fn load_revision(path: &Path, required: bool) -> Result<ConfigFile, ConfigError> {
    let text = if required {
        read_private_text(path)?
    } else {
        read_text(path)?
    };
    ConfigFile::parse(text)
}

pub(crate) fn saved_revision(path: &Path) -> Result<String, ConfigError> {
    read_text(path).map(|text| revision_of(&text))
}

/// A keyed tag includes comments and credentials without exposing a way
/// to check a guessed secret. A new process gets a fresh key.
fn revision_of(text: &str) -> String {
    format!("{:x}", PROCESS_KEY.tag(text.as_bytes()))
}

/// HMAC-SHA256 with both padded key blocks already absorbed (RFC 2104).
struct Mac {
    inner: Sha256,
    outer: Sha256,
}

impl Mac {
    /// A `Mac` under `key`. The key is shorter than SHA-256's 64-byte
    /// block, so HMAC zero-pads it before the xor.
    fn new(key: [u8; 32]) -> Self {
        let mut mac = Self {
            inner: Sha256::new(),
            outer: Sha256::new(),
        };
        for byte in key {
            mac.inner.update([byte ^ 0x36]);
            mac.outer.update([byte ^ 0x5c]);
        }
        mac.inner.update([0x36; 32]);
        mac.outer.update([0x5c; 32]);
        mac
    }

    fn tag(&self, message: &[u8]) -> sha2::digest::Output<Sha256> {
        let mut inner = self.inner.clone();
        inner.update(message);
        let mut outer = self.outer.clone();
        outer.update(inner.finalize());
        outer.finalize()
    }
}

static PROCESS_KEY: LazyLock<Mac> = LazyLock::new(|| {
    let mut key = [0_u8; 32];
    getrandom::getrandom(&mut key).expect("OS random source available");
    Mac::new(key)
});

type Baseline = BTreeMap<String, sha2::digest::Output<Sha256>>;

fn fingerprints(config: &Value) -> Result<Baseline, serde_json::Error> {
    let mut fields = Baseline::new();
    let mut bytes = Vec::new();
    for (section, table) in config.as_object().expect("configuration object") {
        for (key, value) in table.as_object().expect("configuration section") {
            bytes.clear();
            serde_json::to_writer(&mut bytes, value)?;
            fields.insert(format!("{section}.{key}"), PROCESS_KEY.tag(&bytes));
        }
    }
    Ok(fields)
}

/// A response and its comparison data come from the same serialization.
/// The caller must mask credentials before returning the JSON to a client.
pub(crate) struct Snapshot {
    pub(crate) revision: String,
    pub(crate) config: Value,
    fields: Arc<Baseline>,
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Snapshot").field(&self.revision).finish()
    }
}

#[derive(Default)]
pub(crate) struct Store(Mutex<VecDeque<(String, Arc<Baseline>)>>);

pub(crate) static STORE: Store = Store(Mutex::new(VecDeque::new()));

pub(crate) struct ConfigRead {
    pub(crate) revision: String,
    pub(crate) config: Option<Value>,
}

impl Store {
    /// Check the exact bytes after the permission gate. Only a known revision
    /// has already passed validation and has a baseline for later field edits.
    pub(crate) fn read(
        &self,
        path: &Path,
        matches: impl FnOnce(&str) -> bool,
    ) -> Result<ConfigRead, UpdateError> {
        let text = read_text(path).map_err(failed)?;
        let revision = revision_of(&text);
        let unchanged = matches(&revision);
        if unchanged {
            let mut known = self.0.lock();
            if let Some(index) = known.iter().position(|(id, _)| *id == revision) {
                let entry = known.remove(index).expect("revision just found");
                known.push_front(entry);
                return Ok(ConfigRead {
                    revision,
                    config: None,
                });
            }
        }
        let config = AppConfig::from_toml(&text).map_err(failed)?;
        let snapshot = self.snapshot(revision, &config)?;
        Ok(ConfigRead {
            revision: snapshot.revision,
            config: (!unchanged).then_some(snapshot.config),
        })
    }

    fn snapshot(&self, revision: String, config: &AppConfig) -> Result<Snapshot, UpdateError> {
        let config = serde_json::to_value(config).map_err(failed)?;
        let mut known = self.0.lock();
        let entry = match known.iter().position(|(id, _)| *id == revision) {
            Some(index) => known.remove(index).expect("revision just found"),
            None => (
                revision.clone(),
                Arc::new(fingerprints(&config).map_err(failed)?),
            ),
        };
        let fields = Arc::clone(&entry.1);
        known.push_front(entry);
        known.truncate(REVISIONS_REMEMBERED);
        Ok(Snapshot {
            revision,
            config,
            fields,
        })
    }

    pub(crate) fn save(&self, path: &Path, body: &Value) -> Result<Saved, UpdateError> {
        let edit = requested_edit(body).map_err(UpdateError::Invalid)?;
        self.apply(path, edit)
    }

    fn apply(&self, path: &Path, edit: Edit<'_>) -> Result<Saved, UpdateError> {
        let _writers = lock_writers(path, WRITER_WAIT).map_err(|error| {
            if error.kind() == io::ErrorKind::WouldBlock {
                UpdateError::Busy
            } else {
                failed(error)
            }
        })?;
        for _ in 0..ATTEMPTS {
            let text = read_text(path).map_err(failed)?;
            let before = AppConfig::from_toml(&text).map_err(failed)?;
            if edit.fields.is_empty() {
                return Ok(Saved {
                    file: edit
                        .revision
                        .map(|_| self.snapshot(revision_of(&text), &before))
                        .transpose()?,
                    restart_engine: false,
                });
            }
            if let Some(revision) = edit.revision {
                let id = revision_of(&text);
                if revision != id {
                    self.check(revision, &edit.fields, self.snapshot(id, &before)?)?;
                }
            }
            let updated = patched(&text, &edit.fields).map_err(UpdateError::Invalid)?;
            let after = AppConfig::from_toml(&updated)
                .map_err(|error| UpdateError::Invalid(error.to_string()))?;
            if write_private(path, &text, &updated).map_err(failed)? {
                return Ok(Saved {
                    file: edit
                        .revision
                        .map(|_| self.snapshot(revision_of(&updated), &after))
                        .transpose()?,
                    restart_engine: needs_engine_reload(&before, &after),
                });
            }
        }
        Err(UpdateError::Failed(
            "config.toml kept changing while it was saved; nothing was written".to_owned(),
        ))
    }

    /// Unknown revisions conflict on every edited field, including absent keys.
    fn check(
        &self,
        revision: &str,
        changes: &[Field<'_>],
        current: Snapshot,
    ) -> Result<(), UpdateError> {
        let base = self
            .0
            .lock()
            .iter()
            .find(|(id, _)| id == revision)
            .map(|(_, fields)| Arc::clone(fields));
        let fields: Vec<_> = changes
            .iter()
            .map(|field| format!("{}.{}", field.section, field.key))
            .filter(|path| {
                base.as_ref()
                    .is_none_or(|old| old.get(path) != current.fields.get(path))
            })
            .collect();
        if fields.is_empty() {
            Ok(())
        } else {
            Err(UpdateError::Conflict(Conflict { fields, current }))
        }
    }
}

struct Field<'a> {
    section: &'a str,
    key: &'a str,
    value: &'a Value,
}

struct Edit<'a> {
    revision: Option<&'a str>,
    fields: Vec<Field<'a>>,
}

/// A TOML bare key, as `config.toml` names every section and field.
fn is_bare_key(text: &str) -> bool {
    let is_word = |character: char| character.is_ascii_alphanumeric() || "_-".contains(character);
    !text.is_empty() && text.chars().all(is_word)
}

/// Both patch forms borrow the request, including potentially large word lists.
fn requested_edit<'a>(body: &'a Value) -> Result<Edit<'a>, String> {
    let sections = body
        .as_object()
        .ok_or_else(|| "the patch must be an object of sections".to_owned())?;
    let mut fields = Vec::new();
    let mut push = |section: &'a str, key: &'a str, value: &'a Value| {
        if value.as_str() != Some("") || !SECRETS.contains(&(section, key)) {
            fields.push(Field {
                section,
                key,
                value,
            });
        }
    };
    let revision = if sections.contains_key("revision") || sections.contains_key("fields") {
        let other = sections
            .keys()
            .find(|key| !matches!(key.as_str(), "revision" | "fields"));
        if let Some(other) = other {
            return Err(format!(
                "a revision-aware update takes only `revision` and `fields`, not `{other}`"
            ));
        }
        let revision = sections
            .get("revision")
            .and_then(Value::as_str)
            .filter(|revision| !revision.is_empty())
            .ok_or_else(|| "`revision` must be a non-empty configuration revision".to_owned())?;
        let changes = sections
            .get("fields")
            .and_then(Value::as_object)
            .ok_or_else(|| "`fields` must be an object of `section.key` paths".to_owned())?;
        for (path, value) in changes {
            let (section, key) = path
                .split_once('.')
                .filter(|(section, key)| is_bare_key(section) && is_bare_key(key))
                .ok_or_else(|| format!("{path:?} is not a `section.key` path"))?;
            push(section, key, value);
        }
        Some(revision)
    } else {
        for (section, keys) in sections {
            let keys = keys
                .as_object()
                .ok_or_else(|| format!("[{section}] must be an object"))?;
            for (key, value) in keys {
                if !key.starts_with("has_") {
                    push(section, key, value);
                }
            }
        }
        None
    };
    Ok(Edit { revision, fields })
}

/// Preserve existing comments and layout. A null removes the key.
fn patched(text: &str, fields: &[Field<'_>]) -> Result<String, String> {
    let mut document: DocumentMut = text
        .parse()
        .map_err(|error| format!("config.toml is not valid TOML: {error}"))?;
    for field in fields {
        let table = document
            .entry(field.section)
            .or_insert(Item::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(|| format!("[{}] is not a table in config.toml", field.section))?;
        match field.value {
            Value::Null => {
                table.remove(field.key);
            }
            value => {
                let mut replacement = to_item(value)?;
                if let Some(existing) = table.get_mut(field.key) {
                    if let (Some(before), Some(after)) =
                        (existing.as_value(), replacement.as_value_mut())
                    {
                        *after.decor_mut() = before.decor().clone();
                    }
                    *existing = replacement;
                } else {
                    table.insert(field.key, replacement);
                }
            }
        }
    }
    Ok(document.to_string())
}

pub(crate) struct Saved {
    /// Only revision-aware callers need a copy of the saved JSON.
    pub(crate) file: Option<Snapshot>,
    pub(crate) restart_engine: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("config.toml was changed elsewhere after it was loaded; review {}", .fields.join(", "))]
pub(crate) struct Conflict {
    pub(crate) fields: Vec<String>,
    pub(crate) current: Snapshot,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum UpdateError {
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Conflict(Conflict),
    #[error("{0}")]
    Failed(String),
    #[error("{WRITERS_BUSY}")]
    Busy,
}

fn failed(error: impl ToString) -> UpdateError {
    UpdateError::Failed(error.to_string())
}

/// Lock the same private inode across renames. Closing the file releases it.
fn lock_writers(path: &Path, wait: Duration) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let lock = path.with_extension("toml.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(&lock).map_err(|error| {
        let reason = format!("cannot open {}: {error}", lock.display());
        io::Error::new(error.kind(), reason)
    })?;
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(WRITER_POLL);
            }
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(io::ErrorKind::WouldBlock, WRITERS_BUSY));
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
}

pub(crate) fn lock_revision(path: &Path, expected: &str) -> Result<File, String> {
    let writers = lock_writers(path, Duration::ZERO).map_err(|error| error.to_string())?;
    if saved_revision(path).map_err(|error| error.to_string())? != expected {
        return Err("a newer revision was saved before these settings could be applied".to_owned());
    }
    Ok(writers)
}

pub(crate) fn restore_revision(
    path: &Path,
    expected: &str,
    active: &ConfigFile,
) -> Result<(), String> {
    let _writers = lock_writers(path, Duration::ZERO).map_err(|error| error.to_string())?;
    let before = read_text(path).map_err(|error| error.to_string())?;
    if revision_of(&before) != expected {
        return Err("settings changed before restore; refresh and try again".to_owned());
    }
    if before != active.text
        && !write_private(path, &before, &active.text).map_err(|error| error.to_string())?
    {
        return Err("settings changed before restore; refresh and try again".to_owned());
    }
    Ok(())
}

/// JSON → `toml_edit::Item`. A non-empty array whose elements are all
/// objects becomes an array of tables (`[[text.replacements]]` blocks, the
/// way the rest of the config is written); anything else is a plain value
/// via `to_value`.
fn to_item(value: &Value) -> Result<Item, String> {
    if let Value::Array(items) = value {
        if !items.is_empty() && items.iter().all(Value::is_object) {
            let mut tables = ArrayOfTables::new();
            for item in items {
                let mut table = Table::new();
                for (key, value) in item.as_object().expect("checked above") {
                    table.insert(key, to_item(value)?);
                }
                tables.push(table);
            }
            return Ok(Item::ArrayOfTables(tables));
        }
    }
    Ok(Item::Value(to_value(value)?))
}

/// JSON → inline TOML value: bools, integers (any JSON number that fits
/// `i64`, otherwise a float), strings, arrays and inline tables. `null` is
/// only meaningful as a key's whole value (handled by `patched`), so it
/// is an error anywhere nested.
fn to_value(value: &Value) -> Result<toml_edit::Value, String> {
    Ok(match value {
        Value::Bool(flag) => (*flag).into(),
        Value::Number(number) => match number.as_i64() {
            Some(integer) => integer.into(),
            None => number
                .as_f64()
                .ok_or_else(|| format!("unsupported number {number}"))?
                .into(),
        },
        Value::String(text) => text.as_str().into(),
        Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items {
                array.push(to_value(item)?);
            }
            toml_edit::Value::Array(array)
        }
        Value::Object(fields) => {
            let mut table = toml_edit::InlineTable::new();
            for (key, value) in fields {
                table.insert(key, to_value(value)?);
            }
            toml_edit::Value::InlineTable(table)
        }
        Value::Null => return Err("null is only allowed as a key's whole value".to_owned()),
    })
}

/// Sync a 0600 temporary file next to the target. Compare again after the
/// write so a manual edit during the write can be incorporated on retry.
fn write_private(path: &Path, expected: &str, text: &str) -> Result<bool, ConfigError> {
    use std::io::Write;
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::Builder::new()
        .prefix(".voiceless-config-")
        .tempfile_in(directory)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    if read_text(path)? != expected {
        return Ok(false);
    }
    file.persist(path).map_err(|error| error.error)?;
    Ok(true)
}

#[cfg(test)]
mod tests;
