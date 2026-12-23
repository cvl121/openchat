//! Entry point for the desktop executable: starts the app library without opening a console
//! window behind it on Windows.

// No console window behind the app on Windows
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    openchat_lib::run();
}
