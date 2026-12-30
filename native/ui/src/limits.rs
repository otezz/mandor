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
            p if p > 90.0 => Level::Nearly,
            p if p > 80.0 => Level::High,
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
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Limits {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
}

impl Window {
    /// Nothing is known to be used since it was reset.
    fn at(self, now_ms: u64) -> Self {
        match self.resets_at {
            Some(at) if at <= now_ms => Self::default(),
            _ => self,
        }
    }

    /// "51%", and how long until it resets.
    pub fn short(&self, now_ms: u64) -> String {
        match self.resets_at.and_then(|at| left_text(at, now_ms)) {
            Some(left) => format!("{:.0}% · {left}", self.percent),
            None => format!("{:.0}%", self.percent),
        }
    }

    /// The same with the time at which it resets.
    pub fn long(&self, now_ms: u64) -> String {
        match self.resets_at {
            Some(at) => format!("{:.0}%, resets {}", self.percent, clock_text(at, now_ms)),
            None => format!("{:.0}%", self.percent),
        }
    }
}

/// Of the same limit, told in two places: what is used only grows until the reset.
fn newer(a: Option<Window>, b: Option<Window>) -> Option<Window> {
    let (Some(x), Some(y)) = (a, b) else {
        return a.or(b);
    };
    let (of_x, of_y) = ((x.resets_at, x.percent), (y.resets_at, y.percent));
    Some(if of_y > of_x { y } else { x })
}

/// What the profiles have in common that use the same claude account.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub places: Vec<Place>,
    pub limits: Limits,
}

impl Account {
    pub fn fullest(&self) -> f64 {
        let all = [self.limits.five_hour, self.limits.seven_day];
        let used = all.into_iter().flatten().map(|w| w.percent);
        used.fold(0.0, f64::max)
    }

    /// No two accounts have a limit that resets at the same moment.
    fn mark(&self) -> Option<u64> {
        let reset = |w: Option<Window>| w?.resets_at;
        reset(self.limits.seven_day).or(reset(self.limits.five_hour))
    }
}

/// The accounts whose limits are known, in the order of the sections. Where nothing was told
/// since a reset, the account isn't known either, so that counts only without a better one.
pub fn accounts(sections: &[Section], now_ms: u64) -> Vec<Account> {
    let mut all: Vec<Account> = Vec::new();
    for section in sections {
        let Some(limits) = section.list.limits else {
            continue;
        };
        let at = |w: Option<Window>| w.map(|w| w.at(now_ms));
        let one = Account {
            places: vec![section.place.clone()],
            limits: Limits {
                five_hour: at(limits.five_hour),
                seven_day: at(limits.seven_day),
            },
        };
        match all.iter_mut().find(|a| a.mark() == one.mark()) {
            Some(same) => {
                same.places.extend(one.places);
                same.limits = Limits {
                    five_hour: newer(same.limits.five_hour, one.limits.five_hour),
                    seven_day: newer(same.limits.seven_day, one.limits.seven_day),
                };
            }
            None => all.push(one),
        }
    }
    all.retain(|a| a.limits != Limits::default());
    if all.iter().any(|a| a.mark().is_some()) {
        all.retain(|a| a.mark().is_some());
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
    fn more_than_80_is_high_and_more_than_90_nearly_all() {
        let all = [0.0, 80.4, 80.5, 81.0, 90.0, 90.6, 100.0].map(Level::of);
        let (fine, high, nearly) = (Level::Fine, Level::High, Level::Nearly);
        assert_eq!(all, [fine, fine, high, high, high, nearly, nearly]);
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
        assert_eq!(all[0].fullest(), 73.0);
    }

    #[test]
    fn after_a_reset_nothing_is_used() {
        let old = Window {
            percent: 97.0,
            resets_at: Some(NOW - 1),
        };
        let known = |others: &[Section]| {
            let stale = section("a", limits(Some(old), window(60.0, 9)));
            let all: Vec<_> = [stale].into_iter().chain(others.to_vec()).collect();
            accounts(&all, NOW)
        };
        let five = |all: &[Account]| all[0].limits.five_hour.unwrap();
        assert_eq!(five(&known(&[])).short(NOW), "0%");
        let fresh = section("b", limits(window(3.0, 5), window(61.0, 9)));
        assert_eq!(five(&known(&[fresh])).short(NOW), "3% · 5h 0m");
    }

    #[test]
    fn what_was_told_long_ago_gives_way() {
        let gone = Some(Window {
            percent: 40.0,
            resets_at: Some(NOW - HOUR),
        });
        let old = section("old", limits(gone, gone));
        assert_eq!(accounts(std::slice::from_ref(&old), NOW).len(), 1);
        let all = accounts(&[old, section("b", limits(window(3.0, 5), None))], NOW);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].limits.five_hour, window(3.0, 5));
    }

    #[test]
    fn a_list_tells_its_limits_or_not() {
        let read = |json: &str| serde_json::from_str::<SessionList>(json).unwrap().limits;
        assert_eq!(read(r#"{"limits": null}"#), None);
        assert_eq!(read("{}"), None);
        let some = read(r#"{"limits": {"fiveHour": {"percent": 51, "resetsAt": 9}}}"#).unwrap();
        assert_eq!(some.five_hour.unwrap().percent, 51.0);
        assert_eq!(some.seven_day, None);
    }
}
