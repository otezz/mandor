//! The page that asks a phone which Mandor to talk to.

use rune::{El, Tx};

use crate::app::{App, Connecting};
use crate::components::*;
use crate::style::Ui;

pub fn page(ui: &Ui, page: &Connecting) -> El {
    let url = address_field(
        ui,
        "connect-url",
        "Address",
        "100.64.0.1:7420",
        &page.url,
        App::typed_address,
        |a: &mut App, _: &mut Tx| a.connect(),
    );
    let token = secret_field(
        ui,
        "connect-token",
        "Token",
        "From Settings, Remote access",
        &page.token,
        App::typed_token,
        |a: &mut App, _: &mut Tx| a.connect(),
    );
    let trouble = (!page.trouble.is_empty()).then(|| event_line(ui, &page.trouble, true));
    let label = if page.busy { "Connecting" } else { "Connect" };
    let go = button(ui, label, true)
        .key("connect")
        .on_press(App::connect);
    let cancel = page.changing.then(|| {
        button(ui, "Cancel", false)
            .key("connect-cancel")
            .on_press(App::keep_access)
    });
    let words = "Remote access has to be on in Mandor. The token stays in this phone's keychain.";
    let fields = [dialog_text(ui, words), url, token].into_iter();
    main_panel(ui, false).child(form_page(
        ui,
        "Connect to Mandor",
        fields
            .chain(trouble)
            .chain([ask_actions().children(cancel).child(go)]),
    ))
}
