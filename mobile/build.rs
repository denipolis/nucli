use std::path::Path;
use std::process::Command;

fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if target.ends_with("-ios-sim") {
        let entitlements = manifest.join("ios/Simulator.entitlements");
        println!("cargo:rerun-if-changed={}", entitlements.display());
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__entitlements,{}", entitlements.display());
    }
    if target.ends_with("-ios") || target.ends_with("-ios-sim") {
        let sdk = if target.ends_with("-ios-sim") { "iphonesimulator" } else { "iphoneos" };
        let triple = if target.ends_with("-ios-sim") { "arm64-apple-ios17.0-simulator" } else { "arm64-apple-ios17.0" };
        let sources = ["ios/NucliPhotoPicker.swift", "ios/NucliViewer.swift"].map(|name| manifest.join(name));
        sources.iter().for_each(|source| println!("cargo:rerun-if-changed={}", source.display()));
        let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("libNucliPhotoPicker.dylib");
        let sdk_path = Command::new("xcrun").args(["--sdk", sdk, "--show-sdk-path"]).output().expect("xcrun").stdout;
        let sdk_path = String::from_utf8(sdk_path).expect("sdk path").trim().to_string();
        let status = Command::new("xcrun")
            .args([
                "swiftc",
                "-sdk",
                &sdk_path,
                "-target",
                triple,
                "-emit-library",
                "-parse-as-library",
                "-O",
                "-Xlinker",
                "-install_name",
                "-Xlinker",
                "@rpath/libNucliPhotoPicker.dylib",
                "-o",
                out.to_str().expect("utf8 path"),
            ])
            .args(&sources)
            .status()
            .expect("swiftc");
        assert!(status.success(), "failed to compile the photo picker shim");
        println!("cargo:rustc-link-arg-bins={}", out.display());
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@executable_path");
        for framework in ["PhotosUI", "UIKit"] {
            println!("cargo:rustc-link-arg-bins=-framework");
            println!("cargo:rustc-link-arg-bins={framework}");
        }
    }
}
