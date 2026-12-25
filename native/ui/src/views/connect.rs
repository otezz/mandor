//! The page that asks a phone which Mandor to talk to.

use rune::{El, Tx};

use crate::app::{App, Connecting, Whom};
use crate::components::icons::BACK;
use crate::components::*;
use crate::style::Ui;

pub fn page(ui: &Ui, page: &Connecting, can_scan: bool) -> El {
    let or_saved = |saved: bool, hint: &'static str| match saved {
        true => "Leave empty to keep the saved one",
        false => hint,
    };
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
        or_saved(page.has_token(), "From Settings, Remote access"),
        &page.token,
        App::typed_token,
        |a: &mut App, _: &mut Tx| a.connect(),
    );
    let guarded = check_row(
        ui,
        "Behind Cloudflare Access",
        "It then needs a service token",
        page.guarded,
    )
    .key("connect-guarded")
    .on_press(App::toggle_guarded);
    let service = page.guarded.then(|| {
        let id = text_field(
            ui,
            "connect-service-id",
            "Client ID",
            "Ends in .access",
            &page.service_id,
            App::typed_service_id,
            |a: &mut App, _: &mut Tx| a.connect(),
        );
        let secret = secret_field(
            ui,
            "connect-service-secret",
            "Client secret",
            or_saved(page.has_service_secret(), "From the service token"),
            &page.service_secret,
            App::typed_service_secret,
            |a: &mut App, _: &mut Tx| a.connect(),
        );
        [id, secret]
    });
    let trouble = (!page.trouble.is_empty()).then(|| event_line(ui, &page.trouble, true));
    let label = if page.busy { "Connecting" } else { "Connect" };
    let go = button(ui, label, !can_scan)
        .key("connect")
        .on_press(App::connect);
    let head = page.changing.then(|| {
        let back = icon_button(ui, &BACK, "Back")
            .key("close-connect")
            .on_press(App::keep_access);
        header_bar(ui).child(back).child(spacer())
    });
    let title = match page.whom {
        Whom::Main => "Connect to Mandor",
        _ => "Connect to a computer",
    };
    let words = match can_scan {
        true => "Run mandor status on the computer, and scan the code that it shows.",
        false => {
            "The token is in Mandor's settings under Remote access. What you enter is kept encrypted on this phone."
        }
    };
    let scan = can_scan.then(|| {
        let scan = button(ui, "Scan the QR code", true)
            .key("connect-scan")
            .on_press(App::scan);
        let or = "Or enter the address and the token, which are in Mandor's settings under Remote access. They are kept encrypted on this phone.";
        [scan, dialog_text(ui, or)]
    });
    let fields = [dialog_text(ui, words)]
        .into_iter()
        .chain(scan.into_iter().flatten())
        .chain([url, token]);
    main_panel(ui, false).children(head).child(form_page(
        ui,
        title,
        fields
            .chain([guarded])
            .chain(service.into_iter().flatten())
            .chain(trouble)
            .chain([ask_actions().child(go)]),
    ))
}
