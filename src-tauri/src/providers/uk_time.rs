// Calendar arithmetic for UTC instants and London local time, without a
// date crate. UK clocks follow one fixed rule: British Summer Time runs from
// 01:00 UTC on the last Sunday of March to 01:00 UTC on the last Sunday of
// October. All instants are unix seconds.

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12; // March = 0
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil date for days since 1970-01-01.
pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

/// Formats an instant as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn iso_utc(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)`, the forms the Octopus API uses.
pub fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let local = days_from_civil(num(0..4)?, num(5..7)?, num(8..10)?) * 86_400
        + num(11..13)? * 3600
        + num(14..16)? * 60
        + num(17..19)?;
    let mut rest = &s[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        rest = frac.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "Z" | "" => 0,
        _ => {
            let sign = match rest.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let hh = rest.get(1..3)?.parse::<i64>().ok()?;
            let mm = rest.get(4..6)?.parse::<i64>().ok()?;
            sign * (hh * 3600 + mm * 60)
        }
    };
    Some(local - offset)
}

/// Day of the month of the last Sunday in a 31-day month.
fn last_sunday(y: i64, m: i64) -> i64 {
    let days = days_from_civil(y, m, 31);
    let weekday = (days + 4).rem_euclid(7); // 1970-01-01 was a Thursday; 0 = Sunday
    31 - weekday
}

/// London's offset from UTC at an instant: 3600 in summer time, else 0.
pub fn london_offset(utc: i64) -> i64 {
    let (y, _, _) = civil_from_days(utc.div_euclid(86_400));
    let start = days_from_civil(y, 3, last_sunday(y, 3)) * 86_400 + 3600;
    let end = days_from_civil(y, 10, last_sunday(y, 10)) * 86_400 + 3600;
    if (start..end).contains(&utc) {
        3600
    } else {
        0
    }
}

/// London's calendar date at an instant.
pub fn london_date(utc: i64) -> (i64, i64, i64) {
    civil_from_days((utc + london_offset(utc)).div_euclid(86_400))
}

/// The instant London's month `y-m` begins. The 1st of a month is never a
/// clock-change day, and April to October start in summer time.
pub fn london_month_start(y: i64, m: i64) -> i64 {
    let summer = (4..=10).contains(&m);
    days_from_civil(y, m, 1) * 86_400 - if summer { 3600 } else { 0 }
}

/// The month before `y-m`.
pub fn prev_month(y: i64, m: i64) -> (i64, i64) {
    if m == 1 {
        (y - 1, 12)
    } else {
        (y, m - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_iso_utc() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_782_605_400), "2026-06-28T00:10:00Z");
        // Leap day.
        assert_eq!(iso_utc(1_709_210_096), "2024-02-29T12:34:56Z");
    }

    #[test]
    fn civil_round_trip() {
        for days in [-1, 0, 59, 10_000, 20_436, 20_800] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn parses_octopus_timestamps() {
        assert_eq!(parse_iso("2024-02-29T12:34:56Z"), Some(1_709_210_096));
        assert_eq!(parse_iso("2026-06-28T01:10:00+01:00"), Some(1_782_605_400));
        assert_eq!(parse_iso("2026-06-28T00:10:00.000Z"), Some(1_782_605_400));
        assert_eq!(parse_iso("2026-06-27T23:10:00-01:00"), Some(1_782_605_400));
        assert_eq!(parse_iso("not a date"), None);
    }

    #[test]
    fn summer_time_edges() {
        // 2026: BST from 29 March 01:00 UTC to 25 October 01:00 UTC.
        let start = parse_iso("2026-03-29T01:00:00Z").unwrap();
        let end = parse_iso("2026-10-25T01:00:00Z").unwrap();
        assert_eq!(london_offset(start - 1), 0);
        assert_eq!(london_offset(start), 3600);
        assert_eq!(london_offset(end - 1), 3600);
        assert_eq!(london_offset(end), 0);
    }

    #[test]
    fn london_dates_and_month_starts() {
        // 23:30 UTC on 30 June is already 1 July in London.
        assert_eq!(london_date(parse_iso("2026-06-30T23:30:00Z").unwrap()), (2026, 7, 1));
        assert_eq!(london_date(parse_iso("2026-12-31T23:30:00Z").unwrap()), (2026, 12, 31));
        assert_eq!(london_month_start(2026, 7), parse_iso("2026-06-30T23:00:00Z").unwrap());
        assert_eq!(london_month_start(2026, 12), parse_iso("2026-12-01T00:00:00Z").unwrap());
        assert_eq!(london_month_start(2026, 4), parse_iso("2026-03-31T23:00:00Z").unwrap());
        assert_eq!(prev_month(2026, 1), (2025, 12));
    }
}
