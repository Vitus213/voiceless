//! End-to-end check against a running Fcitx5 with the Voiceless bridge
//! module. Opt-in with `VOICELESS_FCITX5_BRIDGE_TEST=1`; `just bridge-test`
//! runs it inside a private D-Bus session so the desktop's Fcitx5 and the
//! focused window are never touched. Without the variable both tests print
//! "skipped" and pass.
//!
//! No fakes: the test itself plays the client application through Fcitx5's
//! D-Bus frontend (`org.fcitx.Fcitx.InputMethod1` at the portal input-method
//! path), creating and focusing an input context, then observes what Fcitx5
//! sends back to that context (`CommitString`, `UpdateFormattedPreedit`
//! signals on `org.fcitx.Fcitx.InputContext1`). Under test: `inject_text`
//! with `prefer = "fcitx5"` and the `Fcitx5Client` preedit/commit ordering.

use futures_util::StreamExt;
use voiceless::config::InjectConfig;
use voiceless::stream::inject_text;

/// Fcitx5's D-Bus frontend object (the one Wayland/portal clients use).
const FRONTEND_PATH: &str = "/org/freedesktop/portal/inputmethod";
/// Frontend interface with `CreateInputContext`.
const FRONTEND_INTERFACE: &str = "org.fcitx.Fcitx.InputMethod1";
/// Per-context interface: `FocusIn`, `SetCapability` and the signals.
const CONTEXT_INTERFACE: &str = "org.fcitx.Fcitx.InputContext1";

/// A multi-line commit through `inject_text` arrives verbatim as one
/// `CommitString` on the focused context and reports method `fcitx5`.
#[tokio::test]
async fn commit_reaches_the_focused_input_context() {
    if std::env::var_os("VOICELESS_FCITX5_BRIDGE_TEST").is_none() {
        eprintln!("skipped: set VOICELESS_FCITX5_BRIDGE_TEST=1");
        return;
    }
    let connection = zbus::Connection::session().await.expect("session bus");

    // Play the role of an application: create and focus an input context
    // through Fcitx5's D-Bus frontend.
    let reply = connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            FRONTEND_PATH,
            Some(FRONTEND_INTERFACE),
            "CreateInputContext",
            &(vec![("program", "voiceless-test")],),
        )
        .await
        .expect("create input context");
    let (context, _uuid): (zbus::zvariant::OwnedObjectPath, Vec<u8>) =
        reply.body().deserialize().expect("input context reply");

    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(CONTEXT_INTERFACE)
        .unwrap()
        .member("CommitString")
        .unwrap()
        .build();
    let mut commits = zbus::MessageStream::for_match_rule(rule, &connection, None)
        .await
        .expect("subscribe to CommitString");

    connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            context.as_str(),
            Some(CONTEXT_INTERFACE),
            "FocusIn",
            &(),
        )
        .await
        .expect("focus input context");

    let config = InjectConfig {
        prefer: "fcitx5".to_owned(),
        clipboard_fallback: false,
        ..InjectConfig::default()
    };
    let result = inject_text(&config, "你好 voiceless\n第二行").await;
    assert!(result.ok, "bridge commit failed: {result:?}");
    assert_eq!(result.method, "fcitx5");

    let message = tokio::time::timeout(std::time::Duration::from_secs(2), commits.next())
        .await
        .expect("CommitString signal within 2s")
        .expect("signal stream open")
        .expect("signal message");
    let (text,): (String,) = message.body().deserialize().expect("commit text");
    assert_eq!(text, "你好 voiceless\n第二行");
}

/// fcitx::CapabilityFlag::Preedit | FormattedPreedit: the client renders
/// preedit inline (the case for GTK/Qt apps).
const PREEDIT_CAPABILITY: u64 = (1 << 1) | (1 << 4);

/// With a preedit-capable context, the newest of two queued previews
/// ("你好世界") is shown inline, and the commit is preceded by an empty
/// preedit update: shown < cleared < commit in signal order.
#[tokio::test]
async fn preedit_shows_inline_then_clears_before_the_commit() {
    if std::env::var_os("VOICELESS_FCITX5_BRIDGE_TEST").is_none() {
        eprintln!("skipped: set VOICELESS_FCITX5_BRIDGE_TEST=1");
        return;
    }
    let connection = zbus::Connection::session().await.expect("session bus");
    let reply = connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            FRONTEND_PATH,
            Some(FRONTEND_INTERFACE),
            "CreateInputContext",
            &(vec![("program", "voiceless-preedit-test")],),
        )
        .await
        .expect("create input context");
    let (context, _uuid): (zbus::zvariant::OwnedObjectPath, Vec<u8>) =
        reply.body().deserialize().expect("input context reply");
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(CONTEXT_INTERFACE)
        .unwrap()
        .path(context.as_str())
        .unwrap()
        .build();
    let mut signals = zbus::MessageStream::for_match_rule(rule, &connection, None)
        .await
        .expect("subscribe to context signals");
    for (method, body) in [
        ("SetCapability", Some(PREEDIT_CAPABILITY)),
        ("FocusIn", None),
    ] {
        let call = match body {
            Some(flags) => {
                connection
                    .call_method(
                        Some("org.fcitx.Fcitx5"),
                        context.as_str(),
                        Some(CONTEXT_INTERFACE),
                        method,
                        &(flags,),
                    )
                    .await
            }
            None => {
                connection
                    .call_method(
                        Some("org.fcitx.Fcitx5"),
                        context.as_str(),
                        Some(CONTEXT_INTERFACE),
                        method,
                        &(),
                    )
                    .await
            }
        };
        call.unwrap_or_else(|error| panic!("{method}: {error}"));
    }

    let client = voiceless::fcitx5::Fcitx5Client::spawn();
    client.preedit("你好");
    client.preedit("你好世界");
    // Speech takes time: let the live partial land before the final commit
    // (a commit queued in the same batch would supersede it unshown).
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let reply = client.commit("你好世界。").await.expect("commit reply");
    assert!(reply.0, "commit failed: {reply:?}");

    // Collect UpdateFormattedPreedit texts and the commit, in order.
    let mut seen = Vec::new();
    while !seen
        .iter()
        .any(|entry: &String| entry.starts_with("commit:"))
    {
        let message = tokio::time::timeout(std::time::Duration::from_secs(2), signals.next())
            .await
            .expect("signal within 2s")
            .expect("stream open")
            .expect("signal");
        let header = message.header();
        match header.member().map(|member| member.as_str()) {
            Some("UpdateFormattedPreedit") => {
                let (segments, _cursor): (Vec<(String, i32)>, i32) =
                    message.body().deserialize().expect("preedit body");
                seen.push(format!(
                    "preedit:{}",
                    segments
                        .into_iter()
                        .map(|(text, _)| text)
                        .collect::<String>()
                ));
            }
            Some("CommitString") => {
                let (text,): (String,) = message.body().deserialize().expect("commit body");
                seen.push(format!("commit:{text}"));
            }
            _ => {}
        }
    }
    let commit = seen.iter().position(|entry| entry == "commit:你好世界。");
    let shown = seen.iter().position(|entry| entry == "preedit:你好世界");
    let cleared = seen.iter().rposition(|entry| entry == "preedit:");
    assert!(shown.is_some(), "newest preedit shown: {seen:?}");
    assert!(
        cleared > shown && cleared < commit,
        "preedit cleared before the commit: {seen:?}"
    );
}

#[tokio::test]
async fn guarded_preedit_and_commit_cannot_move_between_contexts() {
    if std::env::var_os("VOICELESS_FCITX5_BRIDGE_TEST").is_none() {
        eprintln!("skipped: set VOICELESS_FCITX5_BRIDGE_TEST=1");
        return;
    }
    let bus = zbus::Connection::session().await.unwrap();
    let frontend = zbus::Proxy::new(&bus, "org.fcitx.Fcitx5", FRONTEND_PATH, FRONTEND_INTERFACE)
        .await
        .unwrap();
    let mut contexts = Vec::new();
    for _ in 0..2 {
        let (path, _): (zbus::zvariant::OwnedObjectPath, Vec<u8>) = frontend
            .call("CreateInputContext", &(vec![("program", "same-program")],))
            .await
            .unwrap();
        contexts.push(path);
    }
    let first = zbus::Proxy::new(
        &bus,
        "org.fcitx.Fcitx5",
        contexts[0].as_str(),
        CONTEXT_INTERFACE,
    )
    .await
    .unwrap();
    let second = zbus::Proxy::new(
        &bus,
        "org.fcitx.Fcitx5",
        contexts[1].as_str(),
        CONTEXT_INTERFACE,
    )
    .await
    .unwrap();
    let mut commits = second.receive_signal("CommitString").await.unwrap();
    let bridge = zbus::Proxy::new(
        &bus,
        voiceless::fcitx5::SERVICE,
        voiceless::fcitx5::PATH,
        voiceless::fcitx5::INTERFACE,
    )
    .await
    .unwrap();

    first.call::<_, _, ()>("FocusIn", &()).await.unwrap();
    let (focused, original): (bool, String) = bridge.call("FocusedContext", &()).await.unwrap();
    assert!(focused);
    let visible: (bool, String) = bridge
        .call("PreeditToContext", &(&original, "preview"))
        .await
        .unwrap();
    assert!(visible.0, "{visible:?}");

    first.call::<_, _, ()>("FocusOut", &()).await.unwrap();
    second.call::<_, _, ()>("FocusIn", &()).await.unwrap();
    for method in ["PreeditToContext", "CommitToContext"] {
        let verdict: (bool, String) = bridge
            .call(method, &(&original, "foreign text"))
            .await
            .unwrap();
        assert!(
            !verdict.0 && verdict.1.contains("no longer"),
            "{method}: {verdict:?}"
        );
    }

    let (focused, current): (bool, String) = bridge.call("FocusedContext", &()).await.unwrap();
    assert!(focused && current != original);
    let commit: (bool, String) = bridge
        .call("CommitToContext", &(&current, "explicit delivery"))
        .await
        .unwrap();
    assert!(commit.0, "{commit:?}");
    let message = tokio::time::timeout(std::time::Duration::from_secs(2), commits.next())
        .await
        .unwrap()
        .unwrap();
    let (text,): (String,) = message.body().deserialize().unwrap();
    assert_eq!(text, "explicit delivery");
}

/// Fcitx5 `CapabilityFlag::Password` (1 << 3).
const PASSWORD_CAPABILITY: u64 = 1 << 3;
/// Fcitx5 `KeyState::Shift` and `KeyState::Ctrl`.
const SHIFT: u32 = 1;
const CTRL: u32 = 1 << 2;
/// X11 keysym of the acute dead key (`XK_dead_acute`).
const DEAD_ACUTE: u32 = 0xfe51;
/// X11 keysyms of Return and BackSpace.
const RETURN: u32 = 0xff0d;
const BACKSPACE: u32 = 0xff08;
/// X11 keysym of `U`: with `Control+Shift+U` it is the Unicode addon's
/// direct-mode trigger (its search-mode trigger is `Control+Alt+Shift+U`).
const KEY_U: u32 = 0x55;
/// The day `scripts/fcitx5-bridge-test.sh` seeds into the throwaway
/// Fcitx5's `typing_stats.json` before it starts, with its `ime_chars`,
/// `direct_chars`, `commits` and `paste_chars`.
const SEEDED_DAY: &str = "2000-01-01";
const SEEDED_COUNTS: (i64, i64, i64, i64) = (7, 3, 2, 5);

/// The typing statistics tests send keystrokes, and the bridge persists
/// what it counts: refuse to run them against anything but the throwaway
/// Fcitx5 of `scripts/fcitx5-bridge-test.sh`, which moves the data
/// directory to a temp dir.
fn require_sandboxed_data_dir() {
    assert!(
        std::env::var_os("XDG_DATA_HOME").is_some(),
        "refusing to write typing statistics outside the test sandbox; \
         run with scripts/fcitx5-bridge-test.sh"
    );
}

/// Play the application: create an input context through Fcitx5's D-Bus
/// frontend and give it focus.
async fn create_focused_context(
    connection: &zbus::Connection,
    program: &str,
) -> zbus::zvariant::OwnedObjectPath {
    let reply = connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            FRONTEND_PATH,
            Some(FRONTEND_INTERFACE),
            "CreateInputContext",
            &(vec![("program", program)],),
        )
        .await
        .expect("create input context");
    let (context, _uuid): (zbus::zvariant::OwnedObjectPath, Vec<u8>) =
        reply.body().deserialize().expect("input context reply");
    connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            context.as_str(),
            Some(CONTEXT_INTERFACE),
            "FocusIn",
            &(),
        )
        .await
        .expect("focus input context");
    context
}

/// One `ProcessKeyEvent(keyval, keycode, state, is_release, time)` on
/// `context`; returns whether Fcitx5 consumed the key.
async fn send_key(
    connection: &zbus::Connection,
    context: &zbus::zvariant::OwnedObjectPath,
    keyval: u32,
    state: u32,
    is_release: bool,
) -> bool {
    connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            context.as_str(),
            Some(CONTEXT_INTERFACE),
            "ProcessKeyEvent",
            &(keyval, 0_u32, state, is_release, 0_u32),
        )
        .await
        .expect("ProcessKeyEvent")
        .body()
        .deserialize::<bool>()
        .expect("ProcessKeyEvent reply")
}

/// Press and release `keyval` without modifiers.
async fn tap_key(
    connection: &zbus::Connection,
    context: &zbus::zvariant::OwnedObjectPath,
    keyval: u32,
) {
    send_key(connection, context, keyval, 0, false).await;
    send_key(connection, context, keyval, 0, true).await;
}

async fn set_capability(
    connection: &zbus::Connection,
    context: &zbus::zvariant::OwnedObjectPath,
    flags: u64,
) {
    connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            context.as_str(),
            Some(CONTEXT_INTERFACE),
            "SetCapability",
            &(flags,),
        )
        .await
        .expect("set capability");
}

/// The bridge's live typing stats as `GetTypingStats` returns them. The
/// bridge loads the seeded day from disk when it starts and rewrites the
/// file on every flush, so each call also checks that the day survived.
async fn typing_stats(connection: &zbus::Connection) -> serde_json::Value {
    let reply = connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            voiceless::fcitx5::PATH,
            Some(voiceless::fcitx5::INTERFACE),
            "GetTypingStats",
            &(),
        )
        .await
        .expect("GetTypingStats D-Bus call");
    let (ok, payload): (bool, String) = reply.body().deserialize().expect("stats reply");
    assert!(ok, "GetTypingStats returned ok=false: {payload}");
    let parsed: serde_json::Value =
        serde_json::from_str(&payload).expect("valid typing_stats JSON");
    assert_eq!(parsed["version"], 1);
    assert_eq!(
        counts_of(&parsed["days"][SEEDED_DAY]),
        Some(SEEDED_COUNTS),
        "the day seeded on disk must survive load and flush"
    );
    parsed
}

/// `(ime_chars, direct_chars, commits, paste_chars)` of one day bucket.
/// A file written by an older bridge has no `paste_chars`; it reads as 0.
fn counts_of(day: &serde_json::Value) -> Option<(i64, i64, i64, i64)> {
    if day.is_null() {
        return None;
    }
    Some((
        day["ime_chars"].as_i64().unwrap_or(0),
        day["direct_chars"].as_i64().unwrap_or(0),
        day["commits"].as_i64().unwrap_or(0),
        day["paste_chars"].as_i64().unwrap_or(0),
    ))
}

/// `(ime_chars, direct_chars, commits, paste_chars)` summed over every
/// day, so the checks do not depend on the local date.
async fn typing_totals(connection: &zbus::Connection) -> (i64, i64, i64, i64) {
    let stats = typing_stats(connection).await;
    let mut totals = (0, 0, 0, 0);
    if let Some(days) = stats["days"].as_object() {
        for (day, entry) in days {
            let (ime, direct, commits, paste) =
                counts_of(entry).unwrap_or_else(|| panic!("day {day} has no counts"));
            totals.0 += ime;
            totals.1 += direct;
            totals.2 += commits;
            totals.3 += paste;
        }
    }
    totals
}

/// A commit produced by an input method from keys the user typed counts
/// as manual typing: the keyboard engine composes `dead_acute` + `e` and
/// commits "e-acute" through the same `CommitString` path Rime uses, so
/// `ime_chars` grows by one character and `commits` by one, while
/// `paste_chars` stays where it was. In a password context the same keys
/// are not counted.
#[tokio::test]
async fn input_method_commit_counts_as_manual_typing() {
    if std::env::var_os("VOICELESS_FCITX5_BRIDGE_TEST").is_none() {
        eprintln!("skipped: set VOICELESS_FCITX5_BRIDGE_TEST=1");
        return;
    }
    require_sandboxed_data_dir();
    let connection = zbus::Connection::session().await.expect("session bus");
    let context = create_focused_context(&connection, "voiceless-ime-test").await;
    let (ime0, direct0, commits0, paste0) = typing_totals(&connection).await;

    tap_key(&connection, &context, DEAD_ACUTE).await;
    tap_key(&connection, &context, u32::from(b'e')).await;
    assert_eq!(
        typing_totals(&connection).await,
        (ime0 + 1, direct0, commits0 + 1, paste0),
        "the composed commit must count as one input-method commit, not as paste"
    );

    set_capability(&connection, &context, PASSWORD_CAPABILITY).await;
    tap_key(&connection, &context, DEAD_ACUTE).await;
    tap_key(&connection, &context, u32::from(b'a')).await;
    assert_eq!(
        typing_totals(&connection).await,
        (ime0 + 1, direct0, commits0 + 1, paste0),
        "password field commits must be ignored"
    );
}

/// Direct printable keystrokes increment `direct_chars`, while Voiceless
/// self-commits, Ctrl shortcuts, non-printable keys, and password contexts
/// are excluded. `GetTypingStats` returns valid JSON and persists it with
/// 0600 permissions to `$XDG_DATA_HOME/voiceless/typing_stats.json`.
#[tokio::test]
async fn manual_typing_stats_tracks_direct_keys_and_excludes_voice_and_passwords() {
    if std::env::var_os("VOICELESS_FCITX5_BRIDGE_TEST").is_none() {
        eprintln!("skipped: set VOICELESS_FCITX5_BRIDGE_TEST=1");
        return;
    }
    require_sandboxed_data_dir();
    let connection = zbus::Connection::session().await.expect("session bus");
    let context = create_focused_context(&connection, "voiceless-stats-test").await;
    let (ime0, direct0, commits0, paste0) = typing_totals(&connection).await;

    // 1) Voiceless self-commit must NOT increment manual stats.
    let client = voiceless::fcitx5::Fcitx5Client::spawn();
    let commit_reply = client.commit("语音测试不计入手动").await.expect("commit");
    assert!(commit_reply.0, "commit failed: {commit_reply:?}");
    assert_eq!(
        typing_totals(&connection).await,
        (ime0, direct0, commits0, paste0),
        "Voiceless self-commit must not increment manual typing stats"
    );

    // 1b) Nor does the context-bound commit Voiceless uses for dictation.
    let (focused, context_id): (bool, String) = connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            voiceless::fcitx5::PATH,
            Some(voiceless::fcitx5::INTERFACE),
            "FocusedContext",
            &(),
        )
        .await
        .expect("FocusedContext D-Bus call")
        .body()
        .deserialize()
        .expect("focused context reply");
    assert!(focused, "no focused input context: {context_id}");
    let bound: (bool, String) = connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            voiceless::fcitx5::PATH,
            Some(voiceless::fcitx5::INTERFACE),
            "CommitToContext",
            &(&context_id, "语音听写不计入手动"),
        )
        .await
        .expect("CommitToContext D-Bus call")
        .body()
        .deserialize()
        .expect("bound commit reply");
    assert!(bound.0, "bound commit failed: {bound:?}");
    assert_eq!(
        typing_totals(&connection).await,
        (ime0, direct0, commits0, paste0),
        "a dictation commit bound to the input context must not count either"
    );

    // 2) Printable keys 'a' (its release is ignored), Shift+'B' and space.
    send_key(&connection, &context, u32::from(b'a'), 0, false).await;
    send_key(&connection, &context, u32::from(b'a'), 0, true).await;
    send_key(&connection, &context, u32::from(b'B'), SHIFT, false).await;
    send_key(&connection, &context, u32::from(b' '), 0, false).await;

    // 3) Ctrl+c, Return and BackSpace are not typing.
    send_key(&connection, &context, u32::from(b'c'), CTRL, false).await;
    tap_key(&connection, &context, RETURN).await;
    tap_key(&connection, &context, BACKSPACE).await;

    assert_eq!(
        typing_totals(&connection).await,
        (ime0, direct0 + 3, commits0, paste0),
        "expected +3 direct_chars for 'a', 'B' and space only"
    );

    // 4) Password context must NOT increment direct_chars.
    set_capability(&connection, &context, PASSWORD_CAPABILITY).await;
    tap_key(&connection, &context, u32::from(b'x')).await;
    tap_key(&connection, &context, u32::from(b'y')).await;
    assert_eq!(
        typing_totals(&connection).await,
        (ime0, direct0 + 3, commits0, paste0),
        "password field keystrokes must be ignored"
    );

    // 5) The counts are on disk, next to the seeded day, with mode 0600.
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var("HOME").expect("HOME")).join(".local/share")
        });
    let stats_path = data_home.join("voiceless/typing_stats.json");
    let raw = std::fs::read_to_string(&stats_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", stats_path.display()));
    let on_disk: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON on disk");
    assert_eq!(counts_of(&on_disk["days"][SEEDED_DAY]), Some(SEEDED_COUNTS));
    let persisted = typing_totals(&connection).await;
    assert_eq!(persisted, (ime0, direct0 + 3, commits0, paste0));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&stats_path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "typing_stats.json must have 0600 permissions");
    }
}

/// Text that reaches the field through Fcitx5's own paste paths is paste,
/// not typing: `paste_chars` takes its UTF-8 length and `ime_chars`,
/// `direct_chars` and `commits` stay put. The sandbox has no display, so
/// the real Fcitx5 clipboard addon (which needs a clipboard to read) is
/// out of reach; the Unicode addon is driven instead, which commits through
/// the very temp-mode path the clipboard and QuickPhrase addons use
/// (`TempModeManager` filters the key at PreInputMethod, then the mode
/// commits inside that key): trigger `Control+Shift+U` (a temp-mode trigger
/// key, filtered after the input method), type the hex digits `4`, `1`
/// (each filtered at PreInputMethod), `Return` commits "A" nested in a
/// filtered key. Expected deltas: `paste_chars +1`, everything else `+0`.
///
/// Also covered: a Ctrl+V chord (`ProcessKeyEvent` with the Ctrl state on
/// `v`, press and release) is a shortcut the application handles itself,
/// so nothing in Fcitx5 commits and no counter moves — such a paste is
/// invisible to the bridge and counted nowhere; the input-method commit from
/// typed keys is still typing; a typed key after a paste counts again under
/// `direct_chars`; Voiceless's own `CommitString` and `CommitToContext`
/// move nothing, `paste_chars` included; a password context moves nothing
/// for keys, commits and the temp-mode paste alike.
#[tokio::test]
async fn pasted_text_through_fcitx5_counts_as_paste_not_typing() {
    if std::env::var_os("VOICELESS_FCITX5_BRIDGE_TEST").is_none() {
        eprintln!("skipped: set VOICELESS_FCITX5_BRIDGE_TEST=1");
        return;
    }
    require_sandboxed_data_dir();
    let connection = zbus::Connection::session().await.expect("session bus");
    let context = create_focused_context(&connection, "voiceless-paste-test").await;
    let (ime0, direct0, commits0, paste0) = typing_totals(&connection).await;

    // 1) Ctrl+V: a chord the application handles; Fcitx5 commits nothing.
    send_key(&connection, &context, u32::from(b'v'), CTRL, false).await;
    send_key(&connection, &context, u32::from(b'v'), CTRL, true).await;
    assert_eq!(
        typing_totals(&connection).await,
        (ime0, direct0, commits0, paste0),
        "a Ctrl+V chord must move no counter"
    );

    // 2) A paste through Fcitx5: Unicode addon, direct mode, "A".
    send_key(&connection, &context, KEY_U, CTRL | SHIFT, false).await;
    send_key(&connection, &context, KEY_U, CTRL | SHIFT, true).await;
    for digit in [b'4', b'1'] {
        tap_key(&connection, &context, u32::from(digit)).await;
    }
    assert_eq!(
        typing_totals(&connection).await,
        (ime0, direct0, commits0, paste0),
        "the temp-mode trigger and the typed hex digits commit nothing"
    );
    tap_key(&connection, &context, RETURN).await;
    assert_eq!(
        typing_totals(&connection).await,
        (ime0, direct0, commits0, paste0 + 1),
        "the Unicode temp-mode commit must count as one pasted character"
    );

    // 3) Typing after the paste counts again.
    tap_key(&connection, &context, u32::from(b'k')).await;
    assert_eq!(
        typing_totals(&connection).await,
        (ime0, direct0 + 1, commits0, paste0 + 1),
        "a typed key after a paste must count as direct typing"
    );

    // 4) An input-method commit from typed keys is still typing.
    tap_key(&connection, &context, DEAD_ACUTE).await;
    tap_key(&connection, &context, u32::from(b'e')).await;
    assert_eq!(
        typing_totals(&connection).await,
        (ime0 + 1, direct0 + 1, commits0 + 1, paste0 + 1),
        "a composed commit after a paste must count as input-method typing"
    );

    // 5) Voiceless's own commits are neither typing nor paste.
    let client = voiceless::fcitx5::Fcitx5Client::spawn();
    let commit_reply = client.commit("语音粘贴不计入").await.expect("commit");
    assert!(commit_reply.0, "commit failed: {commit_reply:?}");
    let (focused, context_id): (bool, String) = connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            voiceless::fcitx5::PATH,
            Some(voiceless::fcitx5::INTERFACE),
            "FocusedContext",
            &(),
        )
        .await
        .expect("FocusedContext D-Bus call")
        .body()
        .deserialize()
        .expect("focused context reply");
    assert!(focused, "no focused input context: {context_id}");
    let bound: (bool, String) = connection
        .call_method(
            Some("org.fcitx.Fcitx5"),
            voiceless::fcitx5::PATH,
            Some(voiceless::fcitx5::INTERFACE),
            "CommitToContext",
            &(&context_id, "语音粘贴听写不计入"),
        )
        .await
        .expect("CommitToContext D-Bus call")
        .body()
        .deserialize()
        .expect("bound commit reply");
    assert!(bound.0, "bound commit failed: {bound:?}");
    assert_eq!(
        typing_totals(&connection).await,
        (ime0 + 1, direct0 + 1, commits0 + 1, paste0 + 1),
        "Voiceless commits must move no counter, paste_chars included"
    );

    // 6) A password field counts nothing: keys, commits or paste.
    set_capability(&connection, &context, PASSWORD_CAPABILITY).await;
    tap_key(&connection, &context, u32::from(b'z')).await;
    send_key(&connection, &context, KEY_U, CTRL | SHIFT, false).await;
    send_key(&connection, &context, KEY_U, CTRL | SHIFT, true).await;
    for digit in [b'4', b'2'] {
        tap_key(&connection, &context, u32::from(digit)).await;
    }
    tap_key(&connection, &context, RETURN).await;
    assert_eq!(
        typing_totals(&connection).await,
        (ime0 + 1, direct0 + 1, commits0 + 1, paste0 + 1),
        "a password field must count no key, no commit and no paste"
    );
}
