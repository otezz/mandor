fn main() {
    println!("cargo:rerun-if-changed=src/scan.m");
    println!("cargo:rerun-if-changed=src/shared.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("ios") {
        return;
    }
    cc::Build::new()
        .file("src/scan.m")
        .file("src/shared.m")
        .flag("-fobjc-arc")
        .warnings_into_errors(true)
        .compile("mandor_ios");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=UIKit");
}
