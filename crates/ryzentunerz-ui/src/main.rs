#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod design;
mod elevation;
mod file_dialog;
mod icon;
mod ipc_client;
mod mock;
mod ui;
mod values;

fn main() -> eframe::Result<()> {
    ui::run()
}

#[cfg(test)]
#[path = "../../icon_resource.rs"]
mod icon_resource;
