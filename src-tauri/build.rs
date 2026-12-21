fn main() {
    // The model of the search uses DirectML on the graphics card. Loaded when it is needed, not
    // when the app starts: without it, or with a broken one, the app would not open at all.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:DirectML.dll");
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
    }
    tauri_build::build()
}
