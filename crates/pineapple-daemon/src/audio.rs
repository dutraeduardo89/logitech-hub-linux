//! PipeWire / WirePlumber audio and microphone control via `wpctl`.

use std::process::Command;

use pineapple_core::error::PineappleError;
use pineapple_core::models::{AudioNode, AudioState};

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

/// PipeWire audio controller powered by `wpctl`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WpctlAudioBackend;

impl WpctlAudioBackend {
    /// Creates a new `wpctl` audio backend.
    pub fn new() -> Self {
        Self
    }

    /// Reads current default sink/source volumes, mute states, and available nodes.
    pub fn read_state(&self) -> Result<AudioState, PineappleError> {
        let status_out = run_wpctl(&["status"])?;
        let (outputs, inputs) = parse_wpctl_status(&status_out);

        let (output_volume, output_muted) = run_wpctl(&["get-volume", "@DEFAULT_AUDIO_SINK@"])
            .ok()
            .and_then(|s| parse_wpctl_volume(&s))
            .map_or((None, false), |(v, m)| (Some(v), m));

        let (input_volume, input_muted) = run_wpctl(&["get-volume", "@DEFAULT_AUDIO_SOURCE@"])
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
        })
    }

    /// Sets default audio output sink volume (`0..=100`).
    pub fn set_output_volume(&self, volume: u8) -> Result<(), PineappleError> {
        let arg = format!("{}%", volume.min(100));
        run_wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", &arg])?;
        Ok(())
    }

    /// Mutes or unmutes the default audio output sink.
    pub fn set_output_mute(&self, muted: bool) -> Result<(), PineappleError> {
        run_wpctl(&[
            "set-mute",
            "@DEFAULT_AUDIO_SINK@",
            if muted { "1" } else { "0" },
        ])?;
        Ok(())
    }

    /// Sets default microphone input source volume (`0..=100`).
    pub fn set_input_volume(&self, volume: u8) -> Result<(), PineappleError> {
        let arg = format!("{}%", volume.min(100));
        run_wpctl(&["set-volume", "@DEFAULT_AUDIO_SOURCE@", &arg])?;
        Ok(())
    }

    /// Mutes or unmutes the default microphone input source.
    pub fn set_input_mute(&self, muted: bool) -> Result<(), PineappleError> {
        run_wpctl(&[
            "set-mute",
            "@DEFAULT_AUDIO_SOURCE@",
            if muted { "1" } else { "0" },
        ])?;
        Ok(())
    }

    /// Sets the default audio output sink by PipeWire node ID.
    pub fn set_default_output(&self, id: u32) -> Result<(), PineappleError> {
        run_wpctl(&["set-default", &id.to_string()])?;
        Ok(())
    }

    /// Sets the default audio input source by PipeWire node ID.
    pub fn set_default_input(&self, id: u32) -> Result<(), PineappleError> {
        run_wpctl(&["set-default", &id.to_string()])?;
        Ok(())
    }
}

fn run_wpctl(args: &[&str]) -> Result<String, PineappleError> {
    let output = Command::new("wpctl")
        .args(args)
        .output()
        .map_err(|err| PineappleError::Hardware(format!("failed to execute wpctl: {err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PineappleError::Hardware(format!(
            "wpctl {:?} failed: {}",
            args,
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_wpctl_status_output() {
        let sample = "\
Audio
 ├─ Devices:
 │      47. G733 Gaming Headset                 [alsa]
 │  
 ├─ Sinks:
 │      35. Loopback Analog Stereo              [vol: 0.38]
 │  *   70. G733 Gaming Headset Analog Stereo   [vol: 0.40]
 │  
 ├─ Sources:
 │      48. Loopback Analog Stereo              [vol: 1.00]
 │  *   71. G733 Gaming Headset Mono            [vol: 1.00]
 │  
 └─ Streams:
";
        let (sinks, sources) = parse_wpctl_status(sample);
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0].id, 35);
        assert!(!sinks[0].is_default);
        assert_eq!(sinks[1].id, 70);
        assert!(sinks[1].is_default);
        assert_eq!(sinks[1].name, "G733 Gaming Headset Analog Stereo");

        assert_eq!(sources.len(), 2);
        assert_eq!(sources[1].id, 71);
        assert!(sources[1].is_default);
    }

    #[test]
    fn parses_wpctl_volume_and_mute() {
        assert_eq!(parse_wpctl_volume("Volume: 0.40"), Some((40, false)));
        assert_eq!(parse_wpctl_volume("Volume: 0.85 [MUTED]"), Some((85, true)));
        assert_eq!(parse_wpctl_volume("invalid"), None);
    }
}
