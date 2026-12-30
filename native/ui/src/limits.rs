//! How much of claude's usage limits is used, of each account.

use serde::Deserialize;

use crate::sessions::{Place, Section};
use crate::when::{clock_text, left_text};

/// How far something with an end to it is used up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Fine,
    High,
    Nearly,
}

impl Level {
    /// Of what is shown, which has no decimals.
    pub fn of(percent: f64) -> Self {
        match percent.round() {
            p if p >= 90.0 => Level::Nearly,
            p if p >= 80.0 => Level::High,
            _ => Level::Fine,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Window {
    pub percent: f64,
    /// Epoch ms.
    pub resets_at: Option<u64>,
    /// When claude was told this, in epoch ms. An older Mandor doesn't say.
    pub read_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Limits {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
}

/// Resets this close together are the same one.
const SAME_RESET_MS: u64 = 60_000;

impl Window {
    /// The percentage, unless it was reset since: nobody has looked then.
    pub fn used(&self, now_ms: u64) -> Option<f64> {
        let over = self.resets_at.is_some_and(|at| at <= now_ms);
        (!over).then_some(self.percent)
    }

    pub fn level(&self, now_ms: u64) -> Level {
        Level::of(self.used(now_ms).unwrap_or(0.0))
    }

    /// "51%", or a dash while it isn't known, then what `more` says of the reset.
    fn words(&self, now_ms: u64, more: impl Fn(u64) -> Option<String>) -> String {
        let Some(used) = self.used(now_ms) else {
            return "–".into();
        };
        let more = self.resets_at.and_then(more).unwrap_or_default();
        format!("{used:.0}%{more}")
    }

    pub fn brief(&self, now_ms: u64) -> String {
        self.words(now_ms, |_| None)
    }

    /// "51% · 2h 10m", with how long until it resets.
    pub fn short(&self, now_ms: u64) -> String {
        self.words(now_ms, |at| Some(format!(" · {}", left_text(at, now_ms)?)))
    }

    /// "51%, starts again in 2h 10m".
    pub fn left(&self, now_ms: u64) -> String {
        let left = |at| Some(format!(", starts again in {}", left_text(at, now_ms)?));
        self.words(now_ms, left)
    }

    /// "51%, resets 14:32".
    pub fn long(&self, now_ms: u64) -> String {
        let at = |at| Some(format!(", resets {}", clock_text(at, now_ms)));
        self.words(now_ms, at)
    }
}

/// Of the same limit, told in two places: the one read last. Where that isn't known, what is
/// used only grows until the reset.
fn newer(a: Option<Window>, b: Option<Window>, now_ms: u64) -> Option<Window> {
    let (Some(x), Some(y)) = (a, b) else {
        return a.or(b);
    };
    let grown = |w: Window| {
        let reset = w
            .resets_at
            .map(|at| (at + SAME_RESET_MS / 2) / SAME_RESET_MS);
        w.used(now_ms).map(|used| (reset, used))
    };
    let later = match (x.read_at, y.read_at) {
        (Some(of_x), Some(of_y)) if of_x != of_y => of_y > of_x,
        _ => grown(y) > grown(x),
    };
    let (last, first) = if later { (y, x) } else { (x, y) };
    // One lower is the same: claude rounds up in one place and to the nearest in another.
    let rounded = near(last, first) && first.percent - last.percent == 1.0;
    let percent = if rounded { first.percent } else { last.percent };
    Some(Window { percent, ..last })
}

fn near(a: Window, b: Window) -> bool {
    let resets = a.resets_at.zip(b.resets_at);
    resets.is_some_and(|(a, b)| a.abs_diff(b) < SAME_RESET_MS)
}

impl Limits {
    /// Told of the same account. Two of them hardly have a week that resets at the same moment;
    /// the shorter limit only says so while a week isn't known.
    fn same(&self, other: &Self, now_ms: u64) -> bool {
        let near = |a: Option<Window>, b| a.zip(b).is_some_and(|(a, b)| near(a, b));
        let runs = |w: Option<Window>| {
            w.is_some_and(|w| w.resets_at.is_some() && w.used(now_ms).is_some())
        };
        let week = near(self.seven_day, other.seven_day);
        if runs(self.seven_day) && runs(other.seven_day) {
            return week;
        }
        let timed = |l: &Self| {
            [l.five_hour, l.seven_day]
                .iter()
                .flatten()
                .any(|w| w.resets_at.is_some())
        };
        week || near(self.five_hour, other.five_hour) || !(timed(self) || timed(other))
    }

    /// Whether a limit runs, so that this says something about now.
    fn runs(&self, now_ms: u64) -> bool {
        let all = [self.five_hour, self.seven_day];
        let mut all = all.into_iter().flatten();
        all.any(|w| w.resets_at.is_some_and(|at| at > now_ms))
    }
}

/// What the profiles have in common that use the same claude account.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub places: Vec<Place>,
    pub limits: Limits,
}

impl Account {
    pub fn fullest(&self, now_ms: u64) -> f64 {
        let all = [self.limits.five_hour, self.limits.seven_day];
        let used = all.into_iter().flatten().filter_map(|w| w.used(now_ms));
        used.fold(0.0, f64::max)
    }
}

/// The accounts whose limits were ever told, in the order of the sections.
pub fn accounts(sections: &[Section], now_ms: u64) -> Vec<Account> {
    let mut all: Vec<Account> = Vec::new();
    for section in sections {
        let limits = section.list.limits;
        let Some(limits) = limits.filter(|l| *l != Limits::default()) else {
            continue;
        };
        let place = section.place.clone();
        match all.iter_mut().find(|a| a.limits.same(&limits, now_ms)) {
            Some(same) => {
                same.places.push(place);
                let own = same.limits;
                same.limits = Limits {
                    five_hour: newer(own.five_hour, limits.five_hour, now_ms),
                    seven_day: newer(own.seven_day, limits.seven_day, now_ms),
                };
            }
            None => all.push(Account {
                places: vec![place],
                limits,
            }),
        }
    }
    all
}

/// Those to list. Where nothing was told since a reset, it isn't known either which account that
/// is, so it counts only without a better one.
pub fn known_accounts(sections: &[Section], now_ms: u64) -> Vec<Account> {
    let mut all = accounts(sections, now_ms);
    if all.iter().any(|a| a.limits.runs(now_ms)) {
        all.retain(|a| a.limits.runs(now_ms));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::SessionList;

    const NOW: u64 = 1_800_000_000_000;
    const HOUR: u64 = 3_600_000;

    fn window(percent: f64, hours: u64) -> Option<Window> {
        Some(Window {
            percent,
            resets_at: Some(NOW + hours * HOUR),
            read_at: None,
        })
    }

    fn read(minutes_ago: u64, window: Option<Window>) -> Option<Window> {
        Some(Window {
            read_at: Some(NOW - minutes_ago * 60_000),
            ..window?
        })
    }

    fn section(profile: &str, limits: Option<Limits>) -> Section {
        Section {
            place: Place {
                machine: None,
                profile: Some(profile.into()),
            },
            list: SessionList {
                limits,
                ..SessionList::default()
            },
            ..Section::default()
        }
    }

    fn limits(five: Option<Window>, week: Option<Window>) -> Option<Limits> {
        Some(Limits {
            five_hour: five,
            seven_day: week,
        })
    }

    #[test]
    fn from_80_it_is_high_and_from_90_nearly_all() {
        let all = [0.0, 79.4, 79.5, 80.0, 89.4, 90.0, 100.0].map(Level::of);
        let (fine, high, nearly) = (Level::Fine, Level::High, Level::Nearly);
        assert_eq!(all, [fine, fine, high, high, high, nearly, nearly]);
    }

    #[test]
    fn a_limit_says_when_it_starts_again() {
        let words = |left: Option<u64>| {
            let w = Window {
                percent: 42.4,
                resets_at: left.map(|secs| NOW + secs * 1000),
                read_at: None,
            };
            (w.brief(NOW), w.short(NOW), w.left(NOW))
        };
        let all = |a: &str, b: &str, c: &str| (a.into(), b.into(), c.into());
        assert_eq!(words(None), all("42%", "42%", "42%"));
        assert_eq!(words(Some(0)), all("–", "–", "–"));
        let soon = all("42%", "42% · 2h 10m", "42%, starts again in 2h 10m");
        assert_eq!(words(Some(7800)), soon);
        let long = window(42.4, 1).unwrap().long(NOW);
        assert!(long.starts_with("42%, resets "));
        assert_eq!(window(97.0, 0).unwrap().long(NOW), "–");
        assert_eq!(window(97.0, 0).unwrap().level(NOW), Level::Fine);
    }

    #[test]
    fn the_newest_reading_counts_and_without_a_time_the_highest() {
        let (low, high) = (window(7.0, 2), window(9.0, 2));
        let either = |a, b| {
            let one = newer(a, b, NOW);
            assert_eq!(one, newer(b, a, NOW));
            one
        };
        assert_eq!(either(read(1, low), read(5, high)), read(1, low));
        assert_eq!(either(read(5, low), read(1, high)), read(1, high));
        assert_eq!(either(read(1, low), high), high, "an older Mandor's");
        assert_eq!(either(low, high), high);
        assert_eq!(either(low, None), low);
        assert_eq!(either(window(97.0, 0), low), low, "over");
        let rounded = either(read(1, window(8.0, 2)), read(5, high));
        assert_eq!(rounded, read(1, high), "8.1 in two places");
    }

    #[test]
    fn profiles_of_one_account_count_once_with_the_newest_numbers() {
        let all = accounts(
            &[
                section("a", limits(window(48.0, 2), window(73.0, 40))),
                section("unknown", None),
                section("b", limits(window(51.0, 2), window(72.0, 40))),
                section("other", limits(window(5.0, 3), window(8.0, 90))),
            ],
            NOW,
        );
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].places.len(), 2);
        assert_eq!(
            all[0].limits,
            limits(window(51.0, 2), window(73.0, 40)).unwrap()
        );
        assert_eq!(all[0].fullest(NOW), 73.0);
    }

    #[test]
    fn resets_a_moment_apart_are_of_one_account() {
        let mut other = window(74.0, 40);
        other.as_mut().unwrap().resets_at = Some(NOW + 40 * HOUR - 1000);
        let a = section("a", limits(window(48.0, 2), window(73.0, 40)));
        let all = accounts(&[a.clone(), section("b", limits(None, other))], NOW);
        assert_eq!((all.len(), all[0].limits.seven_day), (1, other));
        let b = section("b", limits(window(48.0, 2), window(73.0, 41)));
        assert_eq!(accounts(&[a.clone(), b], NOW).len(), 2, "another week");
        let b = section("b", limits(window(49.0, 2), window(73.0, 0)));
        let all = accounts(&[a, b], NOW);
        assert_eq!((all.len(), all[0].limits.seven_day), (1, window(73.0, 40)));
    }

    #[test]
    fn after_a_reset_nothing_is_known() {
        let known = |others: &[Section]| {
            let stale = section("a", limits(window(97.0, 0), window(60.0, 9)));
            let all: Vec<_> = [stale].into_iter().chain(others.to_vec()).collect();
            accounts(&all, NOW)
        };
        let five = |all: &[Account]| all[0].limits.five_hour.unwrap();
        assert_eq!(five(&known(&[])).short(NOW), "–");
        assert_eq!(known(&[])[0].fullest(NOW), 60.0);
        let fresh = section("b", limits(window(3.0, 5), window(61.0, 9)));
        assert_eq!(five(&known(&[fresh])).short(NOW), "3% · 5h 0m");
    }

    #[test]
    fn what_was_told_long_ago_gives_way_in_the_list() {
        let old = section("old", limits(window(40.0, 0), window(40.0, 0)));
        assert_eq!(known_accounts(std::slice::from_ref(&old), NOW).len(), 1);
        let both = [old, section("b", limits(window(3.0, 5), None))];
        assert_eq!(accounts(&both, NOW).len(), 2, "its sessions still say so");
        let all = known_accounts(&both, NOW);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].limits.five_hour, window(3.0, 5));
    }

    #[test]
    fn a_list_tells_its_limits_or_not() {
        let read = |json: &str| serde_json::from_str::<SessionList>(json).unwrap().limits;
        assert_eq!(read(r#"{"limits": null}"#), None);
        assert_eq!(read("{}"), None);
        let some = read(r#"{"limits": {"fiveHour": {"percent": 51, "resetsAt": 9, "readAt": 7}}}"#)
            .unwrap();
        assert_eq!(some.five_hour.unwrap().percent, 51.0);
        assert_eq!(some.five_hour.unwrap().read_at, Some(7));
        assert_eq!(some.seven_day, None);
    }
}
