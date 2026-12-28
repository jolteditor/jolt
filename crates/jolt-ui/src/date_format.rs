// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/util/text/DateFormatUtil.java.

//! Dates as the UI writes them.

use chrono::{Local, TimeZone as _};

/// `DateFormatUtil`'s times take the narrow no-break space that the locale data puts before the
/// day period ("10:51\u{202F}am").
pub const TIME_FORMAT: &str = "%-I:%M\u{202F}%P";

/// `DateFormatUtil.formatPrettyDateTime`: moments or minutes ago, today or yesterday with the
/// time, else the date and time.
pub fn pretty_date(time: i64, now: &chrono::DateTime<Local>) -> String {
    let Some(date) = Local.timestamp_opt(time, 0).single() else { return String::new() };
    let elapsed = now.timestamp() - time;
    let clock = date.format(TIME_FORMAT).to_string();
    // `DateFormatUtil.doFormatPretty`: up to an hour and a minute ago, the minutes rounded
    // (`Math.rint`) through `date.format.minutes.ago`'s choice: Moments, A minute, N minutes,
    // and from 60, 1 hour.
    if (0..=3600 + 60).contains(&elapsed) {
        let minutes = (elapsed as f64 / 60.).round_ties_even() as i64;
        match minutes {
            0 => "Moments ago".into(),
            1 => "A minute ago".into(),
            2..=59 => format!("{minutes} minutes ago"),
            _ => "1 hour ago".into(),
        }
    } else if date.date_naive() == now.date_naive() {
        format!("Today {clock}")
    } else if Some(date.date_naive()) == now.date_naive().pred_opt() {
        format!("Yesterday {clock}")
    } else {
        format!("{}, {clock}", date.format("%d/%m/%Y"))
    }
}

/// `DateFormatUtil.formatPrettyDate`: today or yesterday, else the date.
pub fn pretty_day(time: i64, now: &chrono::DateTime<Local>) -> String {
    let Some(date) = Local.timestamp_opt(time, 0).single() else { return String::new() };
    if date.date_naive() == now.date_naive() {
        "Today".into()
    } else if Some(date.date_naive()) == now.date_naive().pred_opt() {
        "Yesterday".into()
    } else {
        date.format("%d/%m/%Y").to_string()
    }
}

/// `DateFormatUtil.formatDateTime`: the date and the time.
pub fn date_time(time: i64) -> String {
    let Some(date) = Local.timestamp_opt(time, 0).single() else { return String::new() };
    format!("{}, {}", date.format("%d/%m/%Y"), date.format(TIME_FORMAT))
}

/// `DateFormatUtil.formatDate`.
pub fn date(time: i64) -> String {
    Local.timestamp_opt(time, 0).single().map(|date| date.format("%d/%m/%Y").to_string()).unwrap_or_default()
}

/// `DateFormatUtil.formatTime`: the hour and the minute.
pub fn time(time: i64) -> String {
    Local.timestamp_opt(time, 0).single().map(|date| date.format(TIME_FORMAT).to_string()).unwrap_or_default()
}

/// `DateFormatUtil.formatDate` and `formatTimeWithSeconds` after it.
pub fn date_time_with_seconds(time: i64) -> String {
    let Some(date) = Local.timestamp_opt(time, 0).single() else { return String::new() };
    date.format("%d/%m/%Y %-I:%M:%S\u{202F}%P").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_dates_follow_date_format_util() {
        let now = Local.timestamp_opt(1_800_000_000, 0).unwrap();
        let ago = |seconds: i64| pretty_date(now.timestamp() - seconds, &now);
        assert_eq!(ago(20), "Moments ago");
        assert_eq!(ago(80), "A minute ago");
        assert_eq!(ago(150), "2 minutes ago");
        assert_eq!(ago(3590), "1 hour ago");
        assert_eq!(ago(3650), "1 hour ago");
        assert!(ago(3700).starts_with("Today") || ago(3700).starts_with("Yesterday"));
    }
}
