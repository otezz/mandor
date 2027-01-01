//! Every reusable piece of the interface. Views put these together and set no colours,
//! text sizes or corners of their own (`tests/ui/consistency.rs` checks); a new look or state
//! goes in here, and into `gallery.rs`, where all of them can be seen side by side.

pub mod icons;
pub mod terminal;

mod button;
mod chat;
mod choices;
mod composer;
mod dialog;
mod field;
mod layout;
mod row;
mod setting;
mod status;

pub use button::{
    icon_button, mini_button, more_button, nav_button, notice_button, program_button, program_icon,
    tab,
};
pub use chat::{
    CodeActions, DRAG_CHIP, FOUND, Links, ROW_TOP, Seek, ToolLine, answers_card, bubble,
    bubble_foot, code_block, diff_block, disclosure, drag_chip, event_line, event_with, live_line,
    mark_found, nest, nothing, peer_card, peer_head, picture, picture_viewer, prose, reading_page,
    small_prose, stack, thought, thought_step, thumbnail, todo_list, tool_row, transcript,
    transcript_row, under_bubble, under_reply,
};
pub use choices::{choices_menu, menu_link, menu_switch};
pub use composer::{
    BoxFor, above_box, ask_actions, ask_code, ask_detail, ask_panel, attachment, attachment_row,
    box_foot, button, choice, choice_list, divider, dock, drop_note, fact_line, field_with,
    file_chip, jump_button, limit_fact, line_fact, link_button, menu, menu_at, menu_danger,
    menu_divider, menu_item, menu_item_with, menu_off, menu_part, menu_session, message_box,
    message_field, picker, picker_more, picker_row, picker_with, question_list, question_part,
    remove_button, resting_field, send_button, shell_mark, spacer, suggestion, suggestion_list,
    take_button, waiting_button, wide_menu,
};
pub use dialog::{
    address_field, asking_dialog, check_row, dialog, dialog_list, dialog_talk, dialog_text,
    end_buttons, field_pair, file_row, folder_row, form_page, framed_list, prefixed_field,
    secret_field, select_field, talk_question, text_field,
};
pub use field::{field_end, find_bar, name_field, search_field};
pub use layout::{
    banner, button_row, floating, footer_bar, footer_text, header_bar, keyboard, listing,
    main_panel, nav_list, note, page_head, pane, panes, path_button, path_line, row_list, screen,
    sidebar_panel, split_panel, surfaced, tab_bar, title, title_bar, title_with, toast,
    whole_panel,
};
pub use row::{
    chosen_row, earlier_row, empty_line, group_header, kept_mark, label_header, landing_mark,
    place_header, row_actions, session_row, shared_line,
};
pub use setting::{
    color_sample, qr_code, setting_buttons, setting_head, setting_link, setting_part, setting_row,
    settings_page, settings_tabs, step_button, stepper, switch, text_area, theme_sample,
};
pub use status::{
    attention_bell, attention_line, fact, limits_line, meter, muted_mark, pin_mark, pr_mark,
    server_row, state_mark, tasks_button, tasks_mark, tile, unseen_dot, usage, usage_ring,
    working_mark, yolo_mark,
};
pub use terminal::{Cap, extra_key, key_bar, terminal_note, terminal_screen};
