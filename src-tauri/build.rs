use std::{env, fs};

fn main() {
    // On Windows the program of the model (`npm run build:helper`) goes next to the app, with its
    // libraries: see tauri.windows.conf.json. The app compiles without it, for the checks.
    if env::var("CARGO_CFG_WINDOWS").is_ok() {
        fs::create_dir_all("binaries/helper").expect("cannot create binaries/helper");
        println!("cargo:rerun-if-changed=binaries/helper");
    }
    tauri_build::build()
}
