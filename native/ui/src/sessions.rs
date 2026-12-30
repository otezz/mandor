//! The session lists as the sidebar shows them: which rows, in which order, in which state.
//! Nothing here knows about the toolkit.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::limits::Limits;
use crate::when::clock_text;

const RECENT_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub collapsed: bool,
    /// Sessions started in this folder join the group.
    pub dir: Option<String>,
    pub name_prefix: Option<String>,
    pub worktree: bool,
    /// `""` is claude's own default, `None` the default setting.
    pub model: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub kind: String,
    pub group_id: Option<String>,
    pub status: String,
    pub live: bool,
    pub waiting: bool,
    /// What claude started and left running.
    pub background_tasks: usize,
    pub last_active_at: Option<u64>,
    pub muted: bool,
    pub no_suspend: bool,
    /// Starts without permission requests.
    pub want_yolo: bool,
    /// Keeps nothing on disk, and is gone once it stops.
    pub incognito: bool,
    pub pr: Option<PullRequest>,
    pub limit_stop: Option<LimitStop>,
    pub cut_off: Option<CutOff>,
    /// Only told of a session in the chat view.
    pub continue_after_restart: Option<bool>,
}

impl Session {
    /// For its row: what stopped it before it was done, and why.
    fn stopped(&self, now_ms: u64) -> Option<(String, &'static str)> {
        let cut_off = self.cut_off.map(|cut_off| {
            let words = if cut_off.continues {
                "continues soon"
            } else {
                "cut off"
            };
            (words.to_owned(), "A restart cut it off")
        });
        cut_off.or_else(|| {
            let limit = self.limit_stop?;
            Some((limit.words(now_ms), "It reached the usage limit"))
        })
    }
}

/// The end of Mandor, as at a restart, cut off what a session did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CutOff {
    /// It goes on by itself in a moment.
    pub continues: bool,
}

/// A usage limit of claude's stopped a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LimitStop {
    pub resets_at: u64,
    /// It goes on by itself then.
    pub continues: bool,
}

impl LimitStop {
    pub fn is_over(self, now_ms: u64) -> bool {
        now_ms >= self.resets_at
    }

    /// For its row, where there is little room.
    fn words(self, now_ms: u64) -> String {
        let at = clock_text(self.resets_at, now_ms);
        match (self.continues, self.is_over(now_ms)) {
            (true, false) => format!("continues {at}"),
            (true, true) => "continues soon".into(),
            (false, false) => format!("limit until {at}"),
            (false, true) => "limit has reset".into(),
        }
    }
}

/// The pull request claude opened from a session.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PullRequest {
    pub pr_number: u64,
    pub pr_url: String,
}

impl Session {
    pub fn title(&self) -> &str {
        if self.name.is_empty() {
            self.folder()
        } else {
            &self.name
        }
    }

    /// It has no saved name, and must be known for what it is.
    pub fn name_incognito(&mut self) {
        if self.incognito {
            self.name = format!("Incognito: {}", self.title());
        }
    }

    pub fn folder(&self) -> &str {
        self.cwd.rsplit('/').find(|p| !p.is_empty()).unwrap_or("")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SessionList {
    pub groups: Vec<Group>,
    pub sessions: Vec<Session>,
    pub limits: Option<Limits>,
}

impl SessionList {
    pub fn group_of(&self, s: &Session) -> Option<&Group> {
        let id = s.group_id.as_deref()?;
        self.groups.iter().find(|g| g.id == id)
    }
}

/// Where on a row something is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Above,
    Below,
    /// In the group the row heads.
    Inside,
}

/// The first of `ids` after `at`, or `at` itself with `Edge::Above`; `None` for the end. What
/// moves is not in the way.
fn before<'a>(
    ids: impl Iterator<Item = &'a str>,
    moved: &str,
    at: &str,
    edge: Edge,
) -> Option<String> {
    let mut from = ids.skip_while(|id| *id != at);
    if edge != Edge::Above {
        from.next();
    }
    from.find(|id| *id != moved).map(str::to_owned)
}

impl SessionList {
    /// The group a session gets into and the session it comes before, when dropped on `at`.
    pub fn session_drop(
        &self,
        moved: &str,
        at: &str,
        edge: Edge,
    ) -> Option<(Option<String>, Option<String>)> {
        let target = self.sessions.iter().find(|s| s.id == at && s.id != moved)?;
        let group = self.group_of(target).map(|g| g.id.as_str());
        let beside = self
            .sessions
            .iter()
            .filter(|s| self.group_of(s).map(|g| g.id.as_str()) == group);
        let ids = beside.map(|s| s.id.as_str());
        Some((group.map(str::to_owned), before(ids, moved, at, edge)))
    }

    /// The group that `moved` comes before when dropped on `at`; `None` inside for the end.
    pub fn group_drop(&self, moved: &str, at: &str, edge: Edge) -> Option<Option<String>> {
        let ids = self.groups.iter().map(|g| g.id.as_str());
        (moved != at).then(|| before(ids, moved, at, edge))
    }
}

/// Where a session list lives: this computer's default profile when both are `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Place {
    pub machine: Option<String>,
    pub profile: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionRef {
    pub place: Place,
    pub id: String,
}

/// One session list and the heading it goes under; the default list has none of its own.
#[derive(Clone, Debug, Default)]
pub struct Section {
    pub place: Place,
    pub heading: Option<Heading>,
    pub list: SessionList,
    /// The window is about something else.
    pub left_out: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heading {
    pub name: String,
    /// How a machine is doing, in a word.
    pub note: String,
    /// The same in a sentence, when something is wrong.
    pub trouble: Option<String>,
    /// Another machine, rather than a profile of this one.
    pub machine: bool,
}

/// Another computer running Mandor, as `machines_list` names it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub url: String,
}

/// Keeps one section or more per machine, in the machines' order, after this computer's.
pub fn set_machines(sections: &mut Vec<Section>, machines: &[Machine]) {
    let old = std::mem::take(sections);
    let of = |machine: Option<&String>| {
        let own = old
            .iter()
            .filter(move |s| s.place.machine.as_ref() == machine);
        own.cloned().collect::<Vec<_>>()
    };
    sections.extend(of(None));
    for m in machines {
        let mut own = of(Some(&m.id));
        if own.is_empty() {
            own.push(Section {
                place: Place {
                    machine: Some(m.id.clone()),
                    profile: None,
                },
                heading: Some(Heading {
                    note: "Connecting".into(),
                    machine: true,
                    ..Heading::default()
                }),
                list: SessionList::default(),
                left_out: false,
            });
        }
        if let Some(h) = &mut own[0].heading {
            h.name.clone_from(&m.name);
        }
        sections.append(&mut own);
    }
}

/// A profile's id (`None` for the default one), its name and its sessions.
pub type ProfileList = (Option<String>, String, SessionList);

/// Puts a computer's freshly read lists in place of the ones it had.
pub fn set_lists(sections: &mut Vec<Section>, machine: Option<&String>, lists: Vec<ProfileList>) {
    let theirs = |s: &Section| s.place.machine.as_ref() == machine;
    // A machine removed in the meantime has no place left.
    let Some(at) = sections.iter().position(theirs) else {
        return;
    };
    let first = sections[at].heading.clone();
    sections.retain(|s| !theirs(s));
    let new = lists.into_iter().map(|(profile, name, mut list)| {
        list.sessions.iter_mut().for_each(Session::name_incognito);
        let heading = match (&profile, &first) {
            (None, first) => first.clone(),
            (Some(_), Some(machine)) => Some(Heading {
                name: format!("{} \u{b7} {name}", machine.name),
                machine: true,
                ..Heading::default()
            }),
            (Some(_), None) => Some(Heading {
                name,
                ..Heading::default()
            }),
        };
        let place = Place {
            machine: machine.cloned(),
            profile,
        };
        Section {
            place,
            heading,
            list,
            left_out: false,
        }
    });
    sections.splice(at..at, new);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Filter {
    #[default]
    All,
    Active,
    Recent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Asks,
    Unseen,
    Working,
    Idle,
    /// Suspended, or not started since Mandor was.
    Asleep,
    /// claude ended by itself.
    Exited,
}

pub fn row_state(s: &Session) -> RowState {
    match s.status.as_str() {
        _ if s.waiting => RowState::Asks,
        "needs-attention" => RowState::Unseen,
        "working" => RowState::Working,
        _ if s.live => RowState::Idle,
        "exited" => RowState::Exited,
        _ => RowState::Asleep,
    }
}

/// A project's tile: its letter, and which of the tile colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub letter: char,
    pub color: usize,
}

pub const TILE_COLORS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct SessionRow {
    pub at: SessionRef,
    pub title: String,
    pub state: RowState,
    pub age: String,
    /// What there is to say about the limit that stopped it.
    /// Where it stopped before it was done: what comes next, and why it did.
    pub stopped: Option<(String, &'static str)>,
    pub tile: Tile,
    /// Mandor doesn't suspend it for idling.
    pub pinned: bool,
    /// How many tasks go on in the background.
    pub tasks: usize,
    pub live: bool,
    pub muted: bool,
    /// Works without permission requests.
    pub yolo: bool,
    pub pr: Option<PullRequest>,
    pub cwd: String,
    /// Under a group's header, which already carries the tile.
    pub grouped: bool,
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupRow {
    /// Names the group among every list's groups; what collapsing is remembered under.
    pub key: String,
    pub place: Place,
    /// `None` for the sessions in no group.
    pub id: Option<String>,
    pub name: String,
    pub tile: Option<Tile>,
    pub count: usize,
    pub collapsed: bool,
    pub asks: bool,
    /// The folder whose sessions it collects.
    pub dir: Option<String>,
}

/// A machine or profile, over its groups.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceRow {
    /// As in `GroupRow`.
    pub key: String,
    pub place: Place,
    pub heading: Heading,
    /// Nothing is above it.
    pub first: bool,
    pub count: usize,
    pub collapsed: bool,
    pub asks: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Place(PlaceRow),
    Group(GroupRow),
    /// Part of the place with this key.
    Label {
        place: String,
        name: String,
        count: usize,
    },
    Session(SessionRow),
    Empty(String),
}

pub struct ListView<'a> {
    pub filter: Filter,
    pub query: &'a str,
    /// Groups collapsed here only: the ungrouped, and other places' groups.
    pub collapsed: &'a HashSet<String>,
    pub current: Option<&'a SessionRef>,
    /// In front of the user, so nothing in it is unseen.
    pub seen: Option<&'a SessionRef>,
    pub now_ms: u64,
    /// Heads the default list when there are others.
    pub own_name: &'a str,
}

fn hash(text: &str) -> u32 {
    text.chars()
        .fold(0u32, |n, c| n.wrapping_mul(31).wrapping_add(c as u32))
}

/// A colour for each group, from its id: it survives renaming and reordering. Groups share
/// a colour only when there are more groups than colours.
fn tile_colors(groups: &[Group]) -> BTreeMap<&str, usize> {
    let mut ids: Vec<&str> = groups.iter().map(|g| g.id.as_str()).collect();
    ids.sort_unstable();
    let mut used = [false; TILE_COLORS];
    let mut out = BTreeMap::new();
    for id in ids {
        if used.iter().all(|u| *u) {
            used = [false; TILE_COLORS];
        }
        let mut i = hash(id) as usize % TILE_COLORS;
        while used[i] {
            i = (i + 1) % TILE_COLORS;
        }
        used[i] = true;
        out.insert(id, i);
    }
    out
}

fn letter(name: &str) -> char {
    let c = name.trim().chars().next().unwrap_or('?');
    c.to_uppercase().next().unwrap_or(c)
}

fn session_tile(s: &Session, list: &SessionList, colors: &BTreeMap<&str, usize>) -> Tile {
    match list.group_of(s) {
        Some(g) => Tile {
            letter: letter(&g.name),
            color: colors.get(g.id.as_str()).copied().unwrap_or(0),
        },
        None => Tile {
            letter: letter(s.folder()),
            color: hash(s.folder()) as usize % TILE_COLORS,
        },
    }
}

pub fn tile_for(s: &Session, list: &SessionList) -> Tile {
    session_tile(s, list, &tile_colors(&list.groups))
}

pub fn group_tile(g: &Group, list: &SessionList) -> Tile {
    Tile {
        letter: letter(&g.name),
        color: tile_colors(&list.groups)
            .get(g.id.as_str())
            .copied()
            .unwrap_or(0),
    }
}

/// How long ago, as short as it gets: "now", "5m", "7h", "3d", "6w".
pub fn age_text(at_ms: Option<u64>, now_ms: u64) -> String {
    let Some(at) = at_ms else {
        return String::new();
    };
    let minutes = now_ms.saturating_sub(at) / 60_000;
    let (hours, days) = (minutes / 60, minutes / 60 / 24);
    match () {
        _ if minutes < 1 => "now".into(),
        _ if minutes < 60 => format!("{minutes}m"),
        _ if hours < 24 => format!("{hours}h"),
        _ if days < 14 => format!("{days}d"),
        _ => format!("{}w", days / 7),
    }
}

pub fn active_count(sections: &[Section]) -> usize {
    let sections = sections.iter().filter(|s| !s.left_out);
    let sessions = sections.flat_map(|s| &s.list.sessions);
    sessions.filter(|s| s.live).count()
}

/// A session that wants a look.
#[derive(Clone, Debug, PartialEq)]
pub struct Attention {
    pub at: SessionRef,
    pub title: String,
    /// It waits for an answer, rather than being finished and not seen yet.
    pub asks: bool,
    /// The machine or profile it is on and its group.
    pub place: String,
}

/// Those that wait for an answer first. The one in front is being seen.
pub fn attention(sections: &[Section], seen: Option<&SessionRef>) -> Vec<Attention> {
    let one = |section: &Section, s: &Session| {
        let at = SessionRef {
            place: section.place.clone(),
            id: s.id.clone(),
        };
        let asks = match row_state(s) {
            RowState::Asks => true,
            RowState::Unseen if seen != Some(&at) => false,
            _ => return None,
        };
        let heading = section.heading.as_ref().map(|h| h.name.as_str());
        let group = section.list.group_of(s).map(|g| g.name.as_str());
        let place: Vec<&str> = heading.into_iter().chain(group).collect();
        Some(Attention {
            at,
            title: s.title().to_owned(),
            asks,
            place: place.join(" \u{b7} "),
        })
    };
    let all = |sec| {
        let sec: &Section = sec;
        sec.list.sessions.iter().filter_map(move |s| one(sec, s))
    };
    let sections = sections.iter().filter(|s| !s.left_out);
    let mut found: Vec<Attention> = sections.flat_map(all).collect();
    found.sort_by_key(|a| !a.asks);
    found
}

pub fn needs_you(found: &[Attention]) -> String {
    let asking = found.iter().filter(|a| a.asks).count();
    match (asking, found.len()) {
        (0, 0) => "Nothing needs you".into(),
        (0, 1) => "1 session finished".into(),
        (0, n) => format!("{n} sessions finished"),
        (1, _) => "1 session needs you".into(),
        (n, _) => format!("{n} sessions need you"),
    }
}

pub fn find<'a>(sections: &'a [Section], at: &SessionRef) -> Option<(&'a Section, &'a Session)> {
    let section = sections.iter().find(|s| s.place == at.place)?;
    let session = section.list.sessions.iter().find(|s| s.id == at.id)?;
    Some((section, session))
}

fn place_key(place: &Place) -> String {
    let part = |p: &Option<String>| p.clone().unwrap_or_default();
    format!("{}/{}", part(&place.machine), part(&place.profile))
}

struct Rows<'a> {
    view: &'a ListView<'a>,
    query: String,
}

impl Rows<'_> {
    fn matches(&self, s: &Session) -> bool {
        let has = |text: &str| text.to_lowercase().contains(&self.query);
        self.query.is_empty() || has(s.title()) || has(&s.cwd)
    }

    /// When something last happened in it. The list can come from just before a message was
    /// written, with the time of the one before.
    fn last_active(&self, s: &Session) -> Option<u64> {
        match row_state(s) {
            RowState::Working => Some(self.view.now_ms),
            _ => s.last_active_at,
        }
    }

    fn shows(&self, s: &Session) -> bool {
        let since = self.view.now_ms.saturating_sub(RECENT_MS);
        self.matches(s)
            && match self.view.filter {
                Filter::All => true,
                Filter::Active => s.live,
                Filter::Recent => self.last_active(s).is_some_and(|at| at >= since),
            }
    }

    fn place(&self, section: &Section, several: bool) -> Option<PlaceRow> {
        let own = || Heading {
            name: self.view.own_name.to_owned(),
            machine: true,
            ..Heading::default()
        };
        let heading = section.heading.clone().or_else(|| several.then(own))?;
        let key = place_key(&section.place);
        let shown = section.list.sessions.iter().filter(|s| self.shows(s));
        let (count, asks) = shown.fold((0, false), |(n, asks), s| (n + 1, asks || s.waiting));
        Some(PlaceRow {
            collapsed: self.view.collapsed.contains(&key),
            key,
            place: section.place.clone(),
            heading,
            first: false,
            count,
            asks,
        })
    }

    fn row(&self, section: &Section, s: &Session, tile: Tile, grouped: bool) -> SessionRow {
        let at = SessionRef {
            place: section.place.clone(),
            id: s.id.clone(),
        };
        let current = self.view.current == Some(&at);
        let state = match row_state(s) {
            RowState::Unseen if self.view.seen == Some(&at) => RowState::Idle,
            state => state,
        };
        SessionRow {
            title: s.title().to_owned(),
            state,
            age: age_text(s.last_active_at, self.view.now_ms),
            stopped: s
                .stopped(self.view.now_ms)
                .filter(|_| !matches!(state, RowState::Asks | RowState::Working)),
            tile,
            pinned: s.no_suspend,
            tasks: if s.live { s.background_tasks } else { 0 },
            live: s.live,
            muted: s.muted,
            yolo: s.want_yolo,
            pr: s.pr.clone().filter(|pr| !pr.pr_url.is_empty()),
            cwd: s.cwd.clone(),
            grouped,
            current,
            at,
        }
    }

    fn grouped(&self, section: &Section, out: &mut Vec<Item>) {
        let list = &section.list;
        let narrowed = self.view.filter == Filter::Active || !self.query.is_empty();
        let colors = tile_colors(&list.groups);
        let is_member = |s: &Session, g: Option<&Group>| match g {
            Some(g) => s.group_id.as_deref() == Some(&g.id),
            None => list.group_of(s).is_none(),
        };
        for g in list.groups.iter().map(Some).chain([None]) {
            let shown = list.sessions.iter().filter(|s| self.shows(s));
            let members: Vec<&Session> = shown.filter(|s| is_member(s, g)).collect();
            if members.is_empty() && (narrowed || g.is_none()) {
                continue;
            }
            let headed = !list.groups.is_empty();
            let key = format!("{}/{}", place_key(&section.place), g.map_or("", |g| &g.id));
            let saved = g.is_some_and(|g| g.collapsed) && section.place == Place::default();
            let collapsed = headed && (saved || self.view.collapsed.contains(&key));
            if headed {
                out.push(Item::Group(GroupRow {
                    key,
                    place: section.place.clone(),
                    id: g.map(|g| g.id.clone()),
                    name: g.map_or("Ungrouped", |g| &g.name).to_owned(),
                    tile: g.map(|g| Tile {
                        letter: letter(&g.name),
                        color: colors[g.id.as_str()],
                    }),
                    count: members.len(),
                    collapsed,
                    asks: members.iter().any(|s| s.waiting),
                    dir: g.and_then(|g| g.dir.clone()),
                }));
            }
            if !collapsed {
                out.extend(members.into_iter().map(|s| {
                    let tile = session_tile(s, list, &colors);
                    Item::Session(self.row(section, s, tile, headed))
                }));
            }
        }
    }

    fn recent(&self, section: &Section, out: &mut Vec<Item>) {
        let shown = section.list.sessions.iter().filter(|s| self.shows(s));
        let mut hits: Vec<&Session> = shown.collect();
        hits.sort_by_key(|s| std::cmp::Reverse(self.last_active(s)));
        for (name, live) in [("Active", true), ("Inactive", false)] {
            let rows: Vec<Item> = hits
                .iter()
                .filter(|s| s.live == live)
                .map(|s| Item::Session(self.row(section, s, tile_for(s, &section.list), false)))
                .collect();
            if !rows.is_empty() {
                out.push(Item::Label {
                    place: place_key(&section.place),
                    name: name.into(),
                    count: rows.len(),
                });
                out.extend(rows);
            }
        }
    }
}

pub fn items(sections: &[Section], view: &ListView) -> Vec<Item> {
    let query = view.query.trim();
    let rows = Rows {
        view,
        query: query.to_lowercase(),
    };
    let mut out = Vec::new();
    let narrowed = view.filter != Filter::All || !query.is_empty();
    let sections = || sections.iter().filter(|s| !s.left_out);
    let several = sections().count() > 1;
    for section in sections() {
        if let Some(mut place) = rows.place(section, several) {
            if narrowed && place.count == 0 {
                continue;
            }
            let collapsed = place.collapsed;
            place.first = out.is_empty();
            out.push(Item::Place(place));
            if collapsed {
                continue;
            }
        }
        match view.filter {
            Filter::Recent => rows.recent(section, &mut out),
            _ => rows.grouped(section, &mut out),
        }
    }
    if out.is_empty() {
        out.push(Item::Empty(match view.filter {
            _ if !query.is_empty() => format!("No session matches \u{201c}{query}\u{201d}"),
            Filter::All => "No sessions yet".into(),
            Filter::Active => "Nothing is running".into(),
            Filter::Recent => "Nothing in the last day".into(),
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;
    const HOUR: u64 = 3_600_000;

    fn session(id: &str, group: Option<&str>, live: bool, age_ms: u64) -> Session {
        Session {
            id: id.into(),
            name: format!("Session {id}"),
            cwd: "/home/me/code/lumen".into(),
            group_id: group.map(Into::into),
            status: if live { "idle" } else { "suspended" }.into(),
            live,
            last_active_at: Some(NOW - age_ms),
            ..Session::default()
        }
    }

    fn group(id: &str) -> Group {
        Group {
            id: id.into(),
            name: id.into(),
            collapsed: false,
            ..Group::default()
        }
    }

    fn sections() -> Vec<Section> {
        vec![Section {
            list: SessionList {
                limits: None,
                groups: vec![group("web"), group("api"), group("empty")],
                sessions: vec![
                    session("a", Some("api"), true, 0),
                    session("b", Some("web"), false, 2 * HOUR),
                    session("c", None, true, 5 * HOUR),
                    session("d", Some("web"), true, 30 * HOUR),
                ],
            },
            ..Section::default()
        }]
    }

    fn shown(sections: &[Section], filter: Filter, query: &str, shut: &[&str]) -> Vec<String> {
        let collapsed = shut.iter().map(|s| s.to_string()).collect();
        let view = ListView {
            filter,
            query,
            collapsed: &collapsed,
            current: None,
            seen: None,
            now_ms: NOW,
            own_name: "Here",
        };
        items(sections, &view)
            .into_iter()
            .map(|i| match i {
                Item::Place(p) => format!("== {} {}", p.heading.name, p.heading.note),
                Item::Group(g) => format!("# {} {}", g.name, g.count),
                Item::Label { name, count, .. } => format!("- {name} {count}"),
                Item::Session(s) => s.at.id,
                Item::Empty(text) => text,
            })
            .collect()
    }

    #[test]
    fn a_dropped_session_lands_beside_the_row() {
        let session = |id: &str, group: Option<&str>| Session {
            id: id.into(),
            group_id: group.map(str::to_owned),
            ..Session::default()
        };
        let list = SessionList {
            limits: None,
            groups: ["g", "h"]
                .map(|id| Group {
                    id: id.into(),
                    ..Group::default()
                })
                .into(),
            sessions: vec![
                session("a", Some("g")),
                session("x", None),
                session("b", Some("g")),
                session("c", Some("g")),
            ],
        };
        let to = |moved, at, edge| list.session_drop(moved, at, edge).unwrap();
        let in_g = |before: Option<&str>| (Some("g".to_owned()), before.map(str::to_owned));
        assert_eq!(to("c", "a", Edge::Above), in_g(Some("a")));
        assert_eq!(to("c", "a", Edge::Below), in_g(Some("b")), "x is elsewhere");
        assert_eq!(
            to("b", "a", Edge::Below),
            in_g(Some("c")),
            "never before itself"
        );
        assert_eq!(to("a", "b", Edge::Above), in_g(Some("b")));
        assert_eq!(to("x", "c", Edge::Below), in_g(None));
        assert_eq!(to("a", "x", Edge::Below), (None, None));
        assert_eq!(list.session_drop("a", "a", Edge::Above), None);
        let groups = |moved, at, edge| list.group_drop(moved, at, edge);
        assert_eq!(groups("h", "g", Edge::Above), Some(Some("g".into())));
        assert_eq!(groups("g", "h", Edge::Below), Some(None));
        assert_eq!(groups("g", "g", Edge::Below), None);
    }

    #[test]
    fn all_keeps_group_order_and_empty_groups() {
        assert_eq!(
            shown(&sections(), Filter::All, "", &[]),
            [
                "# web 2",
                "b",
                "d",
                "# api 1",
                "a",
                "# empty 0",
                "# Ungrouped 1",
                "c"
            ]
        );
    }

    #[test]
    fn active_hides_stopped_sessions_and_groups_left_empty() {
        assert_eq!(
            shown(&sections(), Filter::Active, "", &[]),
            ["# web 1", "d", "# api 1", "a", "# Ungrouped 1", "c"]
        );
        assert_eq!(active_count(&sections()), 3);
    }

    #[test]
    fn recent_is_one_list_newest_first_without_older_sessions() {
        assert_eq!(
            shown(&sections(), Filter::Recent, "", &[]),
            ["- Active 2", "a", "c", "- Inactive 1", "b"]
        );
    }

    #[test]
    fn recent_has_each_place_and_what_works_whatever_its_time_says() {
        let mut s = sections();
        s[0].list.sessions[3].status = "working".into();
        let mut profile = s[0].clone();
        profile.place.profile = Some("work".into());
        profile.heading = Some(Heading {
            name: "Work".into(),
            ..Heading::default()
        });
        profile.list.sessions = vec![session("e", None, true, 40 * HOUR)];
        profile.list.sessions[0].status = "working".into();
        s.push(profile);
        assert_eq!(
            shown(&s, Filter::Recent, "", &[]),
            [
                "== Here ",
                "- Active 3",
                "a",
                "d",
                "c",
                "- Inactive 1",
                "b",
                "== Work ",
                "- Active 1",
                "e"
            ]
        );
    }

    #[test]
    fn search_ignores_case_and_says_when_nothing_matches() {
        assert_eq!(
            shown(&sections(), Filter::All, " SESSION B ", &[]),
            ["# web 1", "b"]
        );
        let mut elsewhere = sections();
        elsewhere[0].list.sessions[2].cwd = "/home/me/code/Quill".into();
        assert_eq!(
            shown(&elsewhere, Filter::All, "quill", &[]),
            ["# Ungrouped 1", "c"],
            "by its folder"
        );
        assert_eq!(
            shown(&sections(), Filter::All, "zzz", &[]),
            ["No session matches \u{201c}zzz\u{201d}"]
        );
    }

    #[test]
    fn a_folded_machine_keeps_its_heading() {
        let mut s = sections();
        let mut other = s[0].clone();
        other.place.machine = Some("m".into());
        other.heading = Some(Heading {
            name: "Mac".into(),
            ..Heading::default()
        });
        other.list.sessions[0].waiting = true;
        s.push(other);
        let rows = |shut: &[&str]| shown(&s, Filter::All, "", shut);
        let (open, folded) = (rows(&[]), rows(&["m/"]));
        assert_eq!(open.len(), 18);
        assert_eq!(folded, open[..10]);
        assert_eq!((&*open[0], &*folded[9]), ("== Here ", "== Mac "));
        let own_folded = rows(&["/"]);
        assert_eq!(own_folded[0], "== Here ");
        assert_eq!(own_folded[1..], open[9..]);
        s[1].left_out = true;
        assert_eq!(shown(&s, Filter::All, "", &["/"]), open[1..9], "alone");
        s[1].left_out = false;
        assert_eq!(shown(&s, Filter::All, "zzz", &[]).len(), 1);
    }

    #[test]
    fn collapsed_groups_keep_their_header_and_say_that_one_asks() {
        let mut s = sections();
        s[0].list.groups[0].collapsed = true;
        s[0].list.sessions[1].waiting = true;
        assert_eq!(
            shown(&s, Filter::All, "", &["//"]),
            ["# web 2", "# api 1", "a", "# empty 0", "# Ungrouped 1"]
        );
        let none = HashSet::new();
        let view = ListView {
            filter: Filter::All,
            query: "",
            collapsed: &none,
            current: None,
            seen: None,
            now_ms: NOW,
            own_name: "Here",
        };
        let Item::Group(web) = &items(&s, &view)[0] else {
            panic!("a header first")
        };
        assert!(web.asks && web.collapsed);
    }

    #[test]
    fn a_list_without_groups_has_no_headers() {
        let mut s = sections();
        s[0].list.groups.clear();
        assert_eq!(shown(&s, Filter::All, "", &["//"]), ["a", "b", "c", "d"]);
    }

    #[test]
    fn other_machines_come_under_their_heading() {
        let mut s = sections();
        s.push(Section {
            place: Place {
                machine: Some("m1".into()),
                profile: None,
            },
            heading: Some(Heading {
                name: "Studio Mac".into(),
                note: "Connected".into(),
                ..Heading::default()
            }),
            list: SessionList {
                limits: None,
                groups: vec![],
                sessions: vec![session("far", None, true, 0)],
            },
            left_out: false,
        });
        let all = shown(&s, Filter::All, "", &[]);
        assert_eq!(all[all.len() - 2..], ["== Studio Mac Connected", "far"]);
        assert!(
            !shown(&s, Filter::All, "session b", &[])
                .iter()
                .any(|r| r.contains("Studio"))
        );
    }

    #[test]
    fn states_put_a_question_before_everything() {
        let mut s = session("a", None, true, 0);
        s.status = "working".into();
        assert_eq!(row_state(&s), RowState::Working);
        s.waiting = true;
        assert_eq!(row_state(&s), RowState::Asks);
        s.waiting = false;
        s.status = "needs-attention".into();
        assert_eq!(row_state(&s), RowState::Unseen);
        s.status = "suspended".into();
        s.live = false;
        assert_eq!(row_state(&s), RowState::Asleep);
        s.status = "exited".into();
        assert_eq!(row_state(&s), RowState::Exited);
    }

    #[test]
    fn the_session_in_front_is_not_unseen() {
        let mut s = sections();
        s[0].list.sessions[0].status = "needs-attention".into();
        let at = SessionRef {
            place: Place::default(),
            id: "a".into(),
        };
        let none = HashSet::new();
        for (seen, want) in [(None, RowState::Unseen), (Some(&at), RowState::Idle)] {
            let view = ListView {
                filter: Filter::Active,
                query: "session a",
                collapsed: &none,
                current: Some(&at),
                seen,
                now_ms: NOW,
                own_name: "Here",
            };
            let Item::Session(row) = &items(&s, &view)[1] else {
                panic!("a session row")
            };
            assert_eq!(row.state, want);
        }
    }

    #[test]
    fn ages_are_short() {
        let age = |ms| age_text(Some(NOW - ms), NOW);
        assert_eq!(age(59_000), "now");
        assert_eq!(age(5 * 60_000), "5m");
        assert_eq!(age(23 * HOUR), "23h");
        assert_eq!(age(3 * 24 * HOUR), "3d");
        assert_eq!(age(45 * 24 * HOUR), "6w");
        assert_eq!(age_text(None, NOW), "");
        assert_eq!(
            age_text(Some(NOW + 5_000), NOW),
            "now",
            "a clock ahead of ours"
        );
    }

    #[test]
    fn groups_get_different_colours_until_they_run_out() {
        let groups: Vec<Group> = (0..10).map(|i| group(&format!("g{i}"))).collect();
        let colors = tile_colors(&groups);
        let first: HashSet<usize> = tile_colors(&groups[..8]).into_values().collect();
        assert_eq!(first.len(), TILE_COLORS);
        assert_eq!(colors.len(), 10);
        let mut reordered = groups.clone();
        reordered.reverse();
        assert_eq!(tile_colors(&reordered), colors);
    }

    #[test]
    fn those_that_need_you_are_counted_and_listed_questions_first() {
        let mut s = sections();
        let words = |s: &[Section]| needs_you(&attention(s, None));
        assert_eq!(words(&s), "Nothing needs you");
        s[0].list.sessions[0].status = "needs-attention".into();
        assert_eq!(words(&s), "1 session finished");
        s[0].list.sessions[1].waiting = true;
        assert_eq!(words(&s), "1 session needs you");
        let found = attention(&s, None);
        let ids: Vec<_> = found.iter().map(|a| (a.at.id.as_str(), a.asks)).collect();
        let sessions = &s[0].list.sessions;
        assert_eq!(ids, [(&*sessions[1].id, true), (&*sessions[0].id, false)]);
        assert_eq!(attention(&s, Some(&found[1].at)), found[..1], "seen");
        s[0].list.sessions[0].waiting = true;
        assert_eq!(words(&s), "2 sessions need you");
    }

    fn list(ids: &[&str]) -> SessionList {
        SessionList {
            limits: None,
            groups: Vec::new(),
            sessions: ids.iter().map(|id| session(id, None, true, 0)).collect(),
        }
    }

    fn outline(sections: &[Section]) -> Vec<String> {
        let line = |s: &Section| {
            let heading = s.heading.as_ref().map_or("-", |h| &h.name);
            let ids: Vec<_> = s.list.sessions.iter().map(|s| s.id.as_str()).collect();
            format!("{heading}: {}", ids.join(" "))
        };
        sections.iter().map(line).collect()
    }

    #[test]
    fn machines_and_profiles_keep_their_order_as_lists_arrive() {
        let machine = |id: &str, name: &str| Machine {
            id: id.into(),
            name: name.into(),
            ..Machine::default()
        };
        let work = |ids| (Some("w".to_owned()), "Work".to_owned(), list(ids));
        let default = |ids| (None, String::new(), list(ids));
        let (one, two) = ("m1".to_owned(), "m2".to_owned());
        let mut s = vec![Section::default()];
        set_machines(&mut s, &[machine("m1", "Studio"), machine("m2", "Attic")]);
        set_lists(&mut s, Some(&two), vec![default(&["d"])]);
        set_lists(&mut s, Some(&one), vec![default(&["b"]), work(&["c"])]);
        set_lists(&mut s, None, vec![default(&["a"]), work(&["w"])]);
        assert_eq!(
            outline(&s),
            [
                "-: a",
                "Work: w",
                "Studio: b",
                "Studio \u{b7} Work: c",
                "Attic: d"
            ]
        );

        // Read again: replaced, not added, and a renamed machine keeps its sessions.
        set_lists(&mut s, Some(&one), vec![default(&["b2"])]);
        set_machines(&mut s, &[machine("m1", "Mac")]);
        assert_eq!(outline(&s), ["-: a", "Work: w", "Mac: b2"]);
        set_lists(&mut s, Some(&two), vec![default(&["late"])]);
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn a_row_tells_about_the_limit_only_while_that_stops_it() {
        let words = |continues, resets_at| {
            let stop = LimitStop {
                resets_at,
                continues,
            };
            stop.words(1_800_000_000_000)
        };
        let later = 1_800_000_060_000;
        assert!(words(true, later).starts_with("continues ") && words(true, later).contains(':'));
        assert!(words(false, later).starts_with("limit until "));
        assert_eq!(words(true, 5), "continues soon");
        assert_eq!(words(false, 5), "limit has reset");

        let row = |waiting, status: &str| {
            let s = Session {
                id: "a".into(),
                live: true,
                waiting,
                status: status.into(),
                limit_stop: Some(LimitStop::default()),
                ..Session::default()
            };
            let section = Section {
                list: SessionList {
                    sessions: vec![s],
                    ..SessionList::default()
                },
                ..Section::default()
            };
            let view = ListView {
                filter: Filter::All,
                query: "",
                collapsed: &HashSet::new(),
                current: None,
                seen: None,
                now_ms: 0,
                own_name: "",
            };
            let all = items(&[section], &view);
            all.into_iter().find_map(|i| match i {
                Item::Session(s) => Some(s.stopped.is_some()),
                _ => None,
            })
        };
        assert_eq!(row(false, "needs-attention"), Some(true));
        assert_eq!(row(false, "working"), Some(false));
        assert_eq!(row(true, "idle"), Some(false));
    }
}
