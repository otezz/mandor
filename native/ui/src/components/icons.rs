//! The design's line icons, drawn in the text colour.

use rune::{Color, El, Icon, icon as draw};

use crate::style::Ui;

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
    CHEVRON_UP = r#"<path d="m6 15 6-6 6 6"/>"#;
    CHEVRON_DOWN = r#"<path d="m6 9 6 6 6-6"/>"#;
    BACK = r#"<path d="m15 5-7 7 7 7"/>"#;
    CLOSE = r#"<path d="m7 7 10 10M17 7 7 17"/>"#;
    LAPTOP = r#"<rect x="5" y="5" width="14" height="10" rx="1.5"/><path d="M2.5 19h19"/>"#;
    PERSON = r#"<circle cx="12" cy="8.5" r="3.5"/><path d="M5 19.5c1.2-3.3 3.8-5 7-5s5.8 1.7 7 5"/>"#;
    GEAR = r#"<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>"#;
    UP = r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#;
    STOP = r#"<rect x="7" y="7" width="10" height="10" rx="1.5" fill="currentColor"/>"#;
    MORE = r#"<path stroke-width="2.75" d="M5.5 12h.01M12 12h.01M18.5 12h.01"/>"#;
    MOON = r#"<path d="M20 14.2A8.3 8.3 0 1 1 9.8 4a6.6 6.6 0 0 0 10.2 10.2z"/>"#;
    BELL = r#"<path d="M6 10a6 6 0 0 1 12 0c0 5 2 6.5 2 6.5H4S6 15 6 10zM10 19.5a2.2 2.2 0 0 0 4 0"/>"#;
    BELL_OFF = r#"<path d="M8 5.7A6 6 0 0 1 18 10c0 2.6.5 4.2 1 5.2M16.5 16.5H4S6 15 6 10c0-.6.1-1.2.3-1.7M10 19.5a2.2 2.2 0 0 0 4 0M4 4l16 16"/>"#;
    BOLT = r#"<path d="M13 3 5 14h6l-1 7 8-11h-6z"/>"#;
    PLUS = r#"<path d="M12 5.5v13M5.5 12h13"/>"#;
    WRAP = r#"<path d="M4 6h16M4 12h12.5a3 3 0 0 1 0 6H13M4 18h4M15 15.5 12.5 18l2.5 2.5"/>"#;
    CLOCK = r#"<path d="M4.2 9.5A8.3 8.3 0 1 1 3.7 13M3.7 4.5v5h5"/><path d="M12 7.8V12l3 2"/>"#;
    HOURGLASS = r#"<path d="M6.5 3.5h11M6.5 20.5h11M8 3.5c0 4.5 4 5.5 4 8.5s-4 4-4 8.5M16 3.5c0 4.5-4 5.5-4 8.5s4 4 4 8.5"/>"#;
    PULSE = r#"<path d="M3 12h4l3-7.5 4 15 3-7.5h4"/>"#;
    PIN = r#"<path d="M9 3.5h6M10 3.5v6l-3 3.5v1.5h10V13l-3-3.5v-6M12 14.5v6"/>"#;
    PALETTE = r#"<path d="M12 3.5a8.5 8.5 0 0 0 0 17c1.4 0 2-1 1.7-2.1-.4-1.5.4-2.9 2-2.9h1.8a3 3 0 0 0 3-3c0-5-3.8-9-8.5-9z"/><path d="M8 12.5h.01M9.5 8.5h.01M14.5 8h.01"/>"#;
    CHECK = r#"<path d="m5 12 5 5 9-10"/>"#;
    BRAIN = r#"<path d="M12 5a3 3 0 0 0-6 .5A3.5 3.5 0 0 0 4 12a3.5 3.5 0 0 0 3 5.5A3 3 0 0 0 12 19zM12 5a3 3 0 0 1 6 .5A3.5 3.5 0 0 1 20 12a3.5 3.5 0 0 1-3 5.5A3 3 0 0 1 12 19z"/>"#;
    EYE = r#"<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="2.8"/>"#;
    CODE = r#"<path d="m8 7-5 5 5 5M16 7l5 5-5 5M13.5 5l-3 14"/>"#;
    TERMINAL = r#"<path d="m5 7 5 5-5 5M13 17h6"/>"#;
    CHAT = r#"<path d="M20 12a8 8 0 0 1-11.5 7.2L4 20l.9-4.3A8 8 0 1 1 20 12z"/>"#;
    COPY = r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M15 9V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h3"/>"#;
    GLOBE = r#"<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c2.5 2.5 3.5 5.5 3.5 8.5s-1 6-3.5 8.5c-2.5-2.5-3.5-5.5-3.5-8.5s1-6 3.5-8.5z"/>"#;
    LIST = r#"<path d="M9 6.5h11M9 12h11M9 17.5h11M4.5 6.5h.01M4.5 12h.01M4.5 17.5h.01"/>"#;
    PLUG = r#"<path d="M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0zM12 17v4"/>"#;
    PICTURE = r#"<rect x="3.5" y="5" width="17" height="14" rx="2"/><circle cx="8.5" cy="10" r="1.5"/><path d="m4 17 5-4 3.5 2.5L16 12l4.5 4"/>"#;
    DOWN = r#"<path d="M12 5v14M6 13l6 6 6-6"/>"#;
    LEFT = r#"<path d="M19 12H5M11 6l-6 6 6 6"/>"#;
    RIGHT = r#"<path d="M5 12h14M13 6l6 6-6 6"/>"#;
    RETURN = r#"<path d="M19 5.5v5a3 3 0 0 1-3 3H5M9.5 9 5 13.5 9.5 18"/>"#;
    KEYBOARD = r#"<rect x="2.5" y="6" width="19" height="12" rx="2"/><path d="M6.5 10h.01M10 10h.01M14 10h.01M17.5 10h.01M8 14h8"/>"#;
    CLIP = r#"<path d="m20 11.5-8 8a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7L9.7 17.2a1.7 1.7 0 0 1-2.4-2.4L15 7"/>"#;
    FILE = r#"<path d="M13 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-9zM13 3.5v6h6"/>"#;
    BRANCH = r#"<circle cx="6.5" cy="5.5" r="2.5"/><circle cx="6.5" cy="18.5" r="2.5"/><circle cx="17.5" cy="8" r="2.5"/><path d="M6.5 8v8M17.5 10.5c0 3.5-3 4-6 4.2-2.5.2-4 .7-5 1.6"/>"#;
    RESTART = r#"<path d="M19.5 12a7.5 7.5 0 1 1-2.3-5.4L20 9.2M20 4.5v4.7h-4.7"/>"#;
    FOLDER = r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#;
}

pub fn icon(i: &'static Icon, color: Color) -> El {
    draw(i, 16.0).color(color)
}

/// A small one beside words of the same colour.
pub fn quiet_icon(ui: &Ui, i: &'static Icon) -> El {
    small_icon(i, ui.c.quiet)
}

pub fn small_icon(i: &'static Icon, color: Color) -> El {
    draw(i, 14.0).color(color)
}
