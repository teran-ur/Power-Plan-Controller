// Release builds run as a native GUI subsystem app without a console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// The binary target is named `PowerPlanController` so Cargo outputs
// `PowerPlanController.exe` per the application identity specification.
#![allow(non_snake_case)]

mod app;
mod config;
mod power;
mod tray;
mod ui;
mod windows;

use std::process::ExitCode;

fn main() -> ExitCode {
    app::run()
}
