//! Feed dates as upstream's `XElementExtensions.ParseDate` reads them:
//! .NET's lenient `DateTime.TryParse`, times without a zone taken as UTC.

use chrono::DateTime;
use chrono::NaiveDate;
use chrono::NaiveDateTime;
use chrono::Utc;

/// The formats tried after RFC 2822 and RFC 3339, without a zone.
const NAIVE_FORMATS: &[&str] = &[
    "%Y-%m-%d %H:%M:%S",
    "%Y-%m-%dT%H:%M:%S",
    "%Y-%m-%dT%H:%M:%S%.f",
    "%Y/%m/%d %H:%M:%S",
    "%a, %d %b %Y %H:%M:%S",
    "%d %b %Y %H:%M:%S",
];

/// A date in any of the shapes feeds use; `None` when none fits.
pub(crate) fn parse_date(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(date) = DateTime::parse_from_rfc2822(text) {
        return Some(date.with_timezone(&Utc));
    }
    if let Ok(date) = DateTime::parse_from_rfc3339(text) {
        return Some(date.with_timezone(&Utc));
    }
    // Upstream's retry: drop a trailing zone name (`EST`, `GMT`).
    let without_zone = strip_zone_name(text);
    for candidate in [text, without_zone] {
        for format in NAIVE_FORMATS {
            if let Ok(date) = NaiveDateTime::parse_from_str(candidate, format) {
                return Some(date.and_utc());
            }
        }
        if let Ok(date) = NaiveDate::parse_from_str(candidate, "%Y-%m-%d") {
            return date.and_hms_opt(0, 0, 0).map(|date| date.and_utc());
        }
    }
    None
}

/// Upstream's `RemoveTimeZoneRegex` `\s[A-Z]{2,4}$`.
fn strip_zone_name(text: &str) -> &str {
    let Some((head, tail)) = text.rsplit_once(char::is_whitespace) else {
        return text;
    };
    if (2..=4).contains(&tail.len()) && tail.chars().all(|c| c.is_ascii_uppercase()) {
        head
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn feed_dates_parse_to_utc() {
        let expected = Utc.with_ymd_and_hms(2015, 3, 14, 21, 10, 42).single();
        assert_eq!(
            parse_date("Sat, 14 Mar 2015 17:10:42 -0400"),
            expected,
            "rfc 2822"
        );
        assert_eq!(
            parse_date("2015-03-14T17:10:42-04:00"),
            expected,
            "rfc 3339"
        );
        assert_eq!(parse_date("2015-03-14 21:10:42"), expected, "no zone: utc");
        assert_eq!(
            parse_date("Sat, 14 Mar 2015 21:10:42 XYZ"),
            expected,
            "unknown zone name dropped"
        );
        assert_eq!(parse_date("yesterday"), None, "nothing fits");
    }
}
