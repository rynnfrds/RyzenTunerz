#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(err) = ryzentunerz_core::core::run_from_args() {
        eprintln!("ryzentunerz error: {err}");
        std::process::exit(1);
    }
}
