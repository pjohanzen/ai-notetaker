#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The app relaunches itself with a flag to run local models; see `helper.rs`.
    if ai_notetaker_lib::run_as_helper() {
        return;
    }
    ai_notetaker_lib::run()
}
