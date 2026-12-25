fn main() {
    println!("cargo:rerun-if-changed=src/scan.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("ios") {
        return;
    }
    cc::Build::new()
        .file("src/scan.m")
        .flag("-fobjc-arc")
        .warnings_into_errors(true)
        .compile("scan");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=UIKit");
}
