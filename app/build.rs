fn main() {
    // Windows' own libraries come from Windows' own folder, never from beside
    // the program. In Downloads, anything could be lying there.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    tauri_build::build()
}
