//! Which Mandor this is.

use serde_json::{json, Value};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The count of commits it was built from. Only the build scripts tell it.
pub fn build() -> Option<u64> {
    option_env!("MANDOR_BUILD_NUMBER")?.parse().ok()
}

pub fn own() -> String {
    told(&json!({ "version": VERSION, "build": build() })).unwrap_or_default()
}

/// From the answer of `app_info`. Before 0.13 and in some builds of it there is no build.
pub fn told(info: &Value) -> Option<String> {
    let version = info["version"].as_str()?;
    Some(match info["build"].as_u64() {
        Some(build) => format!("{version} (build {build})"),
        None => version.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_is_named_only_where_it_is_known() {
        let of = |info| told(&info);
        let new = json!({ "version": "0.13.0", "build": 524 });
        assert_eq!(of(new).as_deref(), Some("0.13.0 (build 524)"));
        let none = json!({ "version": "0.13.0", "build": null });
        assert_eq!(of(none).as_deref(), Some("0.13.0"));
        let old = json!({ "version": "0.12.0" });
        assert_eq!(of(old).as_deref(), Some("0.12.0"));
        assert_eq!(of(Value::Null), None);
        assert!(own().starts_with(VERSION));
    }
}
