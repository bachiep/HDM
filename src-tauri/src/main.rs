// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if hdm_lib::native_host::is_chromium_native_host_args(std::env::args()) {
        hdm_lib::native_host::run_native_host();
        return;
    }
    hdm_lib::run()
}
