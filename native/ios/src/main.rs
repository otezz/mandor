//! Mandor's sessions on an iPhone: the interface of `mandor-ui` in its narrow layout.

#[cfg(target_os = "ios")]
mod scan;

use mandor_ui::phone::{self, Phone};

fn main() {
    phone::run_with(Phone {
        #[cfg(target_os = "ios")]
        scanner: Some(&scan::Camera),
        ..Default::default()
    });
}
