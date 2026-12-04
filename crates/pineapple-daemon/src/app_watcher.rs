//! Lightweight `/proc/*/comm` watcher for automatic per-app/game profile switching.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Evaluates `running_comms` against `app_rules` (case-insensitive) and returns the first match.
pub fn match_running_app(
    app_rules: &BTreeMap<String, String>,
    running_comms: &[String],
) -> Option<(String, String)> {
    for (app, profile) in app_rules {
        if running_comms
            .iter()
            .any(|comm| comm.eq_ignore_ascii_case(app))
        {
            return Some((app.clone(), profile.clone()));
        }
    }
    None
}

/// Reads process names from `/proc/*/comm`.
pub fn list_running_comms() -> Vec<String> {
    let mut comms = Vec::new();
    let Ok(entries) = fs::read_dir(Path::new("/proc")) else {
        return comms;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(comm) = fs::read_to_string(entry.path().join("comm")) {
            let trimmed = comm.trim();
            if !trimmed.is_empty() {
                comms.push(trimmed.to_string());
            }
        }
    }
    comms
}

/// Tracks automatic profile switching and restores the previous profile on app exit.
#[derive(Debug, Default)]
pub struct AppAutoSwitcher {
    active_app: Option<String>,
    previous_profile: Option<String>,
}

/// Transition decided by `AppAutoSwitcher::evaluate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoSwitchAction {
    /// Switch to `profile` triggered by `app`.
    SwitchTo { app: String, profile: String },
    /// App exited; revert to `profile`.
    RevertTo { profile: String },
    /// No profile change required.
    None,
}

impl AppAutoSwitcher {
    /// Creates a new `AppAutoSwitcher`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates `app_rules` against `running_comms` and returns any required profile switch.
    pub fn evaluate(
        &mut self,
        app_rules: &BTreeMap<String, String>,
        running_comms: &[String],
        current_profile: &str,
    ) -> AutoSwitchAction {
        if app_rules.is_empty() {
            return AutoSwitchAction::None;
        }

        if let Some((app, target_profile)) = match_running_app(app_rules, running_comms) {
            if self.active_app.as_deref() == Some(app.as_str()) {
                return AutoSwitchAction::None;
            }
            if self.previous_profile.is_none() {
                self.previous_profile = Some(current_profile.to_string());
            }
            self.active_app = Some(app.clone());
            if current_profile != target_profile {
                return AutoSwitchAction::SwitchTo {
                    app,
                    profile: target_profile,
                };
            }
            return AutoSwitchAction::None;
        }

        if self.active_app.take().is_some() {
            let revert = self
                .previous_profile
                .take()
                .unwrap_or_else(|| "default".to_string());
            if current_profile != revert {
                return AutoSwitchAction::RevertTo { profile: revert };
            }
        }
        AutoSwitchAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_on_app_launch_and_reverts_on_exit() {
        let mut rules = BTreeMap::new();
        rules.insert("cs2".to_string(), "gaming".to_string());

        let mut switcher = AppAutoSwitcher::new();
        assert_eq!(
            switcher.evaluate(&rules, &["bash".to_string()], "default"),
            AutoSwitchAction::None
        );

        assert_eq!(
            switcher.evaluate(&rules, &["bash".to_string(), "CS2".to_string()], "default"),
            AutoSwitchAction::SwitchTo {
                app: "cs2".to_string(),
                profile: "gaming".to_string(),
            }
        );

        // Stays on gaming while running.
        assert_eq!(
            switcher.evaluate(&rules, &["CS2".to_string()], "gaming"),
            AutoSwitchAction::None
        );

        // Reverts to default when exited.
        assert_eq!(
            switcher.evaluate(&rules, &["bash".to_string()], "gaming"),
            AutoSwitchAction::RevertTo {
                profile: "default".to_string()
            }
        );
    }
}
