//! Minimal RFC 3339 helpers (UTC only on output), so the crate does not need
//! a date library: `Transcript::created_at` is an RFC 3339 string and the
//! library sorts on its epoch value.

use std::time::{SystemTime, UNIX_EPOCH};

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: `(year, month, day)`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Formats milliseconds since the Unix epoch as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn format_rfc3339_ms(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let (y, mo, d) = civil_from_days(days);
    let (h, mi, s, milli) = (
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000,
    );
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z")
}

/// Milliseconds since the Unix epoch, now.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The current time as RFC 3339 (UTC).
pub fn now_rfc3339() -> String {
    format_rfc3339_ms(now_ms())
}

fn num(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fraction](Z|±HH:MM)` (a space is accepted
/// instead of `T`) into milliseconds since the Unix epoch.
pub fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 20 || !s.is_ascii() {
        return None;
    }
    let (date, time) = (&s[..10], &s[11..]);
    if !matches!(&s[10..11], "T" | "t" | " ") || &date[4..5] != "-" || &date[7..8] != "-" {
        return None;
    }
    let (y, mo, d) = (num(&date[..4])?, num(&date[5..7])?, num(&date[8..10])?);
    if time.len() < 9 || &time[2..3] != ":" || &time[5..6] != ":" {
        return None;
    }
    let (h, mi, sec) = (num(&time[..2])?, num(&time[3..5])?, num(&time[6..8])?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut rest = &time[8..];
    let mut millis = 0;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let padded = format!("{:0<3}", &frac[..digits.min(3)]);
        millis = num(&padded)?;
        rest = &frac[digits..];
    }
    let offset_min = match rest {
        "Z" | "z" => 0,
        _ if rest.len() == 6 && &rest[3..4] == ":" => {
            let sign = match &rest[..1] {
                "+" => 1,
                "-" => -1,
                _ => return None,
            };
            sign * (num(&rest[1..3])? * 60 + num(&rest[4..6])?)
        }
        _ => return None,
    };
    let days = days_from_civil(y, mo as u32, d as u32);
    let secs = days * 86_400 + h * 3600 + mi * 60 + sec - offset_min * 60;
    Some(secs * 1000 + millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let ms = parse_rfc3339_ms("2026-12-09T14:03:22.123Z").unwrap();
        assert_eq!(format_rfc3339_ms(ms), "2026-12-09T14:03:22.123Z");
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(format_rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
        // Leap day.
        let leap = parse_rfc3339_ms("2024-02-29T12:00:00Z").unwrap();
        assert_eq!(format_rfc3339_ms(leap), "2024-02-29T12:00:00.000Z");
    }

    #[test]
    fn offsets_and_fractions() {
        let utc = parse_rfc3339_ms("2026-12-08T10:00:00Z").unwrap();
        assert_eq!(parse_rfc3339_ms("2026-12-08T11:00:00+01:00"), Some(utc));
        assert_eq!(parse_rfc3339_ms("2026-12-08T09:30:00-00:30"), Some(utc));
        assert_eq!(parse_rfc3339_ms("2026-12-08T10:00:00.5Z"), Some(utc + 500));
        assert_eq!(
            parse_rfc3339_ms("2026-12-08T10:00:00.123456Z"),
            Some(utc + 123)
        );
        assert_eq!(parse_rfc3339_ms("2026-12-08 10:00:00Z"), Some(utc));
    }

    #[test]
    fn rejects_garbage() {
        for bad in [
            "",
            "hier",
            "2026-12-08",
            "2026-13-08T10:00:00Z",
            "2026-12-08T10:00:00",
            "2026-12-08T10:00:00.Z",
            "2026-12-08T25:00:00Z",
            "2026-12-08T10:00:00+0100",
        ] {
            assert_eq!(parse_rfc3339_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn now_is_parseable() {
        assert!(parse_rfc3339_ms(&now_rfc3339()).is_some());
    }
}
