//! Desktop GUI client for Pineapple Hub.

use pineapple_core::ipc::default_socket_path;

fn main() {
    println!(
        "pineapple-gui stub (socket: {})",
        default_socket_path().display()
    );
}
