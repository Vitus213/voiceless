// Voiceless bridge: lets the voiceless binary commit recognized text into
// the focused input field through Fcitx5 instead of synthesizing keys
// (wtype) or pasting (clipboard), and show the live partial as preedit
// (underlined, uncommitted text) in that field while the user speaks.
// Exposed on Fcitx5's own session-bus name (org.fcitx.Fcitx5) at
// /voiceless, interface dev.voiceless.Fcitx5Bridge1.
//
// D-Bus contract. Every method returns the tuple (b ok, s detail); the
// Rust client (rust/src/fcitx5.rs) deserializes exactly `(bool, String)`
// and `voiceless doctor` calls Status.
//   CommitString(s text) -> (b, s)  Commit text into the focused input
//       context after clearing this bridge's preedit. detail is the target
//       program as "name (frontend)" on success, the reason on failure
//       ("empty text", "no focused input context").
//   SetPreedit(s text) -> (b, s)    Show text underlined as preedit in the
//       focused context; empty text clears it. detail as above.
//   ClearPreedit() -> (b, s)        Remove the preedit; always (true, "").
//   Status() -> (b, s)              (true, program) while a context has
//       focus, (false, "no focused input context") otherwise. No effects.
//   FocusedContext() returns the stable id of the focused input context.
//   CommitToContext(s id, s text) and PreeditToContext(s id, s text) refuse
//       when that context no longer has focus. Use these for dictation.
//   GetTypingStats() -> (b, s)     (true, json) with the manual typing
//       counts (see "Typing statistics"); also flushes them to disk.
// Calls are dispatched on Fcitx5's single event loop in bus order, so a
// client that sends SetPreedit then CommitString on one connection sees
// them applied in that order: a stale partial never lands after the final.
//
// Preedit lifecycle. The bridge tracks the context it drew into with a
// reference that becomes null when Fcitx5 destroys the context. Each new
// preview clears the previous context if necessary. A refused preview or
// commit also clears the old preedit, as does an explicit ClearPreedit.
// Fcitx5 loads this module at startup and registers it on the addon bus.
//
// Typing statistics. The module counts what the user types through Fcitx5,
// so other tools can show voice against manual input, and keeps pasted
// text apart from typing:
//   ime_chars, commits  text an input method built from typed keys and
//                       committed (InputContextCommitString: Rime, the
//                       keyboard engine's compose and word-hint commits).
//   direct_chars        printable keys the input method did not consume
//                       (InputContextKeyEvent after the input method).
//   paste_chars         text that reached the field through one of Fcitx5's
//                       own paste paths: the clipboard history, QuickPhrase
//                       and Unicode temp modes (text picked or expanded,
//                       not typed key by key).
// Manual typing is ime_chars + direct_chars; a paste is not a commit and
// never counted twice. Never counted: this bridge's own CommitString and
// CommitToContext (a Voiceless injection), password fields, and keys with
// Ctrl/Alt/Super/Hyper/Meta. Only per-day counts are kept; no typed text
// ever leaves Fcitx5 through this module. The counts live in memory and are
// rewritten atomically, at most every 10 s, to
// $XDG_DATA_HOME/voiceless/typing_stats.json (0600, 90 days).
//
// How a commit is told apart from a paste. Fcitx5's CommitString event
// carries only text, so the bridge watches the key it is nested in. A
// commit is delivered synchronously inside the key event that produced it:
//   - an input method commits inside its key handler, in the
//     InputMethod phase. The key reached the bridge's PreInputMethod
//     watcher first (it was not filtered before the input method), so
//     the bridge remembers that context as typing.
//   - a temp mode (clipboard, QuickPhrase, Unicode) commits inside
//     TempModeManager's PreInputMethod handler, which filters the key
//     first. Instance::postEvent stops a phase at the first handler that
//     filters, so the bridge's PreInputMethod watcher never sees that
//     key: nothing marks the context as typing, and the commit is paste.
//     The mode's trigger key (Ctrl+; for the clipboard, Ctrl+Alt+Shift+U
//     for Unicode, ...) is filtered after the input method, so it did pass
//     through PreInputMethod and the InputMethod phase, where the bridge
//     cleared the mark again.
// Known limits of that rule: a key an input method consumes (filtered in
// the InputMethod phase) skips the PostInputMethod phase, so the mark
// stays until the next key; only a commit arriving before any further key
// can observe it (an asynchronous input-method commit, counted as typing,
// which is the intended reading). The clipboard addon's optional
// PastePrimaryKey (unbound by default) is filtered after the input method
// like a trigger key and its commit is therefore counted as typing. When
// the input method's keyboard layout differs from the group's default
// layout, Fcitx5 itself translates the key and commits the translated
// character in its last internal phase, after the bridge has cleared the
// mark: that one real keystroke is counted as paste (its direct_chars were
// never counted, since the key is filtered before PostInputMethod). A
// Ctrl+V the application handles itself never passes through Fcitx5 as
// a commit at all, so it is invisible here and counted nowhere.

#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <ctime>
#include <fcntl.h>
#include <filesystem>
#include <fstream>
#include <map>
#include <memory>
#include <sstream>
#include <string>
#include <sys/stat.h>
#include <tuple>
#include <unistd.h>
#include <vector>

#include <dbus_public.h>
#include <fcitx-utils/capabilityflags.h>
#include <fcitx-utils/dbus/bus.h>
#include <fcitx-utils/dbus/objectvtable.h>
#include <fcitx-utils/key.h>
#include <fcitx-utils/trackableobject.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addoninstance.h>
#include <fcitx/addonmanager.h>
#include <fcitx/event.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/text.h>
#include <fcitx/userinterface.h>

namespace {

constexpr char kPath[] = "/voiceless";
constexpr char kInterface[] = "dev.voiceless.Fcitx5Bridge1";
constexpr size_t kMaxRetainedDays = 90;
constexpr auto kFlushInterval = std::chrono::seconds(10);

struct DayCounts {
    uint64_t imeChars = 0;
    uint64_t directChars = 0;
    uint64_t commits = 0;
    uint64_t pasteChars = 0;
};

size_t countUtf8Chars(const std::string &text) {
    size_t len = fcitx::utf8::lengthValidated(text);
    if (len != fcitx::utf8::INVALID_LENGTH) {
        return len;
    }
    return fcitx::utf8::length(text);
}

std::string localDateKey() {
    std::time_t now = std::time(nullptr);
    std::tm tmBuf{};
    localtime_r(&now, &tmBuf);
    char buf[16];
    std::snprintf(buf, sizeof(buf), "%04d-%02d-%02d",
                  tmBuf.tm_year + 1900, tmBuf.tm_mon + 1, tmBuf.tm_mday);
    return std::string(buf);
}

std::filesystem::path defaultStatsPath() {
    if (const char *xdg = std::getenv("XDG_DATA_HOME"); xdg && xdg[0] != '\0') {
        return std::filesystem::path(xdg) / "voiceless" / "typing_stats.json";
    }
    if (const char *home = std::getenv("HOME"); home && home[0] != '\0') {
        return std::filesystem::path(home) / ".local" / "share" / "voiceless" /
               "typing_stats.json";
    }
    return {};
}

// Minimal, strict parser for our own typing_stats.json format:
// {"version":1,"days":{"YYYY-MM-DD":{"ime_chars":N,"direct_chars":N,"commits":N,"paste_chars":N}}}
// (`paste_chars` is absent in files written before 0.2.2 and reads as 0.)
uint64_t extractUintField(const std::string &obj, const std::string &key) {
    std::string needle = "\"" + key + "\"";
    size_t pos = obj.find(needle);
    if (pos == std::string::npos) {
        return 0;
    }
    pos = obj.find(':', pos + needle.size());
    if (pos == std::string::npos) {
        return 0;
    }
    ++pos;
    while (pos < obj.size() && (obj[pos] == ' ' || obj[pos] == '\t')) {
        ++pos;
    }
    uint64_t val = 0;
    while (pos < obj.size() && obj[pos] >= '0' && obj[pos] <= '9') {
        val = val * 10 + static_cast<uint64_t>(obj[pos] - '0');
        ++pos;
    }
    return val;
}

// Per-day manual typing counts, keyed by local date. Runs on Fcitx5's event
// loop (the input method must never stall or crash on it): every filesystem
// call uses the non-throwing overload and a failed flush is retried on the
// next one.
class TypingStatsStore {
public:
    TypingStatsStore()
        : path_(defaultStatsPath()),
          lastFlush_(std::chrono::steady_clock::now()) {
        load();
    }

    ~TypingStatsStore() {
        if (dirty_) {
            flushNow();
        }
    }

    void recordImeCommit(size_t chars) {
        if (chars == 0) {
            return;
        }
        auto &bucket = days_[localDateKey()];
        bucket.imeChars += chars;
        bucket.commits += 1;
        dirty_ = true;
        maybeFlush();
    }

    void recordDirectChar() {
        auto &bucket = days_[localDateKey()];
        bucket.directChars += 1;
        dirty_ = true;
        maybeFlush();
    }

    // Text that reached the field through one of Fcitx5's paste paths: its
    // own counter, never part of the manual counts and not a commit.
    void recordPaste(size_t chars) {
        if (chars == 0) {
            return;
        }
        auto &bucket = days_[localDateKey()];
        bucket.pasteChars += chars;
        dirty_ = true;
        maybeFlush();
    }

    std::string snapshotJsonAndFlush() {
        pruneOldDays();
        std::error_code ec;
        const bool missing = !path_.empty() && !std::filesystem::exists(path_, ec);
        if (dirty_ || missing) {
            flushNow();
        }
        return serializeJson();
    }

private:
    void pruneOldDays() {
        while (days_.size() > kMaxRetainedDays) {
            days_.erase(days_.begin());
        }
    }

    void maybeFlush() {
        auto now = std::chrono::steady_clock::now();
        if (dirty_ && (now - lastFlush_) >= kFlushInterval) {
            flushNow();
        }
    }

    std::string serializeJson() const {
        std::ostringstream out;
        out << "{\"version\":1,\"days\":{";
        bool first = true;
        for (const auto &[date, c] : days_) {
            if (!first) {
                out << ',';
            }
            first = false;
            out << "\"" << date << "\":{\"ime_chars\":" << c.imeChars
                << ",\"direct_chars\":" << c.directChars
                << ",\"commits\":" << c.commits
                << ",\"paste_chars\":" << c.pasteChars << '}';
        }
        out << "}}";
        return out.str();
    }

    void load() {
        std::error_code ec;
        if (path_.empty() || !std::filesystem::exists(path_, ec)) {
            return;
        }
        std::ifstream in(path_);
        if (!in) {
            return;
        }
        std::ostringstream ss;
        ss << in.rdbuf();
        const std::string content = ss.str();
        size_t daysPos = content.find("\"days\"");
        if (daysPos == std::string::npos) {
            return;
        }
        size_t pos = content.find('{', daysPos);
        if (pos == std::string::npos) {
            return;
        }
        ++pos;
        while (pos < content.size()) {
            size_t q1 = content.find('"', pos);
            if (q1 == std::string::npos) {
                break;
            }
            size_t q2 = content.find('"', q1 + 1);
            if (q2 == std::string::npos) {
                break;
            }
            std::string key = content.substr(q1 + 1, q2 - q1 - 1);
            size_t objStart = content.find('{', q2 + 1);
            if (objStart == std::string::npos) {
                break;
            }
            size_t objEnd = content.find('}', objStart + 1);
            if (objEnd == std::string::npos) {
                break;
            }
            if (key.size() == 10 && key[4] == '-' && key[7] == '-') {
                std::string obj = content.substr(objStart, objEnd - objStart + 1);
                DayCounts c;
                c.imeChars = extractUintField(obj, "ime_chars");
                c.directChars = extractUintField(obj, "direct_chars");
                c.commits = extractUintField(obj, "commits");
                c.pasteChars = extractUintField(obj, "paste_chars");
                days_[key] = c;
            }
            pos = objEnd + 1;
        }
        pruneOldDays();
    }

    // Write the snapshot to `<path>.tmp` and rename it over the stats
    // file, so a reader or a crash never sees a half-written file. The
    // temporary file gets mode 0600 when it is created; the directory mode
    // is only set on a directory this store created itself.
    void flushNow() {
        if (path_.empty()) {
            dirty_ = false;
            return;
        }
        pruneOldDays();
        std::error_code ec;
        const auto parent = path_.parent_path();
        if (!parent.empty()) {
            if (std::filesystem::create_directories(parent, ec)) {
                ::chmod(parent.c_str(), 0700);
            }
            if (ec) {
                return;
            }
        }
        auto tmpPath = path_;
        tmpPath += ".tmp";
        const int fd =
            ::open(tmpPath.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0600);
        if (fd < 0) {
            return;
        }
        const std::string json = serializeJson();
        size_t written = 0;
        while (written < json.size()) {
            const ssize_t n =
                ::write(fd, json.data() + written, json.size() - written);
            if (n < 0) {
                if (errno == EINTR) {
                    continue;
                }
                ::close(fd);
                return;
            }
            written += static_cast<size_t>(n);
        }
        // A leftover temporary file keeps the mode it was created with.
        ::fchmod(fd, 0600);
        ::close(fd);
        std::filesystem::rename(tmpPath, path_, ec);
        if (!ec) {
            dirty_ = false;
            lastFlush_ = std::chrono::steady_clock::now();
        }
    }

    std::filesystem::path path_;
    std::map<std::string, DayCounts> days_;
    bool dirty_ = false;
    std::chrono::steady_clock::time_point lastFlush_;
};

struct ScopedBoolGuard {
    bool &flag;
    explicit ScopedBoolGuard(bool &f) : flag(f) { flag = true; }
    ~ScopedBoolGuard() { flag = false; }
};

class BridgeObject : public fcitx::dbus::ObjectVTable<BridgeObject> {
public:
    BridgeObject(fcitx::Instance *instance, TypingStatsStore *stats)
        : instance_(instance), stats_(stats) {}

    bool isCommittingFromVoiceless() const { return committingFromVoiceless_; }

    // Commit `text` into the focused input context, replacing any preedit
    // this bridge showed. Returns (ok, detail): detail is the target program
    // on success, the reason on failure.
    std::tuple<bool, std::string> commitString(const std::string &text) {
        return commit(focusedInputContext(), text);
    }

    std::tuple<bool, std::string> commitToContext(const std::string &id,
                                                 const std::string &text) {
        auto *ic = focusedInputContext();
        if (!ic || contextId(ic) != id) {
            clearPreedit();
            return {false, "the original Fcitx5 input context no longer has focus"};
        }
        return commit(ic, text);
    }
    // Show `text` as underlined preedit in the focused input context:
    // inline in clients that render preedit, in the Fcitx5 panel otherwise.
    // Focus moving elsewhere clears it from the old context; empty text
    // clears it.
    std::tuple<bool, std::string> setPreedit(const std::string &text) {
        return showPreedit(focusedInputContext(), text);
    }

    std::tuple<bool, std::string> preeditToContext(const std::string &id,
                                                  const std::string &text) {
        auto *ic = focusedInputContext();
        if (!ic || contextId(ic) != id) {
            clearPreedit();
            return {false, "the original Fcitx5 input context no longer has focus"};
        }
        return showPreedit(ic, text);
    }

    std::tuple<bool, std::string> focusedContext() {
        auto *ic = focusedInputContext();
        if (!ic) {
            return {false, "no focused input context"};
        }
        return {true, contextId(ic)};
    }

private:
    std::tuple<bool, std::string> commit(fcitx::InputContext *ic, const std::string &text) {
        clearPreedit();
        if (text.empty()) {
            return {false, "empty text"};
        }
        if (!ic) {
            return {false, "no focused input context"};
        }
        // A Voiceless injection, not manual typing: the commit watcher
        // skips it while this guard is set.
        ScopedBoolGuard guard(committingFromVoiceless_);
        ic->commitString(text);
        return {true, describe(ic)};
    }

    std::tuple<bool, std::string> showPreedit(fcitx::InputContext *ic, const std::string &text) {
        if (!ic || ic != preeditContext_.get()) {
            clearPreedit();
        }
        if (!ic) {
            return {false, "no focused input context"};
        }
        if (text.empty()) {
            return {true, describe(ic)};
        }
        fcitx::Text preedit(text, fcitx::TextFormatFlag::Underline);
        // Cursor at the end (byte offset into the UTF-8 text) so the caret
        // follows the growing transcript.
        preedit.setCursor(static_cast<int>(text.size()));
        // Clients that advertise preedit support render it inline; others
        // (plain X11 apps, some terminals) only see the Fcitx5 panel.
        if (ic->capabilityFlags().test(fcitx::CapabilityFlag::Preedit)) {
            ic->inputPanel().setClientPreedit(preedit);
        } else {
            ic->inputPanel().setPreedit(preedit);
        }
        refresh(ic);
        preeditContext_ = ic->watch();
        return {true, describe(ic)};
    }

public:
    // D-Bus ClearPreedit: idempotent, never fails.
    std::tuple<bool, std::string> clearPreeditMethod() {
        clearPreedit();
        return {true, ""};
    }

    // Report whether a focused input context exists, without side effects.
    std::tuple<bool, std::string> status() {
        auto *ic = focusedInputContext();
        if (!ic) {
            return {false, "no focused input context"};
        }
        return {true, describe(ic)};
    }

    // Return live aggregate manual typing stats as JSON and ensure disk sync.
    std::tuple<bool, std::string> getTypingStats() {
        return {true, stats_->snapshotJsonAndFlush()};
    }

private:
    // Remove the preedit from whichever context still shows it (if that
    // context is already gone the reference is null and only the watch is
    // dropped). Both preedit slots are reset because setPreedit may have
    // used either, depending on the client's capability at the time.
    void clearPreedit() {
        if (auto *ic = preeditContext_.get()) {
            ic->inputPanel().setClientPreedit(fcitx::Text());
            ic->inputPanel().setPreedit(fcitx::Text());
            refresh(ic);
        }
        preeditContext_.unwatch();
    }

    // Push the input panel state to the client (inline preedit) and to the
    // UI addon (panel); neither updates on its own after a set*Preedit.
    static void refresh(fcitx::InputContext *ic) {
        ic->updatePreedit();
        ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
    }

    // mostRecentInputContext may still name a context that lost focus (the
    // user switched to a window without one); only act on it while it
    // actually has focus, otherwise text would go to the wrong field.
    fcitx::InputContext *focusedInputContext() {
        auto *ic = instance_->mostRecentInputContext();
        return ic && ic->hasFocus() ? ic : nullptr;
    }

    static std::string contextId(const fcitx::InputContext *ic) {
        constexpr char hex[] = "0123456789abcdef";
        std::string id;
        id.reserve(ic->uuid().size() * 2);
        for (auto byte : ic->uuid()) {
            id.push_back(hex[byte >> 4]);
            id.push_back(hex[byte & 0xf]);
        }
        return id;
    }

    // "program (frontend)": the client-reported program name ("unknown"
    // when it reported none) and the Fcitx5 frontend addon it connected
    // through. Returned as the detail string of every successful call.
    static std::string describe(fcitx::InputContext *ic) {
        std::string program = ic->program();
        if (program.empty()) {
            program = "unknown";
        }
        return program + " (" + std::string(ic->frontendName()) + ")";
    }

    fcitx::Instance *instance_;
    TypingStatsStore *stats_;
    bool committingFromVoiceless_ = false;
    // The context showing this bridge's preedit, if it still exists.
    fcitx::TrackableObjectReference<fcitx::InputContext> preeditContext_;
    // Method table: (C++ member, D-Bus name, in signature, out signature).
    // The "bs" out signature is the (ok, detail) tuple every method returns;
    // changing it breaks rust/src/fcitx5.rs.
    FCITX_OBJECT_VTABLE_METHOD(commitString, "CommitString", "s", "bs");
    FCITX_OBJECT_VTABLE_METHOD(setPreedit, "SetPreedit", "s", "bs");
    FCITX_OBJECT_VTABLE_METHOD(clearPreeditMethod, "ClearPreedit", "", "bs");
    FCITX_OBJECT_VTABLE_METHOD(status, "Status", "", "bs");
    FCITX_OBJECT_VTABLE_METHOD(commitToContext, "CommitToContext", "ss", "bs");
    FCITX_OBJECT_VTABLE_METHOD(preeditToContext, "PreeditToContext", "ss", "bs");
    FCITX_OBJECT_VTABLE_METHOD(focusedContext, "FocusedContext", "", "bs");
    FCITX_OBJECT_VTABLE_METHOD(getTypingStats, "GetTypingStats", "", "bs");
};

bool isPasswordContext(const fcitx::InputContext *ic) {
    return !ic || ic->capabilityFlags().test(fcitx::CapabilityFlag::Password);
}

bool hasShortcutModifier(fcitx::KeyStates states) {
    static const fcitx::KeyStates kShortcutMods =
        fcitx::KeyStates(fcitx::KeyState::Ctrl) | fcitx::KeyState::Alt |
        fcitx::KeyState::Super | fcitx::KeyState::Hyper |
        fcitx::KeyState::Super2 | fcitx::KeyState::Hyper2 |
        fcitx::KeyState::Meta;
    return states.testAny(kShortcutMods);
}

// What a CommitString delivered to an input context means for the typing
// statistics. Pure, so the rule reads the same as its truth table:
//
//   fromVoiceless | password | typingKey == ic || result
//   ---------------+----------+-----------------+--------
//         1       |    *     |        *         || Ignored  (a Voiceless injection)
//         0       |    1     |        *         || Ignored  (password field)
//         0       |    0     |        1         || Typing   (ime_chars, commits)
//         0       |    0     |        0         || Paste    (paste_chars)
//
// `typingKey` is the context whose key press the bridge saw at
// PreInputMethod and that has not passed the InputMethod phase since: an
// input method commits inside that window (the commit is nested in the
// key it is handling), while a temp mode's commit is nested in a key that
// was filtered before the bridge's PreInputMethod watcher, so no such
// mark exists for it (see the header comment).
enum class CommitKind { Ignored, Typing, Paste };

CommitKind classifyCommit(bool fromVoiceless, bool password,
                          const fcitx::InputContext *typingKey,
                          const fcitx::InputContext *ic) {
    if (fromVoiceless || password) {
        return CommitKind::Ignored;
    }
    return typingKey != nullptr && typingKey == ic ? CommitKind::Typing
                                                     : CommitKind::Paste;
}

// Addon instance: resolves the dbus addon (declared as a dependency in
// voiceless-bridge.conf, so it is loaded first) and registers the object
// on Fcitx5's own session-bus connection; no extra bus name is claimed.
class VoicelessBridge : public fcitx::AddonInstance {
    fcitx::Instance *instance_;
    FCITX_ADDON_DEPENDENCY_LOADER(dbus, instance_->addonManager());
    TypingStatsStore stats_;
    BridgeObject object_;
    std::vector<std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>>>
        eventHandlers_;
    // The input context whose key press was last seen at PreInputMethod and
    // has not yet left the InputMethod phase; null otherwise. Commits
    // delivered while it equals their context are typing, all others paste.
    fcitx::InputContext *typingKey_ = nullptr;

    // Count a CommitString / CommitStringWithCursor delivered to `ic`:
    // Voiceless injections and password fields nowhere, typing under
    // ime_chars (+ one commit), everything else under paste_chars.
    void countCommit(const fcitx::InputContext *ic, const std::string &text) {
        switch (classifyCommit(object_.isCommittingFromVoiceless(),
                               isPasswordContext(ic), typingKey_, ic)) {
        case CommitKind::Ignored:
            break;
        case CommitKind::Typing:
            stats_.recordImeCommit(countUtf8Chars(text));
            break;
        case CommitKind::Paste:
            stats_.recordPaste(countUtf8Chars(text));
            break;
        }
    }

public:
    explicit VoicelessBridge(fcitx::Instance *instance)
        : instance_(instance), object_(instance, &stats_) {
        auto *bus = dbus()->call<fcitx::IDBusModule::bus>();
        bus->addObjectVTable(kPath, kInterface, object_);

        // Runs before the input method, unless an earlier PreInputMethod
        // handler (TempModeManager for a temp mode's keys, the core's
        // toggle-preedit hotkey) filtered the key: a key seen here is one
        // the input method itself is about to handle. Presses only; a
        // release never produces a commit.
        eventHandlers_.emplace_back(instance_->watchEvent(
            fcitx::EventType::InputContextKeyEvent,
            fcitx::EventWatcherPhase::PreInputMethod,
            [this](fcitx::Event &event) {
                auto &ke = static_cast<fcitx::KeyEvent &>(event);
                typingKey_ = ke.isRelease() ? nullptr : ke.inputContext();
            }));

        // Runs right after the input method's own key handler, which is
        // where an input method commits; from here on a commit cannot be
        // its work any more. Unconditional: a key the input method filtered
        // never reaches PostInputMethod, and a temp mode's trigger key is
        // filtered there (after this phase), so this is the one clear every
        // non-temp-mode key passes through.
        eventHandlers_.emplace_back(instance_->watchEvent(
            fcitx::EventType::InputContextKeyEvent,
            fcitx::EventWatcherPhase::InputMethod,
            [this](fcitx::Event &) { typingKey_ = nullptr; }));

        eventHandlers_.emplace_back(instance_->watchEvent(
            fcitx::EventType::InputContextCommitString,
            fcitx::EventWatcherPhase::PostInputMethod,
            [this](fcitx::Event &event) {
                auto &ce = static_cast<fcitx::CommitStringEvent &>(event);
                countCommit(ce.inputContext(), ce.text());
            }));

        eventHandlers_.emplace_back(instance_->watchEvent(
            fcitx::EventType::InputContextCommitStringWithCursor,
            fcitx::EventWatcherPhase::PostInputMethod,
            [this](fcitx::Event &event) {
                auto &ce =
                    static_cast<fcitx::CommitStringWithCursorEvent &>(event);
                countCommit(ce.inputContext(), ce.text());
            }));

        eventHandlers_.emplace_back(instance_->watchEvent(
            fcitx::EventType::InputContextKeyEvent,
            fcitx::EventWatcherPhase::PostInputMethod,
            [this](fcitx::Event &event) {
                auto &ke = static_cast<fcitx::KeyEvent &>(event);
                // Belt and braces: the InputMethod watcher already cleared
                // it for every key that got this far.
                typingKey_ = nullptr;
                if (ke.isRelease() || ke.filtered()) {
                    return;
                }
                if (isPasswordContext(ke.inputContext())) {
                    return;
                }
                if (hasShortcutModifier(ke.key().states())) {
                    return;
                }
                uint32_t uc = fcitx::Key::keySymToUnicode(ke.key().sym());
                if (uc >= 0x20 && uc != 0x7F) {
                    stats_.recordDirectChar();
                }
            }));
    }
};
// Entry point Fcitx5's addon manager uses to instantiate the module.
class VoicelessBridgeFactory : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override {
        return new VoicelessBridge(manager->instance());
    }
};

} // namespace

FCITX_ADDON_FACTORY(VoicelessBridgeFactory);
