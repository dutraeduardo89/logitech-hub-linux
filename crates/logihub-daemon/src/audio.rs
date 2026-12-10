//! PipeWire / WirePlumber (`wpctl` / `pactl`) and EasyEffects EQ backend.

use std::path::PathBuf;
use std::process::Command;

use logihub_core::error::LogiHubError;
use logihub_core::models::{AudioNode, AudioState, validate_eq_preset_name};

/// Captured result of running an external CLI command without a shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdOutput {
    /// Whether the process exited with a zero status code.
    pub success: bool,
    /// Captured standard output.
    pub stdout: String,
    /// Captured standard error.
    pub stderr: String,
}

/// Mockable command runner abstraction (always invokes binaries directly, never `sh -c`).
pub trait CommandRunner: Send + Sync {
    /// Executes `program` with separate `args`.
    fn run(&self, program: &str, args: &[&str]) -> Result<CmdOutput, LogiHubError>;
}

/// Production command runner backed by `std::process::Command`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<CmdOutput, LogiHubError> {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => {
                    LogiHubError::Unsupported(format!("{program} is not installed"))
                }
                _ => LogiHubError::Hardware(format!("failed to execute {program}: {err}")),
            })?;

        Ok(CmdOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Parses `wpctl status` output into `(sinks, sources)` node lists.
pub fn parse_wpctl_status(output: &str) -> (Vec<AudioNode>, Vec<AudioNode>) {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        None,
        Sinks,
        Sources,
    }

    let mut section = Section::None;
    let mut sinks = Vec::new();
    let mut sources = Vec::new();

    for line in output.lines() {
        let trimmed = line.trim_start_matches(['│', '├', '└', '─', ' ']);
        if trimmed.starts_with("Sinks:") {
            section = Section::Sinks;
            continue;
        }
        if trimmed.starts_with("Sources:") {
            section = Section::Sources;
            continue;
        }
        if trimmed.starts_with("Devices:")
            || trimmed.starts_with("Filters:")
            || trimmed.starts_with("Streams:")
            || trimmed.starts_with("Settings:")
            || trimmed.starts_with("Video")
        {
            section = Section::None;
            continue;
        }

        if section == Section::None {
            continue;
        }

        let is_default = trimmed.starts_with('*');
        let rest = trimmed.trim_start_matches(['*', ' ']);
        let Some((id_str, after_dot)) = rest.split_once('.') else {
            continue;
        };
        let Ok(id) = id_str.trim().parse::<u32>() else {
            continue;
        };
        let name = after_dot
            .split('[')
            .next()
            .unwrap_or(after_dot)
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }

        let node = AudioNode {
            id,
            name,
            is_default,
        };
        match section {
            Section::Sinks => sinks.push(node),
            Section::Sources => sources.push(node),
            Section::None => {}
        }
    }

    (sinks, sources)
}

/// Parses `wpctl get-volume <target>` output (e.g. `Volume: 0.40 [MUTED]`) into `(percent, muted)`.
pub fn parse_wpctl_volume(output: &str) -> Option<(u8, bool)> {
    let muted = output.contains("[MUTED]");
    let after = output.split("Volume:").nth(1)?;
    let num_str = after.split_whitespace().next()?;
    let val: f32 = num_str.parse().ok()?;
    let pct = (val * 100.0).round().clamp(0.0, 100.0) as u8;
    Some((pct, muted))
}

/// Parses `pactl list sinks short` or `pactl list sources short` output into `AudioNode`s.
pub fn parse_pactl_short_nodes(output: &str, default_name: Option<&str>) -> Vec<AudioNode> {
    output
        .lines()
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let id = cols.next()?.trim().parse::<u32>().ok()?;
            let name = cols.next()?.trim();
            if name.is_empty() {
                return None;
            }
            Some(AudioNode {
                id,
                is_default: default_name == Some(name),
                name: name.to_string(),
            })
        })
        .collect()
}

/// Parses `pactl get-sink-volume` or `pactl get-source-volume` output into clamped `0..=100`%.
pub fn parse_pactl_volume(output: &str) -> Option<u8> {
    for token in output.split_whitespace() {
        if let Some(num) = token.strip_suffix('%')
            && let Ok(pct) = num.parse::<u16>()
        {
            return Some(pct.min(100) as u8);
        }
    }
    None
}

/// Parses `pactl get-sink-mute` or `pactl get-source-mute` output.
pub fn parse_pactl_mute(output: &str) -> Option<bool> {
    match output.trim() {
        "Mute: yes" => Some(true),
        "Mute: no" => Some(false),
        _ => None,
    }
}

/// Resolves the G733 PipeWire node ID if present, otherwise returns `default_alias`.
pub fn resolve_g733_or_default_target(nodes: &[AudioNode], default_alias: &str) -> String {
    nodes
        .iter()
        .find(|n| n.name.to_ascii_lowercase().contains("g733"))
        .map_or_else(|| default_alias.to_string(), |n| n.id.to_string())
}

fn resolve_g733_pactl_target(nodes: &[AudioNode], default_alias: &str) -> String {
    nodes
        .iter()
        .find(|n| n.name.to_ascii_lowercase().contains("g733"))
        .map_or_else(|| default_alias.to_string(), |n| n.name.clone())
}

/// Scans `dirs` for `*.json` EasyEffects presets passing `validate_eq_preset_name`.
pub fn discover_easyeffects_presets_in(dirs: &[PathBuf]) -> Vec<String> {
    let mut presets = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("json")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && let Ok(valid) = validate_eq_preset_name(stem)
            {
                presets.push(valid);
            }
        }
    }
    presets.sort();
    presets.dedup();
    presets
}

fn default_easyeffects_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg).join("easyeffects/output"));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(&home).join(".config/easyeffects/output"));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        dirs.push(
            PathBuf::from(home)
                .join(".var/app/com.github.wwmm.easyeffects/config/easyeffects/output"),
        );
    }
    dirs
}

/// PipeWire (`wpctl` / `pactl`) and EasyEffects controller parameterized by `CommandRunner`.
#[derive(Debug, Clone)]
pub struct PipeWireAudioBackend<R: CommandRunner = SystemCommandRunner> {
    runner: R,
}

/// Default production audio backend using `SystemCommandRunner`.
pub type WpctlAudioBackend = PipeWireAudioBackend<SystemCommandRunner>;

impl PipeWireAudioBackend<SystemCommandRunner> {
    /// Creates a new audio backend powered by `SystemCommandRunner`.
    pub fn new() -> Self {
        Self::with_runner(SystemCommandRunner)
    }
}

impl Default for PipeWireAudioBackend<SystemCommandRunner> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R: CommandRunner> PipeWireAudioBackend<R> {
    /// Creates a new audio backend using a custom `CommandRunner` (for deterministic tests).
    pub fn with_runner(runner: R) -> Self {
        Self { runner }
    }

    /// Reads current PipeWire audio levels/mute/nodes and EasyEffects availability.
    pub fn read_state(&self) -> Result<AudioState, LogiHubError> {
        let (easyeffects_available, eq_presets) = self.discover_easyeffects();

        match self.read_state_wpctl() {
            Ok(mut state) => {
                state.easyeffects_available = easyeffects_available;
                state.eq_presets = eq_presets;
                return Ok(state);
            }
            Err(LogiHubError::Unsupported(_)) => {}
            Err(err) => return Err(err),
        }

        match self.read_state_pactl() {
            Ok(mut state) => {
                state.easyeffects_available = easyeffects_available;
                state.eq_presets = eq_presets;
                Ok(state)
            }
            Err(LogiHubError::Unsupported(_)) => Ok(AudioState {
                pipewire_available: false,
                easyeffects_available,
                eq_presets,
                warning: Some("PipeWire tools (wpctl/pactl) not found".to_string()),
                ..AudioState::default()
            }),
            Err(err) => Err(err),
        }
    }

    fn read_state_wpctl(&self) -> Result<AudioState, LogiHubError> {
        let status_out = self.run_checked("wpctl", &["status"])?;
        let (outputs, inputs) = parse_wpctl_status(&status_out);
        let sink_target = resolve_g733_or_default_target(&outputs, "@DEFAULT_AUDIO_SINK@");
        let source_target = resolve_g733_or_default_target(&inputs, "@DEFAULT_AUDIO_SOURCE@");

        let (output_volume, output_muted) = self
            .run_checked("wpctl", &["get-volume", &sink_target])
            .ok()
            .and_then(|s| parse_wpctl_volume(&s))
            .map_or((None, false), |(v, m)| (Some(v), m));

        let (input_volume, input_muted) = self
            .run_checked("wpctl", &["get-volume", &source_target])
            .ok()
            .and_then(|s| parse_wpctl_volume(&s))
            .map_or((None, false), |(v, m)| (Some(v), m));

        Ok(AudioState {
            output_volume,
            output_muted,
            input_volume,
            input_muted,
            outputs,
            inputs,
            pipewire_available: true,
            ..AudioState::default()
        })
    }

    fn read_state_pactl(&self) -> Result<AudioState, LogiHubError> {
        let default_sink = self
            .run_checked("pactl", &["get-default-sink"])
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let sinks_raw = self.run_checked("pactl", &["list", "sinks", "short"])?;
        let outputs = parse_pactl_short_nodes(&sinks_raw, default_sink.as_deref());

        let default_source = self
            .run_checked("pactl", &["get-default-source"])
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let sources_raw = self.run_checked("pactl", &["list", "sources", "short"])?;
        let inputs = parse_pactl_short_nodes(&sources_raw, default_source.as_deref());

        let sink_target = resolve_g733_pactl_target(&outputs, "@DEFAULT_SINK@");
        let source_target = resolve_g733_pactl_target(&inputs, "@DEFAULT_SOURCE@");

        let output_volume = self
            .run_checked("pactl", &["get-sink-volume", &sink_target])
            .ok()
            .and_then(|s| parse_pactl_volume(&s));
        let output_muted = self
            .run_checked("pactl", &["get-sink-mute", &sink_target])
            .ok()
            .and_then(|s| parse_pactl_mute(&s))
            .unwrap_or(false);

        let input_volume = self
            .run_checked("pactl", &["get-source-volume", &source_target])
            .ok()
            .and_then(|s| parse_pactl_volume(&s));
        let input_muted = self
            .run_checked("pactl", &["get-source-mute", &source_target])
            .ok()
            .and_then(|s| parse_pactl_mute(&s))
            .unwrap_or(false);

        Ok(AudioState {
            output_volume,
            output_muted,
            input_volume,
            input_muted,
            outputs,
            inputs,
            pipewire_available: true,
            ..AudioState::default()
        })
    }

    fn discover_easyeffects(&self) -> (bool, Vec<String>) {
        let available = self
            .runner
            .run("easyeffects", &["--version"])
            .is_ok_and(|out| out.success);
        let presets = discover_easyeffects_presets_in(&default_easyeffects_dirs());
        (available, presets)
    }

    /// Sets G733/default audio output sink volume (`0..=100`).
    pub fn set_output_volume(&self, volume: u8) -> Result<(), LogiHubError> {
        let clamped = volume.min(100);
        let arg = format!("{clamped}%");
        self.apply_sink_op(&["set-volume", "{target}", &arg], "set-sink-volume", &arg)
    }

    /// Mutes or unmutes the G733/default audio output sink.
    pub fn set_output_mute(&self, muted: bool) -> Result<(), LogiHubError> {
        let flag = if muted { "1" } else { "0" };
        self.apply_sink_op(&["set-mute", "{target}", flag], "set-sink-mute", flag)
    }

    /// Toggles mute on the G733/default audio output sink.
    pub fn toggle_output_mute(&self) -> Result<(), LogiHubError> {
        self.apply_sink_op(
            &["set-mute", "{target}", "toggle"],
            "set-sink-mute",
            "toggle",
        )
    }

    /// Sets G733/default microphone input source volume (`0..=100`).
    pub fn set_input_volume(&self, volume: u8) -> Result<(), LogiHubError> {
        let clamped = volume.min(100);
        let arg = format!("{clamped}%");
        self.apply_source_op(&["set-volume", "{target}", &arg], "set-source-volume", &arg)
    }

    /// Mutes or unmutes the G733/default microphone input source.
    pub fn set_input_mute(&self, muted: bool) -> Result<(), LogiHubError> {
        let flag = if muted { "1" } else { "0" };
        self.apply_source_op(&["set-mute", "{target}", flag], "set-source-mute", flag)
    }

    /// Toggles mute on the G733/default microphone input source.
    pub fn toggle_input_mute(&self) -> Result<(), LogiHubError> {
        self.apply_source_op(
            &["set-mute", "{target}", "toggle"],
            "set-source-mute",
            "toggle",
        )
    }

    /// Sets the default audio output sink by PipeWire node ID.
    pub fn set_default_output(&self, id: u32) -> Result<(), LogiHubError> {
        let id_str = id.to_string();
        match self.run_checked("wpctl", &["set-default", &id_str]) {
            Ok(_) => Ok(()),
            Err(LogiHubError::Unsupported(_)) => {
                let raw = self.run_checked("pactl", &["list", "sinks", "short"])?;
                let nodes = parse_pactl_short_nodes(&raw, None);
                let node = nodes.into_iter().find(|n| n.id == id).ok_or_else(|| {
                    LogiHubError::DeviceNotFound(format!("audio sink id {id} not found"))
                })?;
                self.run_checked("pactl", &["set-default-sink", &node.name])?;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Sets the default audio input source by PipeWire node ID.
    pub fn set_default_input(&self, id: u32) -> Result<(), LogiHubError> {
        let id_str = id.to_string();
        match self.run_checked("wpctl", &["set-default", &id_str]) {
            Ok(_) => Ok(()),
            Err(LogiHubError::Unsupported(_)) => {
                let raw = self.run_checked("pactl", &["list", "sources", "short"])?;
                let nodes = parse_pactl_short_nodes(&raw, None);
                let node = nodes.into_iter().find(|n| n.id == id).ok_or_else(|| {
                    LogiHubError::DeviceNotFound(format!("audio source id {id} not found"))
                })?;
                self.run_checked("pactl", &["set-default-source", &node.name])?;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Validates and loads an EasyEffects preset (or clears if `None`/empty).
    pub fn apply_eq_preset(&self, preset: Option<&str>) -> Result<Option<String>, LogiHubError> {
        let Some(raw) = preset.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let validated = validate_eq_preset_name(raw)?;
        self.run_checked("easyeffects", &["-l", &validated])?;
        Ok(Some(validated))
    }

    fn apply_sink_op(
        &self,
        wpctl_template: &[&str],
        pactl_cmd: &str,
        pactl_val: &str,
    ) -> Result<(), LogiHubError> {
        match self.run_checked("wpctl", &["status"]) {
            Ok(status_out) => {
                let (outputs, _) = parse_wpctl_status(&status_out);
                let target = resolve_g733_or_default_target(&outputs, "@DEFAULT_AUDIO_SINK@");
                let args: Vec<&str> = wpctl_template
                    .iter()
                    .map(|&a| if a == "{target}" { target.as_str() } else { a })
                    .collect();
                self.run_checked("wpctl", &args)?;
                Ok(())
            }
            Err(LogiHubError::Unsupported(_)) => {
                let sinks_raw = self.run_checked("pactl", &["list", "sinks", "short"])?;
                let outputs = parse_pactl_short_nodes(&sinks_raw, None);
                let target = resolve_g733_pactl_target(&outputs, "@DEFAULT_SINK@");
                self.run_checked("pactl", &[pactl_cmd, &target, pactl_val])?;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    fn apply_source_op(
        &self,
        wpctl_template: &[&str],
        pactl_cmd: &str,
        pactl_val: &str,
    ) -> Result<(), LogiHubError> {
        match self.run_checked("wpctl", &["status"]) {
            Ok(status_out) => {
                let (_, inputs) = parse_wpctl_status(&status_out);
                let target = resolve_g733_or_default_target(&inputs, "@DEFAULT_AUDIO_SOURCE@");
                let args: Vec<&str> = wpctl_template
                    .iter()
                    .map(|&a| if a == "{target}" { target.as_str() } else { a })
                    .collect();
                self.run_checked("wpctl", &args)?;
                Ok(())
            }
            Err(LogiHubError::Unsupported(_)) => {
                let sources_raw = self.run_checked("pactl", &["list", "sources", "short"])?;
                let inputs = parse_pactl_short_nodes(&sources_raw, None);
                let target = resolve_g733_pactl_target(&inputs, "@DEFAULT_SOURCE@");
                self.run_checked("pactl", &[pactl_cmd, &target, pactl_val])?;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    fn run_checked(&self, program: &str, args: &[&str]) -> Result<String, LogiHubError> {
        let out = self.runner.run(program, args)?;
        if !out.success {
            return Err(LogiHubError::Hardware(format!(
                "{program} {:?} failed: {}",
                args,
                out.stderr.trim()
            )));
        }
        Ok(out.stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[derive(Clone)]
    enum MockReply {
        Out(CmdOutput),
        Unsupported(String),
    }

    impl MockReply {
        fn into_result(self) -> Result<CmdOutput, LogiHubError> {
            match self {
                Self::Out(out) => Ok(out),
                Self::Unsupported(msg) => Err(LogiHubError::Unsupported(msg)),
            }
        }
    }

    type CallLog = Arc<Mutex<Vec<(String, Vec<String>)>>>;
    type ResponseMap = Arc<Mutex<HashMap<(String, Vec<String>), MockReply>>>;

    #[derive(Clone)]
    struct MockRunner {
        calls: CallLog,
        responses: ResponseMap,
        default_response: MockReply,
    }

    impl MockRunner {
        fn new(default_response: MockReply) -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                responses: Arc::new(Mutex::new(HashMap::new())),
                default_response,
            }
        }

        fn with_response(self, program: &str, args: &[&str], response: MockReply) -> Self {
            let key = (
                program.to_string(),
                args.iter().map(|s| (*s).to_string()).collect(),
            );
            self.responses.lock().unwrap().insert(key, response);
            self
        }

        fn calls(&self) -> Vec<(String, Vec<String>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CommandRunner for MockRunner {
        fn run(&self, program: &str, args: &[&str]) -> Result<CmdOutput, LogiHubError> {
            let owned_args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
            self.calls
                .lock()
                .unwrap()
                .push((program.to_string(), owned_args.clone()));
            let key = (program.to_string(), owned_args);
            let reply = self
                .responses
                .lock()
                .unwrap()
                .get(&key)
                .cloned()
                .unwrap_or_else(|| self.default_response.clone());
            reply.into_result()
        }
    }

    fn ok_out(stdout: &str) -> MockReply {
        MockReply::Out(CmdOutput {
            success: true,
            stdout: stdout.to_string(),
            stderr: String::new(),
        })
    }

    fn err_unsupported(msg: &str) -> MockReply {
        MockReply::Unsupported(msg.to_string())
    }

    const SAMPLE_WPCTL_STATUS: &str = "\
Audio
 ├─ Devices:
 │      47. G733 Gaming Headset                 [alsa]
 │  
 ├─ Sinks:
 │  *   35. Loopback Analog Stereo              [vol: 0.38]
 │      70. G733 Gaming Headset Analog Stereo   [vol: 0.40]
 │  
 ├─ Sources:
 │  *   48. Loopback Analog Stereo              [vol: 1.00]
 │      71. G733 Gaming Headset Mono            [vol: 0.85]
 │  
 └─ Streams:
";

    #[test]
    fn parses_wpctl_status_and_resolves_g733_node_vs_fallback() {
        let (sinks, sources) = parse_wpctl_status(SAMPLE_WPCTL_STATUS);
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0].id, 35);
        assert!(sinks[0].is_default);
        assert_eq!(sinks[1].id, 70);
        assert_eq!(sinks[1].name, "G733 Gaming Headset Analog Stereo");
        assert_eq!(
            resolve_g733_or_default_target(&sinks, "@DEFAULT_AUDIO_SINK@"),
            "70"
        );
        assert_eq!(
            resolve_g733_or_default_target(&sources, "@DEFAULT_AUDIO_SOURCE@"),
            "71"
        );
        assert_eq!(
            resolve_g733_or_default_target(&sinks[..1], "@DEFAULT_AUDIO_SINK@"),
            "@DEFAULT_AUDIO_SINK@"
        );
    }

    #[test]
    fn parses_wpctl_volume_and_mute_with_clamp() {
        assert_eq!(parse_wpctl_volume("Volume: 0.40"), Some((40, false)));
        assert_eq!(parse_wpctl_volume("Volume: 0.85 [MUTED]"), Some((85, true)));
        assert_eq!(parse_wpctl_volume("Volume: 1.35"), Some((100, false)));
        assert_eq!(parse_wpctl_volume("invalid"), None);
    }

    #[test]
    fn read_state_falls_back_to_pactl_when_wpctl_missing() {
        let runner = MockRunner::new(err_unsupported("missing"))
            .with_response("wpctl", &["status"], err_unsupported("wpctl is not installed"))
            .with_response(
                "pactl",
                &["get-default-sink"],
                ok_out("alsa_output.pci-0000_00_1f.3.analog-stereo\n"),
            )
            .with_response(
                "pactl",
                &["list", "sinks", "short"],
                ok_out(
                    "10\talsa_output.pci-0000_00_1f.3.analog-stereo\tPipeWire\ts16le\tRUNNING\n\
                     22\talsa_output.usb-Logitech_G733_Gaming_Headset-00.analog-stereo\tPipeWire\ts16le\tIDLE\n",
                ),
            )
            .with_response(
                "pactl",
                &["get-default-source"],
                ok_out("alsa_input.usb-Logitech_G733_Gaming_Headset-00.mono-fallback\n"),
            )
            .with_response(
                "pactl",
                &["list", "sources", "short"],
                ok_out(
                    "23\talsa_input.usb-Logitech_G733_Gaming_Headset-00.mono-fallback\tPipeWire\ts16le\tRUNNING\n",
                ),
            )
            .with_response(
                "pactl",
                &[
                    "get-sink-volume",
                    "alsa_output.usb-Logitech_G733_Gaming_Headset-00.analog-stereo",
                ],
                ok_out("Volume: front-left: 42598 /  65% / -11.23 dB"),
            )
            .with_response(
                "pactl",
                &[
                    "get-sink-mute",
                    "alsa_output.usb-Logitech_G733_Gaming_Headset-00.analog-stereo",
                ],
                ok_out("Mute: no\n"),
            )
            .with_response(
                "pactl",
                &[
                    "get-source-volume",
                    "alsa_input.usb-Logitech_G733_Gaming_Headset-00.mono-fallback",
                ],
                ok_out("Volume: mono: 52428 /  80% / -5.80 dB"),
            )
            .with_response(
                "pactl",
                &[
                    "get-source-mute",
                    "alsa_input.usb-Logitech_G733_Gaming_Headset-00.mono-fallback",
                ],
                ok_out("Mute: yes\n"),
            )
            .with_response("easyeffects", &["--version"], ok_out("7.1.0\n"));

        let backend = PipeWireAudioBackend::with_runner(runner);
        let state = backend.read_state().expect("pactl fallback succeeds");
        assert!(state.pipewire_available);
        assert!(state.easyeffects_available);
        assert_eq!(state.output_volume, Some(65));
        assert!(!state.output_muted);
        assert_eq!(state.input_volume, Some(80));
        assert!(state.input_muted);
        assert_eq!(state.outputs.len(), 2);
        assert_eq!(state.inputs.len(), 1);
    }

    #[test]
    fn read_state_graceful_when_pipewire_and_easyeffects_absent() {
        let runner = MockRunner::new(err_unsupported("not installed"));
        let backend = PipeWireAudioBackend::with_runner(runner);
        let state = backend
            .read_state()
            .expect("missing tools should degrade gracefully");
        assert!(!state.pipewire_available);
        assert!(!state.easyeffects_available);
        assert!(state.warning.is_some());
    }

    #[test]
    fn volume_clamps_to_100_and_mute_toggles_target_g733_node() {
        let runner = MockRunner::new(ok_out("")).with_response(
            "wpctl",
            &["status"],
            ok_out(SAMPLE_WPCTL_STATUS),
        );
        let backend = PipeWireAudioBackend::with_runner(runner.clone());

        backend.set_output_volume(150).expect("set output volume");
        backend.toggle_input_mute().expect("toggle input mute");
        backend.set_input_mute(true).expect("set input mute");

        let calls = runner.calls();
        assert!(calls.contains(&(
            "wpctl".into(),
            vec!["set-volume".into(), "70".into(), "100%".into()],
        )));
        assert!(calls.contains(&(
            "wpctl".into(),
            vec!["set-mute".into(), "71".into(), "toggle".into()],
        )));
        assert!(calls.contains(&(
            "wpctl".into(),
            vec!["set-mute".into(), "71".into(), "1".into()],
        )));
    }

    #[test]
    fn eq_preset_validation_rejects_injection_and_traversal() {
        let runner = MockRunner::new(ok_out(""));
        let backend = PipeWireAudioBackend::with_runner(runner.clone());

        for bad in ["--help", "-l", "../evil", "foo/bar", "a;rm -rf", "a$(id)"] {
            assert!(
                backend.apply_eq_preset(Some(bad)).is_err(),
                "expected '{bad}' to be rejected"
            );
        }

        assert_eq!(backend.apply_eq_preset(None).unwrap(), None);
        assert_eq!(backend.apply_eq_preset(Some("   ")).unwrap(), None);
        assert_eq!(
            backend.apply_eq_preset(Some("G733 Bass")).unwrap(),
            Some("G733 Bass".into())
        );
        assert_eq!(
            backend.apply_eq_preset(Some("FPS_Footsteps")).unwrap(),
            Some("FPS_Footsteps".into())
        );

        let calls = runner.calls();
        assert!(calls.contains(&("easyeffects".into(), vec!["-l".into(), "G733 Bass".into()],)));
        assert!(calls.contains(&(
            "easyeffects".into(),
            vec!["-l".into(), "FPS_Footsteps".into()],
        )));
    }

    #[test]
    fn discover_easyeffects_presets_filters_invalid_names() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("logihub_ee_presets_{nanos}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        std::fs::write(dir.join("Music.json"), "{}").unwrap();
        std::fs::write(dir.join("FPS_Pro.json"), "{}").unwrap();
        std::fs::write(dir.join("--bad.json"), "{}").unwrap();
        std::fs::write(dir.join("ignored.txt"), "{}").unwrap();

        let found = discover_easyeffects_presets_in(std::slice::from_ref(&dir));
        assert_eq!(found, vec!["FPS_Pro".to_string(), "Music".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
