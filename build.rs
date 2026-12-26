fn main() {
    println!("cargo:rerun-if-changed=assets/icon/nucli.rc");
    println!("cargo:rerun-if-changed=assets/icon/nucli.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-no_exported_symbols");
    }
    #[cfg(windows)]
    {
        let split = [std::ffi::OsStr::new("SPLIT")];
        let macros = if std::env::var_os("CARGO_FEATURE_SPLIT").is_some() { &split[..] } else { embed_resource::NONE };
        let _ = embed_resource::compile("assets/icon/nucli.rc", macros);
    }
}
