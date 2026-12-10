//! Multi-backend Linux active-window and process auto-profile switching engine.
//!
//! # Detection Architecture & `systemd` Compatibility
//!
//! Active application detection runs strictly inside `tokio::task::spawn_blocking` via
//! [`std::process::Command::new`] with explicit argument slices (never `sh -c`):
//! 1. **Wayland compositors:** `hyprctl activewindow -j` (Hyprland) and `swaymsg -t get_tree`
//!    (Sway), communicating over user-owned `AF_UNIX` compositor sockets permitted by
//!    `systemd/logitech-hub-linux.service` (`RestrictAddressFamilies=AF_UNIX ...`).
//! 2. **X11 / XWayland:** `xdotool` or `xprop -root _NET_ACTIVE_WINDOW` followed by
//!    `xprop -id <win> WM_CLASS _NET_WM_NAME WM_NAME` when `DISPLAY` is active.
//! 3. **Native `/proc` fallback:** reads `/proc/<pid>/comm` and `/proc/<pid>/cmdline` solely for
//!    processes owned by the current user's UID, ensuring reliable switching on GNOME Wayland and
//!    sandboxed environments without external X11/Wayland CLI tools.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use logihub_core::models::{AutoProfileRule, AutoProfileSettings};
use tracing::{debug, trace};

/// Default anti-flap hysteresis window to avoid profile churn on quick `Alt+Tab` switches.
pub const DEFAULT_AUTO_PROFILE_DEBOUNCE: Duration = Duration::from_millis(700);

/// Polling interval used when Auto-Profile Switching is enabled with at least one active rule.
pub const AUTO_PROFILE_POLL_INTERVAL: Duration = Duration::from_millis(400);

/// Snapshot of currently focused windows and user processes captured by [`ActiveAppDetector`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveAppContext {
    /// Focused window identifiers (`app_id`, `WM_CLASS`, window title) from Wayland or X11.
    pub focused_windows: Vec<String>,
    /// User-owned process names and command lines harvested from `/proc/<pid>/{comm,cmdline}`.
    pub running_processes: Vec<String>,
}

/// Mockable detector interface for active desktop window and running process discovery.
pub trait ActiveAppDetector: Send + Sync {
    /// Captures the active window metadata (when available) and running user processes.
    fn detect(&self) -> ActiveAppContext;
}

/// Internal command-execution abstraction allowing deterministic unit tests without X11/Wayland.
pub(crate) trait CommandRunner: Send + Sync {
    /// Executes `program` directly with `args` (no shell) and returns UTF-8 stdout on success.
    fn run(&self, program: &str, args: &[&str]) -> Option<String>;
}

/// Production [`CommandRunner`] backed by [`std::process::Command::new`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &str, args: &[&str]) -> Option<String> {
        let output = Command::new(program).args(args).output().ok()?;
        if output.status.success() {
            String::from_utf8(output.stdout).ok()
        } else {
            None
        }
    }
}

/// Multi-backend Linux [`ActiveAppDetector`] supporting Hyprland, Sway, X11, and `/proc` fallback.
#[derive(Debug, Clone)]
pub struct LinuxActiveAppDetector<R = SystemCommandRunner> {
    runner: R,
}

impl LinuxActiveAppDetector<SystemCommandRunner> {
    /// Creates a detector backed by [`SystemCommandRunner`].
    pub fn new() -> Self {
        Self {
            runner: SystemCommandRunner,
        }
    }
}

impl Default for LinuxActiveAppDetector<SystemCommandRunner> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R: CommandRunner> LinuxActiveAppDetector<R> {
    /// Probes compositor/X11 active window metadata using injected environment hints.
    pub(crate) fn detect_focused_windows_with(
        runner: &R,
        hyprland_sig: Option<&str>,
        sway_sock: Option<&str>,
        wayland_display: Option<&str>,
        display: Option<&str>,
    ) -> Vec<String> {
        let has_hypr_env = hyprland_sig.is_some_and(|s| !s.is_empty());
        let has_wayland = wayland_display.is_some_and(|s| !s.is_empty());
        let has_sway_env = sway_sock.is_some_and(|s| !s.is_empty());

        // Layer 1a: Hyprland IPC (`hyprctl activewindow -j`)
        if (has_hypr_env || (has_wayland && !has_sway_env))
            && let Some(json) = runner.run("hyprctl", &["activewindow", "-j"])
        {
            let parsed = parse_hyprctl_activewindow(&json);
            if !parsed.is_empty() {
                return parsed;
            }
        }

        // Layer 1b: Sway IPC (`swaymsg -t get_tree`)
        if has_sway_env
            && let Some(json) = runner.run("swaymsg", &["-t", "get_tree"])
            && let Ok(tree) = serde_json::from_str::<serde_json::Value>(&json)
        {
            let parsed = extract_sway_focused(&tree);
            if !parsed.is_empty() {
                return parsed;
            }
        }

        // Layer 1c/1d: X11 / XWayland (`xdotool`, fallback `xprop`)
        if display.is_some_and(|d| !d.is_empty()) {
            if let Some(out) = runner.run(
                "xdotool",
                &["getactivewindow", "getwindowclassname", "getwindowname"],
            ) {
                let mut res = Vec::new();
                for line in out.lines() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() && !res.iter().any(|existing| existing == trimmed) {
                        res.push(trimmed.to_string());
                    }
                }
                if !res.is_empty() {
                    return res;
                }
            }

            if let Some(root_out) = runner.run("xprop", &["-root", "_NET_ACTIVE_WINDOW"])
                && let Some(win_id) = parse_xprop_window_id(&root_out)
                && let Some(prop_out) = runner.run(
                    "xprop",
                    &["-id", &win_id, "WM_CLASS", "_NET_WM_NAME", "WM_NAME"],
                )
            {
                let parsed = parse_xprop_wm_class_and_name(&prop_out);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }

        Vec::new()
    }
}

impl<R: CommandRunner> ActiveAppDetector for LinuxActiveAppDetector<R> {
    fn detect(&self) -> ActiveAppContext {
        let hyprland_sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok();
        let sway_sock = std::env::var("SWAYSOCK").ok();
        let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
        let display = std::env::var("DISPLAY").ok();

        let focused_windows = Self::detect_focused_windows_with(
            &self.runner,
            hyprland_sig.as_deref(),
            sway_sock.as_deref(),
            wayland_display.as_deref(),
            display.as_deref(),
        );
        let running_processes = read_user_processes_from(Path::new("/proc"), None);

        ActiveAppContext {
            focused_windows,
            running_processes,
        }
    }
}

fn parse_hyprctl_activewindow(json: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for key in ["class", "initialClass", "title"] {
        if let Some(val) = v.get(key).and_then(|item| item.as_str()) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

fn extract_sway_focused(v: &serde_json::Value) -> Vec<String> {
    fn recurse(node: &serde_json::Value, out: &mut Vec<String>) {
        if node.get("focused").and_then(|item| item.as_bool()) == Some(true) {
            for candidate in [
                node.get("app_id").and_then(|item| item.as_str()),
                node.get("window_properties")
                    .and_then(|props| props.get("class"))
                    .and_then(|item| item.as_str()),
                node.get("name").and_then(|item| item.as_str()),
            ]
            .into_iter()
            .flatten()
            {
                let trimmed = candidate.trim();
                if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
                    out.push(trimmed.to_string());
                }
            }
        }
        for key in ["nodes", "floating_nodes"] {
            if let Some(children) = node.get(key).and_then(|item| item.as_array()) {
                for child in children {
                    recurse(child, out);
                }
            }
        }
    }

    let mut out = Vec::new();
    recurse(v, &mut out);
    out
}

fn parse_xprop_window_id(output: &str) -> Option<String> {
    for line in output.lines() {
        if line.contains("_NET_ACTIVE_WINDOW") {
            for part in line.split_whitespace() {
                if let Some(hex) = part.strip_prefix("0x")
                    && !hex.is_empty()
                    && hex.bytes().all(|b| b.is_ascii_hexdigit())
                    && u64::from_str_radix(hex, 16).ok().is_some_and(|id| id != 0)
                {
                    return Some(part.to_string());
                }
            }
        }
    }
    None
}

fn parse_xprop_wm_class_and_name(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let Some((_, rhs)) = trimmed.split_once('=') else {
            continue;
        };
        if trimmed.starts_with("WM_CLASS") {
            for part in rhs.split(',') {
                let cleaned = part.trim().trim_matches('"');
                if !cleaned.is_empty() && !out.iter().any(|existing| existing == cleaned) {
                    out.push(cleaned.to_string());
                }
            }
        } else if trimmed.starts_with("_NET_WM_NAME") || trimmed.starts_with("WM_NAME") {
            let val = rhs.trim();
            if let Some(inner) = val.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                && !inner.is_empty()
                && !out.iter().any(|existing| existing == inner)
            {
                out.push(inner.to_string());
            }
        }
    }
    out
}

/// Reads process `comm` names, `argv[0]` basenames, and bounded command lines for `target_uid`
/// (defaulting to `/proc/self` owner UID) from `proc_root`.
pub fn read_user_processes_from(proc_root: &Path, target_uid: Option<u32>) -> Vec<String> {
    let mut processes = Vec::new();
    let mut seen = HashSet::new();

    let self_uid = match target_uid {
        Some(uid) => uid,
        None => match fs::metadata("/proc/self") {
            Ok(meta) => meta.uid(),
            Err(_) => return processes,
        },
    };

    let Ok(entries) = fs::read_dir(proc_root) else {
        return processes;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(pid_str) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if pid_str.is_empty() || !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_dir() || meta.uid() != self_uid {
            continue;
        }

        if let Ok(comm) = fs::read_to_string(path.join("comm")) {
            let trimmed = comm.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                processes.push(trimmed.to_string());
            }
        }

        if let Ok(cmdline_bytes) = fs::read(path.join("cmdline"))
            && !cmdline_bytes.is_empty()
        {
            let parts: Vec<String> = cmdline_bytes
                .split(|&b| b == 0)
                .filter(|slice| !slice.is_empty())
                .map(|slice| String::from_utf8_lossy(slice).into_owned())
                .collect();
            if let Some(argv0) = parts.first() {
                let basename = Path::new(argv0)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(argv0.as_str());
                if !basename.is_empty() && seen.insert(basename.to_string()) {
                    processes.push(basename.to_string());
                }
                let joined = parts.join(" ");
                let bounded: String = joined.chars().take(512).collect();
                if !bounded.is_empty() && seen.insert(bounded.clone()) {
                    processes.push(bounded);
                }
            }
        }
    }

    processes
}

/// Safe case-insensitive exact or substring matcher (regex-free to prevent ReDoS).
pub fn match_rule_candidate(matcher: &str, candidate: &str) -> bool {
    let trimmed = matcher.trim();
    if trimmed.is_empty() || candidate.trim().is_empty() {
        return false;
    }
    let needle = trimmed.to_lowercase();
    let haystack = candidate.to_lowercase();
    haystack == needle || haystack.contains(&needle)
}

/// Evaluates enabled `rules` top-to-bottom against `ctx`.
///
/// Focused Wayland/X11 windows take priority over background `/proc` entries so the foreground
/// application wins whenever compositor/X11 metadata is available.
pub fn match_active_app(
    rules: &[AutoProfileRule],
    ctx: &ActiveAppContext,
) -> Option<AutoProfileRule> {
    for rule in rules.iter().filter(|r| r.enabled) {
        if ctx
            .focused_windows
            .iter()
            .any(|win| match_rule_candidate(&rule.app_matcher, win))
        {
            return Some(rule.clone());
        }
    }
    for rule in rules.iter().filter(|r| r.enabled) {
        if ctx
            .running_processes
            .iter()
            .any(|proc_entry| match_rule_candidate(&rule.app_matcher, proc_entry))
        {
            return Some(rule.clone());
        }
    }
    None
}

/// Transition decided by [`AutoProfileEngine::evaluate_at`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoProfileDecision {
    /// Switch active profile to `profile` for matched application `app`.
    SwitchTo { app: String, profile: String },
    /// Revert active profile back to the user's `profile` saved before auto-switching.
    RevertTo { profile: String },
    /// Clear `active_auto_app` indicator only when hardware already matches the base profile.
    ClearAutoAppOnly,
    /// No profile or status transition required.
    Noop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingTarget {
    SwitchTo { app: String, profile: String },
    RevertTo { profile: String },
    ClearAutoAppOnly,
}

/// Stateful Auto-Profile Switching coordinator with anti-flap debounce and manual override guard.
///
/// # State Machine Invariants
///
/// - **Anti-flap debounce:** any transition (`None -> Rule`, `Rule A -> Rule B`, or `Rule -> None`)
///   requires the same desired target to persist continuously for at least `debounce` before
///   emitting a hardware switch, preventing rapid `Alt+Tab` flicker and unnecessary EEPROM writes.
/// - **Base profile preservation:** before applying the first automatic `SwitchTo`, the engine
///   captures `current_profile` as `base_profile` and restores it when no rule matches or when
///   Auto-Profile Switching is disabled.
/// - **Manual override suppression:** when `manual_epoch` advances (user manually switches profile
///   via GUI/Tray/CLI), `base_profile` updates to `current_profile` and the currently matching
///   rule's `app_matcher` is suppressed until the matched application exits or another rule wins.
/// - **Sleep pause (`PrepareForSleep`):** while `suspended == true`, pending timers are cleared and
///   evaluations return [`AutoProfileDecision::Noop`] so hardware writes never race suspend/resume.
#[derive(Debug)]
pub struct AutoProfileEngine {
    debounce: Duration,
    pending_target: Option<PendingTarget>,
    pending_since: Option<Instant>,
    base_profile: Option<String>,
    active_rule: Option<AutoProfileRule>,
    last_seen_manual_epoch: u64,
    manual_override_matcher: Option<String>,
}

impl Default for AutoProfileEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoProfileEngine {
    /// Creates an engine configured with [`DEFAULT_AUTO_PROFILE_DEBOUNCE`].
    pub fn new() -> Self {
        Self::with_debounce(DEFAULT_AUTO_PROFILE_DEBOUNCE)
    }

    /// Creates an engine with a custom `debounce` duration (useful for deterministic unit tests).
    pub fn with_debounce(debounce: Duration) -> Self {
        Self {
            debounce,
            pending_target: None,
            pending_since: None,
            base_profile: None,
            active_rule: None,
            last_seen_manual_epoch: 0,
            manual_override_matcher: None,
        }
    }

    /// Evaluates current context and returns the next [`AutoProfileDecision`].
    pub fn evaluate_at(
        &mut self,
        settings: &AutoProfileSettings,
        ctx: &ActiveAppContext,
        current_profile: &str,
        manual_epoch: u64,
        suspended: bool,
        now: Instant,
    ) -> AutoProfileDecision {
        if suspended {
            trace!("AutoProfileEngine paused while system is suspended");
            self.pending_target = None;
            self.pending_since = None;
            return AutoProfileDecision::Noop;
        }

        if manual_epoch != self.last_seen_manual_epoch {
            self.last_seen_manual_epoch = manual_epoch;
            self.pending_target = None;
            self.pending_since = None;
            self.base_profile = Some(current_profile.to_string());
            self.active_rule = None;
            self.manual_override_matcher = if settings.enabled {
                match_active_app(&settings.rules, ctx).map(|r| r.app_matcher)
            } else {
                None
            };
            return AutoProfileDecision::Noop;
        }

        if !settings.enabled || !settings.rules.iter().any(|r| r.enabled) {
            self.pending_target = None;
            self.pending_since = None;
            self.manual_override_matcher = None;
            if self.active_rule.take().is_some() {
                let revert = self
                    .base_profile
                    .take()
                    .unwrap_or_else(|| "default".to_string());
                if current_profile == revert {
                    return AutoProfileDecision::ClearAutoAppOnly;
                }
                return AutoProfileDecision::RevertTo { profile: revert };
            }
            self.base_profile = None;
            return AutoProfileDecision::Noop;
        }

        let matched = match_active_app(&settings.rules, ctx);
        let desired: Option<PendingTarget> = match matched {
            Some(rule) => {
                if self
                    .manual_override_matcher
                    .as_deref()
                    .is_some_and(|ov| ov.eq_ignore_ascii_case(&rule.app_matcher))
                {
                    self.pending_target = None;
                    self.pending_since = None;
                    return AutoProfileDecision::Noop;
                }
                self.manual_override_matcher = None;

                let already_active = self.active_rule.as_ref().is_some_and(|active| {
                    active.app_matcher.eq_ignore_ascii_case(&rule.app_matcher)
                        && active.profile_name == rule.profile_name
                });
                if already_active {
                    None
                } else {
                    Some(PendingTarget::SwitchTo {
                        app: rule.app_matcher,
                        profile: rule.profile_name,
                    })
                }
            }
            None => {
                self.manual_override_matcher = None;
                if self.active_rule.is_some() {
                    let revert = self
                        .base_profile
                        .clone()
                        .unwrap_or_else(|| "default".to_string());
                    if current_profile == revert {
                        Some(PendingTarget::ClearAutoAppOnly)
                    } else {
                        Some(PendingTarget::RevertTo { profile: revert })
                    }
                } else {
                    None
                }
            }
        };

        let Some(target) = desired else {
            self.pending_target = None;
            self.pending_since = None;
            return AutoProfileDecision::Noop;
        };

        if self.pending_target.as_ref() == Some(&target) {
            if let Some(since) = self.pending_since
                && now.duration_since(since) >= self.debounce
            {
                self.pending_target = None;
                self.pending_since = None;
                return self.commit_target(target, current_profile);
            }
            return AutoProfileDecision::Noop;
        }

        self.pending_target = Some(target);
        self.pending_since = Some(now);
        AutoProfileDecision::Noop
    }

    fn commit_target(
        &mut self,
        target: PendingTarget,
        current_profile: &str,
    ) -> AutoProfileDecision {
        match target {
            PendingTarget::SwitchTo { app, profile } => {
                if self.base_profile.is_none() {
                    self.base_profile = Some(current_profile.to_string());
                }
                self.active_rule = Some(AutoProfileRule {
                    app_matcher: app.clone(),
                    profile_name: profile.clone(),
                    enabled: true,
                });
                debug!(app = %app, profile = %profile, "auto-profile switching to matched rule");
                AutoProfileDecision::SwitchTo { app, profile }
            }
            PendingTarget::RevertTo { profile } => {
                self.active_rule = None;
                self.base_profile = None;
                debug!(profile = %profile, "auto-profile reverting to base profile");
                AutoProfileDecision::RevertTo { profile }
            }
            PendingTarget::ClearAutoAppOnly => {
                self.active_rule = None;
                self.base_profile = None;
                AutoProfileDecision::ClearAutoAppOnly
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct MockCommandRunner {
        outputs: HashMap<String, String>,
    }

    impl MockCommandRunner {
        fn new() -> Self {
            Self {
                outputs: HashMap::new(),
            }
        }

        fn with_output(mut self, cmd_key: &str, output: &str) -> Self {
            self.outputs.insert(cmd_key.to_string(), output.to_string());
            self
        }
    }

    impl CommandRunner for MockCommandRunner {
        fn run(&self, program: &str, args: &[&str]) -> Option<String> {
            let key = format!("{program} {}", args.join(" "));
            self.outputs.get(&key).cloned()
        }
    }

    fn rule(app: &str, profile: &str, enabled: bool) -> AutoProfileRule {
        AutoProfileRule {
            app_matcher: app.to_string(),
            profile_name: profile.to_string(),
            enabled,
        }
    }

    fn ctx(focused: &[&str], running: &[&str]) -> ActiveAppContext {
        ActiveAppContext {
            focused_windows: focused.iter().map(|s| (*s).to_string()).collect(),
            running_processes: running.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    fn temp_proc_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("logihub_proc_test_{tag}_{nanos}"))
    }

    #[test]
    fn match_rule_candidate_is_case_insensitive_and_safe() {
        assert!(match_rule_candidate("Firefox", "firefox"));
        assert!(match_rule_candidate("  cs2  ", "CS2_linux64"));
        assert!(match_rule_candidate("blender", "org.blender.Blender"));
        assert!(!match_rule_candidate("", "firefox"));
        assert!(!match_rule_candidate("   ", "firefox"));
        assert!(!match_rule_candidate("firefox", "   "));
    }

    #[test]
    fn match_active_app_respects_enabled_focus_and_rule_order() {
        let rules = vec![
            rule("disabled_app", "gaming", false),
            rule("code", "work", true),
            rule("cs2", "gaming", true),
        ];
        // Focused window ("cs2") wins over background process ("code").
        let c = ctx(&["cs2"], &["disabled_app", "code"]);
        let matched = match_active_app(&rules, &c).expect("should match cs2");
        assert_eq!(matched.app_matcher, "cs2");
        assert_eq!(matched.profile_name, "gaming");

        // Falls back to running processes in rule order when no focused window matches.
        let fallback = ctx(&[], &["cs2", "code"]);
        let matched_fallback = match_active_app(&rules, &fallback).expect("should match code");
        assert_eq!(matched_fallback.app_matcher, "code");
    }

    #[test]
    fn detect_focused_windows_supports_hyprland_sway_xdotool_and_xprop() {
        let hypr_runner = MockCommandRunner::new().with_output(
            "hyprctl activewindow -j",
            r#"{"class":"cs2","initialClass":"cs2","title":"Counter-Strike 2"}"#,
        );
        assert_eq!(
            LinuxActiveAppDetector::detect_focused_windows_with(
                &hypr_runner,
                Some("sig"),
                None,
                Some("wayland-1"),
                None
            ),
            vec!["cs2", "Counter-Strike 2"]
        );

        let sway_runner = MockCommandRunner::new().with_output(
            "swaymsg -t get_tree",
            r#"{"nodes":[{"floating_nodes":[{"focused":true,"app_id":"blender","name":"Blender 4.2"}]}]}"#,
        );
        assert_eq!(
            LinuxActiveAppDetector::detect_focused_windows_with(
                &sway_runner,
                None,
                Some("/run/user/1000/sway.sock"),
                Some("wayland-1"),
                None
            ),
            vec!["blender", "Blender 4.2"]
        );

        let xdotool_runner = MockCommandRunner::new().with_output(
            "xdotool getactivewindow getwindowclassname getwindowname",
            "firefox\nMozilla Firefox\n",
        );
        assert_eq!(
            LinuxActiveAppDetector::detect_focused_windows_with(
                &xdotool_runner,
                None,
                None,
                None,
                Some(":0")
            ),
            vec!["firefox", "Mozilla Firefox"]
        );

        let xprop_runner = MockCommandRunner::new()
            .with_output(
                "xprop -root _NET_ACTIVE_WINDOW",
                "_NET_ACTIVE_WINDOW(WINDOW): window id # 0x2a00003\n",
            )
            .with_output(
                "xprop -id 0x2a00003 WM_CLASS _NET_WM_NAME WM_NAME",
                "WM_CLASS(STRING) = \"code\", \"Code\"\n_NET_WM_NAME(UTF8_STRING) = \"lib.rs - VS Code\"\n",
            );
        assert_eq!(
            LinuxActiveAppDetector::detect_focused_windows_with(
                &xprop_runner,
                None,
                None,
                None,
                Some(":0")
            ),
            vec!["code", "Code", "lib.rs - VS Code"]
        );
    }

    #[test]
    fn read_user_processes_from_fake_proc_parses_comm_cmdline_and_uid_filter() {
        let proc_root = temp_proc_dir("fake");
        let pid1 = proc_root.join("101");
        let pid2 = proc_root.join("202");
        let non_pid = proc_root.join("self");
        fs::create_dir_all(&pid1).unwrap();
        fs::create_dir_all(&pid2).unwrap();
        fs::create_dir_all(&non_pid).unwrap();

        fs::write(pid1.join("comm"), "cs2\n").unwrap();
        fs::write(pid1.join("cmdline"), b"/opt/games/cs2\0-vulkan\0").unwrap();
        fs::write(pid2.join("comm"), "proton\n").unwrap();
        fs::write(
            pid2.join("cmdline"),
            b"/usr/bin/wine64\0Z:\\Games\\Cyberpunk.exe\0\xff",
        )
        .unwrap();

        let dir_uid = fs::metadata(&pid1).unwrap().uid();
        let found = read_user_processes_from(&proc_root, Some(dir_uid));
        assert!(found.iter().any(|entry| entry == "cs2"));
        assert!(found.iter().any(|entry| entry.contains("Cyberpunk.exe")));

        let wrong_uid = read_user_processes_from(&proc_root, Some(dir_uid.saturating_add(1)));
        assert!(wrong_uid.is_empty());

        let _ = fs::remove_dir_all(&proc_root);
    }

    #[test]
    fn engine_debounces_flicker_switches_and_reverts_to_base() {
        let mut engine = AutoProfileEngine::with_debounce(Duration::from_millis(700));
        let settings = AutoProfileSettings {
            enabled: true,
            rules: vec![rule("cs2", "gaming", true)],
        };
        let t0 = Instant::now();
        let game_ctx = ctx(&["cs2"], &[]);
        let idle_ctx = ctx(&["terminal"], &[]);

        // t=0: first sight -> pending
        assert_eq!(
            engine.evaluate_at(&settings, &game_ctx, "work", 0, false, t0),
            AutoProfileDecision::Noop
        );
        // t=300ms: quick Alt+Tab back to terminal resets pending
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &idle_ctx,
                "work",
                0,
                false,
                t0 + Duration::from_millis(300)
            ),
            AutoProfileDecision::Noop
        );
        // t=400ms: game focused again -> fresh debounce starts
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "work",
                0,
                false,
                t0 + Duration::from_millis(400)
            ),
            AutoProfileDecision::Noop
        );
        // t=900ms (500ms elapsed < 700ms): still debouncing
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "work",
                0,
                false,
                t0 + Duration::from_millis(900)
            ),
            AutoProfileDecision::Noop
        );
        // t=1150ms (750ms elapsed >= 700ms): switches and preserves "work" as base
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "work",
                0,
                false,
                t0 + Duration::from_millis(1150)
            ),
            AutoProfileDecision::SwitchTo {
                app: "cs2".to_string(),
                profile: "gaming".to_string(),
            }
        );

        // Steady state while game stays open -> Noop (EEPROM safe)
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "gaming",
                0,
                false,
                t0 + Duration::from_millis(1500)
            ),
            AutoProfileDecision::Noop
        );

        // Game exits -> debounced revert back to "work"
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &idle_ctx,
                "gaming",
                0,
                false,
                t0 + Duration::from_millis(2000)
            ),
            AutoProfileDecision::Noop
        );
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &idle_ctx,
                "gaming",
                0,
                false,
                t0 + Duration::from_millis(2750)
            ),
            AutoProfileDecision::RevertTo {
                profile: "work".to_string(),
            }
        );
    }

    #[test]
    fn engine_respects_manual_override_until_context_changes() {
        let mut engine = AutoProfileEngine::with_debounce(Duration::from_millis(700));
        let settings = AutoProfileSettings {
            enabled: true,
            rules: vec![rule("cs2", "gaming", true)],
        };
        let t0 = Instant::now();
        let game_ctx = ctx(&["cs2"], &[]);
        let idle_ctx = ctx(&["desktop"], &[]);

        assert_eq!(
            engine.evaluate_at(&settings, &game_ctx, "default", 0, false, t0),
            AutoProfileDecision::Noop
        );
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "default",
                0,
                false,
                t0 + Duration::from_millis(800)
            ),
            AutoProfileDecision::SwitchTo {
                app: "cs2".to_string(),
                profile: "gaming".to_string(),
            }
        );

        // User manually picks "work" while cs2 is still running (manual_epoch 0 -> 1).
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "work",
                1,
                false,
                t0 + Duration::from_millis(1000)
            ),
            AutoProfileDecision::Noop
        );
        // Even well past debounce, engine must NOT fight the user back to "gaming".
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "work",
                1,
                false,
                t0 + Duration::from_millis(3000)
            ),
            AutoProfileDecision::Noop
        );

        // cs2 closes -> override clears -> next launch of cs2 works again.
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &idle_ctx,
                "work",
                1,
                false,
                t0 + Duration::from_millis(3200)
            ),
            AutoProfileDecision::Noop
        );
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "work",
                1,
                false,
                t0 + Duration::from_millis(3500)
            ),
            AutoProfileDecision::Noop
        );
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "work",
                1,
                false,
                t0 + Duration::from_millis(4300)
            ),
            AutoProfileDecision::SwitchTo {
                app: "cs2".to_string(),
                profile: "gaming".to_string(),
            }
        );
    }

    #[test]
    fn engine_pauses_during_prepare_for_sleep_and_reverts_when_disabled() {
        let mut engine = AutoProfileEngine::with_debounce(Duration::from_millis(700));
        let mut settings = AutoProfileSettings {
            enabled: true,
            rules: vec![rule("cs2", "gaming", true)],
        };
        let t0 = Instant::now();
        let game_ctx = ctx(&["cs2"], &[]);

        // Start pending, then suspend -> pending cleared, Noop even past debounce.
        assert_eq!(
            engine.evaluate_at(&settings, &game_ctx, "default", 0, false, t0),
            AutoProfileDecision::Noop
        );
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "default",
                0,
                true,
                t0 + Duration::from_millis(900)
            ),
            AutoProfileDecision::Noop
        );

        // Resume at t=1000ms -> fresh debounce required (must not immediately fire at 1100ms).
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "default",
                0,
                false,
                t0 + Duration::from_millis(1000)
            ),
            AutoProfileDecision::Noop
        );
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "default",
                0,
                false,
                t0 + Duration::from_millis(1800)
            ),
            AutoProfileDecision::SwitchTo {
                app: "cs2".to_string(),
                profile: "gaming".to_string(),
            }
        );

        // Disabling Auto-Profile immediately restores base profile.
        settings.enabled = false;
        assert_eq!(
            engine.evaluate_at(
                &settings,
                &game_ctx,
                "gaming",
                0,
                false,
                t0 + Duration::from_millis(2000)
            ),
            AutoProfileDecision::RevertTo {
                profile: "default".to_string(),
            }
        );
    }
}
