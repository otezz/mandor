//! The Mandor from before 0.13 was one program with its window, and served nothing at a port
//! unless it was told to. While it runs, a second one would save over its session list.

#[cfg(target_os = "linux")]
const NAME: &str = "com.otezz.mandor.SingleInstance";
#[cfg(target_os = "macos")]
const SOCKET: &str = "/tmp/com_otezz_mandor_si.sock";

#[cfg(target_os = "linux")]
fn busctl(args: &[&str]) -> bool {
    std::process::Command::new("busctl")
        .arg("--user")
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success())
}

/// On a Mac there is no way to ask without its window coming up.
pub fn runs() -> bool {
    if cfg!(debug_assertions) || !crate::service::own_data() {
        return false;
    }
    #[cfg(target_os = "linux")]
    return busctl(&["status", NAME]);
    #[cfg(target_os = "macos")]
    return std::os::unix::net::UnixStream::connect(SOCKET).is_ok();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    false
}

/// Brings its window up, which offers to restart into the new version.
pub fn show() -> bool {
    #[cfg(target_os = "linux")]
    return busctl(&[
        "call",
        NAME,
        "/com/otezz/mandor/SingleInstance",
        "org.SingleInstance.DBus",
        "ExecuteCallback",
        "ass",
        "0",
        "",
    ]);
    #[cfg(not(target_os = "linux"))]
    runs()
}
