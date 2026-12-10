// Release builds on Windows are GUI apps: no console window behind the main one.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    photocoop_app_lib::run()
}
