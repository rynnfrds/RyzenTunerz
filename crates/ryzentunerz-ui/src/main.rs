#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod file_dialog;
mod ipc_client;
mod mock;
mod ui;
mod values;

fn main() -> eframe::Result<()> {
    ui::run()
}
