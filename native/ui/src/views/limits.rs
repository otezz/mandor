//! The usage limits, in sight on every page of a phone.

use rune::{El, Side};

use crate::app::{App, Menu};
use crate::components::{dialog_text, fact, limits_line, menu, menu_part, stack};
use crate::limits::{Account, Window, known_accounts};
use crate::style::Ui;

fn both(account: &Account) -> [Option<Window>; 2] {
    [account.limits.five_hour, account.limits.seven_day]
}

pub fn line(app: &App, ui: &Ui) -> Option<El> {
    let (account, whose) = app.limits()?;
    let now = app.now_ms();
    let shown = ["5h", "Week"].into_iter().zip(both(&account));
    let shown = shown.filter_map(|(name, w)| Some((name, w?)));
    let shown = shown.map(|(name, w)| {
        let words = format!("{name} {}", w.short(now));
        (words, w.level(now))
    });
    let line = limits_line(ui, shown, &whose).key(Menu::Limits.key());
    Some(line.on_press(|a: &mut App| a.menu = Some(Menu::Limits)))
}

/// Every account with when its limits reset.
pub fn list(app: &App, ui: &Ui) -> Option<El> {
    app.menu.filter(|m| *m == Menu::Limits)?;
    let now = app.now_ms();
    let parts = known_accounts(&app.sections, now)
        .into_iter()
        .map(|account| {
            let places = account.places.iter().map(|p| app.section_name(p));
            let places = places.collect::<Vec<_>>().join(", ");
            let limits = ["5-hour limit", "Weekly limit"].into_iter();
            let limits = limits.zip(both(&account));
            let limits = limits.filter_map(|(name, w)| Some(fact(ui, name, &w?.long(now))));
            menu_part(stack([dialog_text(ui, &places)].into_iter().chain(limits)))
        });
    let close = |a: &mut App| a.menu = None;
    let key = Menu::Limits.key();
    Some(menu(ui, key, Side::Bottom, "", parts, close))
}
