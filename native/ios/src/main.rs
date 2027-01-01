//! Mandor's sessions on an iPhone: the interface of `mandor-ui` in its narrow layout.

#[cfg(target_os = "ios")]
mod scan;
#[cfg(target_os = "ios")]
mod shared;
#[cfg(target_os = "ios")]
mod shoot;

use mandor_ui::phone::{self, Phone};

fn main() {
    phone::run_with(Phone {
        built: mandor_ui::built!(),
        #[cfg(target_os = "ios")]
        scanner: Some(&scan::Camera),
        #[cfg(target_os = "ios")]
        camera: Some(&shoot::Shoot),
        #[cfg(target_os = "ios")]
        shared: Some(shared::folder),
        ..Default::default()
    });
}
