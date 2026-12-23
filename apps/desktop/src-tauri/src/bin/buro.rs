//! The `buro` command (`crates/cli`). It is a binary of this package because
//! Tauri puts every binary of the app's package in its installers; it uses
//! nothing of the app.

fn main() {
    std::process::exit(buro_cli::run_process());
}
