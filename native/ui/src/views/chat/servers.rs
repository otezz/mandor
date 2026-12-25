//! What a session has used, and its MCP servers.

use rune::{El, Tx};

use crate::app::{Act, App, Menu, Servers};
use crate::chat::Info;
use crate::chat::info::{Server, Window};
use crate::chat::mcp::{CONNECTORS, by_status, summary};
use crate::components::*;
use crate::conversation::Conversation;
use crate::style::Ui;
use crate::when::clock_text;

/// From here on, a limit stands out.
const NEARLY: f64 = 90.0;

pub fn usage_menu(app: &App, ui: &Ui) -> Option<El> {
    let info = &app.conversation()?.model.info;
    let mut parts = Vec::new();
    if let Some(used) = info.context {
        let words = match info.tokens {
            Some(n) => format!("{used:.0}%, {} tokens", super::short_count(n)),
            None => format!("{used:.0}%"),
        };
        parts.push(meter(ui, "Context", &words, used));
    }
    let limits = [
        ("5-hour limit", info.five_hour),
        ("Weekly limit", info.seven_day),
    ];
    let limit = |(name, window): (&str, Option<Window>)| {
        let w = window?;
        Some(meter(ui, name, &limit_words(&w, app.now_ms()), w.used))
    };
    parts.extend(limits.into_iter().filter_map(limit));
    if parts.is_empty() {
        parts.push(dialog_text(ui, "Known after the first reply."));
    }
    let mut items = vec![menu_part(stack(parts))];
    items.push(menu_divider(ui));
    let servers = menu_item(ui, "MCP servers", &servers_words(info), false)
        .key("open-servers")
        .on_press(App::open_servers);
    items.push(servers);
    let close = |a: &mut App| a.menu = None;
    let key = Menu::Usage.key();
    Some(menu(ui, key, rune::Side::Bottom, "", items, close))
}

/// What claude started and left running.
pub fn tasks_menu(app: &App, ui: &Ui) -> Option<El> {
    let tasks = &app.conversation()?.model.info.tasks;
    let none = tasks.is_empty().then_some("Nothing is running any more.");
    let lines = tasks.iter().map(String::as_str).chain(none);
    let lines = lines.map(|t| dialog_text(ui, t));
    let close = |a: &mut App| a.menu = None;
    let (key, side) = (Menu::Tasks.key(), rune::Side::Bottom);
    let content = [menu_part(stack(lines))];
    Some(menu(
        ui,
        key,
        side,
        "Running in the background",
        content,
        close,
    ))
}

fn servers_words(info: &Info) -> String {
    if info.servers.is_empty() && !info.servers_known {
        return String::new();
    }
    summary(&info.servers)
}

/// "42%, starts again in 2h 10m".
fn limit_words(w: &Window, now_ms: u64) -> String {
    let left = w
        .resets_at
        .and_then(|at| at.checked_sub(now_ms / 1000))
        .filter(|left| *left > 0);
    let Some(minutes) = left.map(|s| s.div_ceil(60)) else {
        return format!("{:.0}%", w.used);
    };
    let (days, hours) = (minutes / 1440, minutes / 60 % 24);
    let left = match (days, hours) {
        (0, 0) => format!("{minutes}m"),
        (0, h) => format!("{h}h {}m", minutes % 60),
        (d, h) => format!("{d}d {h}h"),
    };
    format!("{:.0}%, starts again in {left}", w.used)
}

/// The limits in a few words each, and whether little is left. Without when they start again
/// if `brief`.
pub fn limit_facts(info: &Info, now_ms: u64, brief: bool) -> Vec<(String, bool)> {
    let fact = |name: &str, window: Option<Window>| {
        let w = window?;
        let again = w.resets_at.map(|at| at * 1000);
        let again = again.filter(|at| !brief && *at > now_ms);
        let again = again.map_or(String::new(), |at| {
            format!(", resets {}", clock_text(at, now_ms))
        });
        Some((format!("{name} {:.0}%{again}", w.used), w.used >= NEARLY))
    };
    let all = [fact("5h", info.five_hour), fact("Week", info.seven_day)];
    all.into_iter().flatten().collect()
}

/// How many of the MCP servers work, and whether one failed.
pub fn servers_fact(info: &Info) -> Option<(String, bool)> {
    let all = info.servers.len();
    let with = |status| info.servers.iter().filter(|s| s.status == status).count();
    (all > 0).then(|| {
        let words = format!("MCP {}/{all}", with("connected"));
        (words, with("failed") > 0)
    })
}

pub fn servers_dialog(app: &App, ui: &Ui, s: &Servers) -> El {
    let close = |a: &mut App| a.dialog = None;
    let done = button(ui, "Done", true).key("dialog-ok").on_press(close);
    let Some(c) = app.conversation() else {
        return dialog(ui, "MCP servers", [], [done], close);
    };
    let info = &c.model.info;
    let reloading = c.servers.busy(CONNECTORS);
    let label = if reloading {
        "Reloading"
    } else {
        "Reload connectors"
    };
    let reload = button(ui, label, false).key("reload-connectors");
    let reload = if reloading || !c.running {
        reload
    } else {
        reload
            .help("Picks up connectors added or removed on claude.ai")
            .on_press(App::reload_connectors)
    };
    let search = search_field(
        ui,
        "search-servers",
        "Search servers",
        &s.query,
        App::servers_query,
    );
    let mut rows = Vec::new();
    for (label, servers) in by_status(&info.servers, &crate::typing::typed(&s.query)) {
        rows.push(label_header(ui, label, servers.len()).key(format!("state-{label}")));
        rows.extend(servers.into_iter().map(|x| server(ui, c, s, x)));
    }
    if rows.is_empty() {
        rows.push(empty_line(
            ui,
            match () {
                _ if !c.running => "Claude isn't running. Send a message or start the session.",
                _ if !info.servers.is_empty() => "No server matches",
                _ if info.servers_known => "No servers are set up for this folder",
                _ => "Asking claude",
            },
        ));
    }
    let content = [
        dialog_text(ui, "Turning a server off or on is saved for this folder."),
        search,
        dialog_list(ui, "servers", rows),
    ];
    dialog(ui, "MCP servers", content, [reload, done], close)
}

fn server(ui: &Ui, c: &Conversation, s: &Servers, x: &Server) -> El {
    let login = c.servers.login.as_ref().filter(|l| l.server == x.name);
    let detail = match (login, x.status.as_str()) {
        (Some(l), _) if l.takes_address => {
            "Sign in, then wait here. If the browser ends on a page that won't load, paste its address below.".into()
        }
        (Some(_), _) => "Sign in on claude.ai, then use Reload connectors.".into(),
        (_, "connected") if x.tools == 1 => "1 tool".into(),
        (_, "connected") => format!("{} tools", x.tools),
        (_, "failed") if x.error.is_empty() => "It can't be reached".into(),
        (_, "failed") => x.error.clone(),
        _ => String::new(),
    };
    let act = |label: &str, act: Act| {
        let name = x.name.clone();
        link_button(ui, label)
            .key(format!("{label}-{}", x.name))
            .on_press(move |a: &mut App| a.act_on_server(&name, act))
    };
    let actions = match x.status.as_str() {
        _ if c.servers.busy(&x.name) => vec![working_mark(ui)],
        _ if !c.running => vec![],
        _ if login.is_some() => vec![
            link_button(ui, "Open the page")
                .key("open-login")
                .on_press(App::open_login),
            link_button(ui, "Cancel")
                .key("cancel-login")
                .on_press(App::cancel_login),
        ],
        "disabled" => vec![act("Turn on", Act::Enable)],
        "failed" => vec![
            act("Reconnect", Act::Reconnect),
            act("Turn off", Act::Disable),
        ],
        "needs-auth" => vec![
            act("Log in", Act::Login),
            act("Reconnect", Act::Reconnect),
            act("Turn off", Act::Disable),
        ],
        _ => vec![act("Turn off", Act::Disable)],
    };
    let bad = x.status == "failed" && login.is_none();
    let row =
        server_row(ui, &x.name, &x.scope, &detail, bad, actions).key(format!("server-{}", x.name));
    if !login.is_some_and(|l| l.takes_address) {
        return row;
    }
    let name = x.name.clone();
    let field = text_field(
        ui,
        "login-address",
        "",
        "http://localhost/callback?code=",
        &s.address,
        App::servers_address,
        move |a: &mut App, _: &mut Tx| a.act_on_server(&name, Act::Address),
    );
    stack([row, menu_part(field)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_always_shown_is_short() {
        let mut info = Info::default();
        assert!(limit_facts(&info, 0, false).is_empty() && servers_fact(&info).is_none());
        info.five_hour = Some(Window {
            used: 42.4,
            resets_at: Some(3600),
        });
        info.seven_day = Some(Window {
            used: 93.0,
            resets_at: None,
        });
        let brief = limit_facts(&info, 0, true);
        assert_eq!(brief, [("5h 42%".into(), false), ("Week 93%".into(), true)]);
        assert!(
            limit_facts(&info, 0, false)[0]
                .0
                .starts_with("5h 42%, resets ")
        );
        info.set_servers(&serde_json::json!([
            { "name": "a", "status": "connected" }, { "name": "b", "status": "failed" },
        ]));
        assert_eq!(servers_fact(&info), Some(("MCP 1/2".into(), true)));
    }

    #[test]
    fn a_limit_says_when_it_starts_again() {
        let words = |seconds: Option<u64>| {
            let w = Window {
                used: 42.4,
                resets_at: seconds.map(|s| 1000 + s),
            };
            limit_words(&w, 1_000_000)
        };
        assert_eq!(words(None), "42%");
        assert_eq!(words(Some(0)), "42%");
        assert_eq!(words(Some(61)), "42%, starts again in 2m");
        assert_eq!(words(Some(7800)), "42%, starts again in 2h 10m");
        assert_eq!(words(Some(183_600)), "42%, starts again in 2d 3h");
    }
}
