//! The words for which Mandor something is: its version, and the build where that is known.

use std::fmt;

use serde_json::Value;

/// What the program around this interface was built from, see `built!`.
#[derive(Clone, Copy, Default)]
pub struct Built {
    /// The backend's Cargo.toml, which has the version of everything.
    pub manifest: &'static str,
    pub number: Option<&'static str>,
}

/// The `Built` of the crate that calls it. The number comes from the build scripts. It is read there
/// and not here, so that another number doesn't compile the whole interface again.
#[macro_export]
macro_rules! built {
    () => {
        $crate::version::Built {
            manifest: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../backend/Cargo.toml"
            )),
            number: option_env!("MANDOR_BUILD_NUMBER"),
        }
    };
}

impl fmt::Display for Built {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut lines = self.manifest.lines();
        let version = lines.find_map(|l| l.strip_prefix("version = "));
        let version = version.unwrap_or("").trim_matches('"');
        f.write_str(&words(version, self.number.and_then(|n| n.parse().ok())))
    }
}

/// From the answer of `app_info` or `machine_check`; empty when it has no version.
pub fn told(info: &Value) -> String {
    words(
        info["version"].as_str().unwrap_or(""),
        info["build"].as_u64(),
    )
}

fn words(version: &str, build: Option<u64>) -> String {
    match build.filter(|_| !version.is_empty()) {
        Some(build) => format!("{version}, build {build}"),
        None => version.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_build_is_named_only_where_it_is_known() {
        let of = |number| {
            let manifest = "[package]\nname = \"mandor\"\nversion = \"1.2.3\"\n\n[dependencies]\n";
            Built { manifest, number }.to_string()
        };
        assert_eq!(of(Some("524")), "1.2.3, build 524");
        for none in [None, Some(""), Some("unknown")] {
            assert_eq!(of(none), "1.2.3");
        }
    }

    #[test]
    fn an_older_mandor_has_no_build() {
        let new = json!({ "version": "0.13.0", "build": 524 });
        assert_eq!(told(&new), "0.13.0, build 524");
        for old in [
            json!({ "version": "0.13.0" }),
            json!({ "version": "0.13.0", "build": null }),
        ] {
            assert_eq!(told(&old), "0.13.0");
        }
        assert_eq!(told(&Value::Null), "");
    }

    #[test]
    fn the_version_is_read_from_the_backend() {
        let version = Built {
            number: None,
            ..crate::built!()
        };
        let version = version.to_string();
        let numbers = version.split('.').map(|n| n.parse::<u32>());
        assert!(
            numbers.clone().count() == 3 && numbers.clone().all(|n| n.is_ok()),
            "{version}"
        );
    }
}
