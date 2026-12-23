//! The design's line icons, drawn in the text colour.

use rune::{Color, El, Icon, icon as draw};

macro_rules! icons {
    ($($name:ident = $body:literal;)*) => {
        $(pub static $name: Icon = Icon {
            name: stringify!($name),
            view: 24.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>"
            ),
        };)*
        pub static ALL: &[&Icon] = &[$(&$name),*];
    };
}

icons! {
    PANEL = r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M9 4v16"/>"#;
    SEARCH = r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>"#;
    PEN = r#"<path d="M12 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-6"/><path d="M18.4 3.6a1.8 1.8 0 0 1 2.5 2.5L12.5 14.5l-3.5 1 1-3.5z"/>"#;
    CHEVRON_RIGHT = r#"<path d="m9 6 6 6-6 6"/>"#;
    CHEVRON_DOWN = r#"<path d="m6 9 6 6 6-6"/>"#;
    BACK = r#"<path d="m15 5-7 7 7 7"/>"#;
    CLOSE = r#"<path d="m7 7 10 10M17 7 7 17"/>"#;
    LAPTOP = r#"<rect x="5" y="5" width="14" height="10" rx="1.5"/><path d="M2.5 19h19"/>"#;
    PERSON = r#"<circle cx="12" cy="8.5" r="3.5"/><path d="M5 19.5c1.2-3.3 3.8-5 7-5s5.8 1.7 7 5"/>"#;
    GEAR = r#"<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>"#;
    FOLDER = r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#;
}

pub fn icon(i: &'static Icon, color: Color) -> El {
    draw(i, 16.0).color(color)
}

pub fn small_icon(i: &'static Icon, color: Color) -> El {
    draw(i, 14.0).color(color)
}
