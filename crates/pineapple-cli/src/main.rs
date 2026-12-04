//! Command-line client for Pineapple Hub.

use clap::{Parser, Subcommand};
use pineapple_core::ipc::default_socket_path;

#[derive(Debug, Parser)]
#[command(name = "pineapple", version, about = "CLI for Pineapple Hub")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show overall device and profile status.
    Status,
    /// Logitech G733 headset controls.
    G733 {
        #[command(subcommand)]
        action: G733Action,
    },
    /// Logitech G403 HERO mouse controls.
    G403 {
        #[command(subcommand)]
        action: G403Action,
    },
    /// Manage configuration profiles.
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
}

#[derive(Debug, Subcommand)]
enum G733Action {
    /// Read G733 battery telemetry.
    Battery,
    /// Configure G733 RGB lighting.
    Led {
        #[arg(long)]
        effect: String,
        #[arg(long)]
        color: Option<String>,
        #[arg(long, default_value_t = 5)]
        speed: u8,
    },
}

#[derive(Debug, Subcommand)]
enum G403Action {
    /// Set active DPI stage.
    Dpi { dpi: u16 },
}

#[derive(Debug, Subcommand)]
enum ProfileAction {
    /// List available profiles.
    List,
    /// Load a named profile.
    Load { name: String },
}

fn main() {
    let cli = Cli::parse();
    println!(
        "pineapple-cli stub: {:?} (socket: {})",
        cli.command,
        default_socket_path().display()
    );
}
