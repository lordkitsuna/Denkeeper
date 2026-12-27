//! [`Ical`]: the little iCalendar (RFC 5545) the calendar feed needs, laid
//! out as upstream's Ical.Net serializer writes it: CRLF lines folded at
//! 75 octets, text values escaped.

use std::fmt::Write;

use chrono::{DateTime, NaiveDate, Utc};

/// A calendar being written.
pub(crate) struct Ical {
    out: String,
}

/// When an event is: a moment, or a whole day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum When {
    At(DateTime<Utc>),
    Day(NaiveDate),
}

/// One `VEVENT`.
pub(crate) struct Event<'a> {
    pub uid: &'a str,
    /// `STATUS`: confirmed or tentative; none written for `None` (Lidarr).
    pub confirmed: Option<bool>,
    pub description: Option<&'a str>,
    pub category: Option<&'a str>,
    pub start: When,
    pub end: Option<When>,
    pub summary: &'a str,
    pub stamp: DateTime<Utc>,
}

/// RFC 5545's TEXT escaping.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            ';' => escaped.push_str("\\;"),
            ',' => escaped.push_str("\\,"),
            '\n' => escaped.push_str("\\n"),
            '\r' => {}
            other => escaped.push(other),
        }
    }
    escaped
}

fn moment(when: DateTime<Utc>) -> String {
    when.format("%Y%m%dT%H%M%SZ").to_string()
}

impl Ical {
    /// A calendar with Sonarr's product id and the name.
    pub(crate) fn new(name: &str) -> Self {
        Self::with_product("-//sonarr.tv//Sonarr//EN", name)
    }

    /// A calendar with this product id (Radarr's is
    /// `-//radarr.video//Radarr//EN`) and name.
    pub(crate) fn with_product(product: &str, name: &str) -> Self {
        let mut calendar = Self { out: String::new() };
        calendar.line("BEGIN:VCALENDAR");
        calendar.line(&format!("PRODID:{product}"));
        calendar.line("VERSION:2.0");
        calendar.line(&format!("NAME:{}", escape(name)));
        calendar.line(&format!("X-WR-CALNAME:{}", escape(name)));
        calendar
    }

    /// A content line, folded at 75 octets without splitting a character.
    fn line(&mut self, line: &str) {
        let mut width = 0;
        for character in line.chars() {
            let size = character.len_utf8();
            if width + size > 75 {
                self.out.push_str("\r\n ");
                width = 1;
            }
            self.out.push(character);
            width += size;
        }
        self.out.push_str("\r\n");
    }

    pub(crate) fn event(&mut self, event: &Event<'_>) {
        self.line("BEGIN:VEVENT");
        if let Some(category) = event.category.filter(|category| !category.is_empty()) {
            self.line(&format!("CATEGORIES:{}", escape(category)));
        }
        if let Some(description) = event.description.filter(|text| !text.is_empty()) {
            self.line(&format!("DESCRIPTION:{}", escape(description)));
        }
        match event.end {
            Some(When::At(at)) => self.line(&format!("DTEND:{}", moment(at))),
            Some(When::Day(day)) => {
                self.line(&format!("DTEND;VALUE=DATE:{}", day.format("%Y%m%d")))
            }
            None => {}
        }
        self.line(&format!("DTSTAMP:{}", moment(event.stamp)));
        let mut start = String::new();
        match event.start {
            When::At(at) => {
                let _ = write!(start, "DTSTART:{}", moment(at));
            }
            When::Day(day) => {
                let _ = write!(start, "DTSTART;VALUE=DATE:{}", day.format("%Y%m%d"));
            }
        }
        self.line(&start);
        self.line("SEQUENCE:0");
        match event.confirmed {
            Some(true) => self.line("STATUS:CONFIRMED"),
            Some(false) => self.line("STATUS:TENTATIVE"),
            None => {}
        }
        self.line(&format!("SUMMARY:{}", escape(event.summary)));
        self.line(&format!("UID:{}", escape(event.uid)));
        self.line("END:VEVENT");
    }

    pub(crate) fn finish(mut self) -> String {
        self.line("END:VCALENDAR");
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_escaped_folded_crlf_lines() {
        let stamp = "2026-12-15T10:00:00Z".parse().unwrap();
        let mut calendar = Ical::new("Sonarr TV Schedule");
        calendar.event(&Event {
            uid: "NzbDrone_episode_7",
            confirmed: Some(false),
            description: Some("One; two, three\nfour"),
            category: Some("Net"),
            start: When::At(stamp),
            end: Some(When::At("2026-12-15T10:30:00Z".parse().unwrap())),
            summary: "Show - 1x02 - Title",
            stamp,
        });
        calendar.event(&Event {
            uid: "NzbDrone_episode_8",
            confirmed: Some(true),
            description: Some(&"é".repeat(60)),
            category: None,
            start: When::Day(NaiveDate::from_ymd_opt(2026, 12, 16).unwrap()),
            end: Some(When::Day(NaiveDate::from_ymd_opt(2026, 12, 16).unwrap())),
            summary: "Show - Daily",
            stamp,
        });
        let text = calendar.finish();
        assert!(text.starts_with("BEGIN:VCALENDAR\r\nPRODID:-//sonarr.tv//Sonarr//EN\r\nVERSION:2.0\r\nNAME:Sonarr TV Schedule\r\n"), "the calendar opens with Sonarr's product and name: {text}");
        assert!(
            text.contains("DESCRIPTION:One\\; two\\, three\\nfour\r\n"),
            "{text}"
        );
        assert!(text.contains("DTSTART:20261215T100000Z\r\n"), "{text}");
        assert!(text.contains("DTEND:20261215T103000Z\r\n"), "{text}");
        assert!(
            text.contains("STATUS:TENTATIVE\r\n") && text.contains("STATUS:CONFIRMED\r\n"),
            "the events carry both statuses, tentative and confirmed: {text}"
        );
        assert!(text.contains("DTSTART;VALUE=DATE:20261216\r\n"), "{text}");
        assert!(text.contains("DTEND;VALUE=DATE:20261216\r\n"), "{text}");
        let radarr = Ical::with_product("-//radarr.video//Radarr//EN", "Radarr Movies Calendar");
        assert!(radarr.finish().starts_with(
            "BEGIN:VCALENDAR\r\nPRODID:-//radarr.video//Radarr//EN\r\nVERSION:2.0\r\nNAME:Radarr Movies Calendar\r\n"
        ), "a calendar with Radarr's product names it in its header");
        assert!(
            text.ends_with("END:VCALENDAR\r\n"),
            "the calendar ends with its closing line: {text}"
        );
        for line in text.split("\r\n") {
            assert!(line.len() <= 75, "{line}");
        }
        let unfolded = text.replace("\r\n ", "");
        assert!(
            unfolded.contains(&format!("DESCRIPTION:{}", "é".repeat(60))),
            "a long line folds and unfolds back whole: {unfolded}"
        );
    }
}
