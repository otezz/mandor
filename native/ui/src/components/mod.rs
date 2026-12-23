//! Every reusable piece of the interface. Views put these together and set no colours,
//! text sizes or corners of their own (`tests/consistency.rs` checks); a new look or state
//! goes in here, and into `gallery.rs`, where all of them can be seen side by side.

pub mod icons;

mod button;
mod field;
mod layout;
mod row;
mod status;

pub use button::{icon_button, nav_button, tab};
pub use field::search_field;
pub use layout::{
    brand_bar, focus_ring, footer_bar, header_bar, main_panel, nav_list, note, row_list, screen,
    sidebar_panel, tab_bar, title,
};
pub use row::{empty_line, group_header, label_header, place_header, session_row};
pub use status::{state_mark, tile, unseen_dot, working_mark};
