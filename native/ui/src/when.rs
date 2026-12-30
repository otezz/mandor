//! When something was, in words.

use jiff::Timestamp;
use jiff::tz::TimeZone;

/// "14:32" today, "Dec 23, 14:32" before that, with the year when it is another one.
pub fn clock_text(at_ms: u64, now_ms: u64) -> String {
    in_zone(at_ms, now_ms, &zone())
}

#[cfg(not(target_os = "ios"))]
fn zone() -> TimeZone {
    TimeZone::system()
}

/// Apps can't see there which zone the system's files stand for, only ask by name.
#[cfg(target_os = "ios")]
fn zone() -> TimeZone {
    let name = iana_time_zone::get_timezone().ok();
    name.and_then(|name| TimeZone::get(&name).ok())
        .unwrap_or_else(TimeZone::system)
}

fn in_zone(at_ms: u64, now_ms: u64, zone: &TimeZone) -> String {
    let local = |ms: u64| {
        let ms = i64::try_from(ms).ok()?;
        Some(
            Timestamp::from_millisecond(ms)
                .ok()?
                .to_zoned_datetime(zone.clone()),
        )
    };
    let (Some(at), Some(now)) = (local(at_ms), local(now_ms)) else {
        return String::new();
    };
    let format = match () {
        _ if at.date() == now.date() => "%H:%M",
        _ if at.year() == now.year() => "%b %-d, %H:%M",
        _ => "%b %-d %Y, %H:%M",
    };
    at.strftime(format).to_string()
}

/// How long until then, without seconds: "45m", "2h 10m", "1d 3h". `None` when it has been.
pub fn left_text(at_ms: u64, now_ms: u64) -> Option<String> {
    let left = at_ms.checked_sub(now_ms).filter(|left| *left > 0)?;
    let minutes = left.div_ceil(60_000);
    Some(match (minutes / 1440, minutes / 60 % 24) {
        (0, 0) => format!("{minutes}m"),
        (0, h) => format!("{h}h {}m", minutes % 60),
        (d, h) => format!("{d}d {h}h"),
    })
}

/// How long something has gone on: "12s", "3m 5s", "1h 2m".
pub fn span_text(secs: u64) -> String {
    match (secs / 3600, secs / 60 % 60, secs % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_say_the_day_only_when_it_is_another() {
        let zone = TimeZone::fixed(jiff::tz::offset(7));
        let at = |t: &str| t.parse::<Timestamp>().unwrap().as_millisecond() as u64;
        let now = at("2026-12-24T03:00:00Z");
        let text = |t| in_zone(at(t), now, &zone);
        assert_eq!(text("2026-12-23T17:05:00Z"), "00:05", "local midnight");
        assert_eq!(text("2026-12-23T16:59:00Z"), "Dec 23, 23:59");
        assert_eq!(text("2025-12-23T10:00:00Z"), "Dec 23 2025, 17:00");
    }

    #[test]
    fn spans_are_short() {
        assert_eq!([12, 185, 3720].map(span_text), ["12s", "3m 5s", "1h 2m"]);
    }
}
