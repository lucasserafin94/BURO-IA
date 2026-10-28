//! Prints the detected hardware profile as JSON.
//! `cargo run -p buro-hardware --example detect`

fn main() {
    let profile = buro_hardware::HardwareProfiler::new().detect();
    match serde_json::to_string_pretty(&profile) {
        Ok(json) => println!("{json}"),
        Err(e) => eprintln!("failed to serialize profile: {e}"),
    }
    println!("tier: {:?}", profile.tier());
}
