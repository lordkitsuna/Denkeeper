//! .NET string behaviours the parser depends on: UTF-16 indices, number
//! parsing with Unicode digits, path extensions and diacritic removal.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// First code point of every Unicode decimal-digit run (general category Nd,
/// Unicode 15.1), generated with Python's `unicodedata`; .NET's
/// `char.GetNumericValue` gives these runs' digits.
const DIGIT_ZEROS: &[u32] = &[
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10, 0x104A0, 0x10D30, 0x11066, 0x110F0, 0x11136, 0x111D0, 0x112F0, 0x11450, 0x114D0,
    0x11650, 0x116C0, 0x11730, 0x118E0, 0x11950, 0x11C50, 0x11D50, 0x11DA0, 0x11F50, 0x16A60,
    0x16AC0, 0x16B50, 0x1D7CE, 0x1D7D8, 0x1D7E2, 0x1D7EC, 0x1D7F6, 0x1E140, 0x1E2F0, 0x1E4F0,
    0x1E950, 0x1FBF0,
];

/// The decimal value of a Unicode digit (any script).
fn digit_value(c: char) -> Option<u32> {
    if let Some(value) = c.to_digit(10) {
        return Some(value);
    }
    let code = u32::from(c);
    DIGIT_ZEROS
        .iter()
        .find(|zero| code >= **zero && code < **zero + 10)
        .map(|zero| code - zero)
}

/// Upstream's `ConvertToNumerals` after NFKC: Unicode digits become ASCII.
fn numerals(value: &str) -> String {
    value
        .nfkc()
        .map(|c| match digit_value(c) {
            Some(digit) if !c.is_ascii_digit() => char::from_digit(digit, 10).unwrap_or(c),
            _ => c,
        })
        .collect()
}

const NUMBER_WORDS: [&str; 10] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
];

/// Upstream's `ParseNumber`: digits in any script, or `zero`..`nine`.
pub(crate) fn parse_number(value: &str) -> Option<i32> {
    if let Some(number) = parse_dotnet_int(&numerals(value)) {
        return Some(number);
    }
    let lower = value.to_lowercase();
    NUMBER_WORDS
        .iter()
        .position(|word| *word == lower)
        .and_then(|index| i32::try_from(index).ok())
}

/// Upstream's `ParseDecimal`: invariant culture, digits in any script.
pub(crate) fn parse_decimal(value: &str) -> Option<f64> {
    let normalized = numerals(value);
    let trimmed = normalized.trim();
    let valid = !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'));
    if valid {
        trimmed.parse::<f64>().ok()
    } else {
        None
    }
}

/// .NET `int.TryParse` with default styles: surrounding whitespace and a
/// sign allowed.
pub(crate) fn parse_dotnet_int(value: &str) -> Option<i32> {
    let trimmed = value.trim();
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<i32>().ok()
}

/// The UTF-16 length of `text[..byte_index]` (a .NET string index).
pub(crate) fn utf16_index(text: &str, byte_index: usize) -> usize {
    text[..byte_index.min(text.len())].encode_utf16().count()
}

/// The byte index of UTF-16 position `index` in `text`, moved forward to a
/// char boundary; `None` past the end.
pub(crate) fn byte_index_of_utf16(text: &str, index: usize) -> Option<usize> {
    let mut units = 0;
    for (byte, c) in text.char_indices() {
        if units >= index {
            return Some(byte);
        }
        units += c.len_utf16();
    }
    (units >= index).then_some(text.len())
}

/// .NET `Path.GetExtension`: the last `.` part of the last path segment,
/// with the dot; empty when there is none or the name ends in `.`.
pub(crate) fn path_extension(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match file.rfind('.') {
        Some(index) if index + 1 < file.len() => file[index..].to_owned(),
        _ => String::new(),
    }
}

/// Upstream's `GetPathExtension`: from the last `.` in the whole string.
pub(crate) fn get_path_extension(name: &str) -> String {
    match name.rfind('.') {
        Some(index) if index + 1 < name.len() => name[index..].to_owned(),
        _ => String::new(),
    }
}

/// Letters without their diacritics (`é` -> `e`, `ø` -> `o`), as upstream's
/// `RemoveDiacritics` (the Diacritical.Net package): canonical decomposition
/// with combining marks dropped, plus the letters that don't decompose,
/// then recomposed: what has no marks, as a Hangul syllable, stays whole
/// (Diacritical.Net maps letters and leaves `좀` alone).
pub fn remove_diacritics(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.nfd().filter(|c| !is_combining_mark(*c)) {
        match c {
            'ø' => out.push('o'),
            'Ø' => out.push('O'),
            'æ' => out.push_str("ae"),
            'Æ' => out.push_str("AE"),
            'œ' => out.push_str("oe"),
            'Œ' => out.push_str("OE"),
            'ß' => out.push_str("ss"),
            'đ' | 'ð' => out.push('d'),
            'Đ' | 'Ð' => out.push('D'),
            'ł' => out.push('l'),
            'Ł' => out.push('L'),
            'þ' => out.push_str("th"),
            'Þ' => out.push_str("TH"),
            'ı' => out.push('i'),
            _ => out.push(c),
        }
    }
    out.nfc().collect()
}

/// Radarr's `RemoveAccent`: canonical decomposition with the combining
/// marks dropped and nothing else (`ø` stays, unlike [`remove_diacritics`]).
/// Upstream drops non-spacing marks only; the spacing and enclosing ones
/// this also drops are gone either way in the movie parser's uses (.NET's
/// `\W` removes them from clean titles, slugs keep only `a-z0-9`).
pub fn remove_accent(text: &str) -> String {
    text.nfd().filter(|c| !is_combining_mark(*c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_like_dotnet() {
        assert_eq!(parse_number("０５"), Some(5), "full-width digits");
        assert_eq!(parse_number("٠٧"), Some(7), "Arabic-Indic digits");
        assert_eq!(parse_number("Three"), Some(3));
        assert_eq!(parse_number("x"), None);
        assert_eq!(parse_decimal("12.5"), Some(12.5));
        assert_eq!(parse_dotnet_int(" 12 "), Some(12));
    }

    #[test]
    fn utf16_positions() {
        let text = "a😀b";
        assert_eq!(utf16_index(text, 5), 3, "the emoji is two UTF-16 units");
        assert_eq!(byte_index_of_utf16(text, 3), Some(5));
        assert_eq!(
            byte_index_of_utf16(text, 2),
            Some(5),
            "inside a pair moves forward"
        );
        assert_eq!(byte_index_of_utf16(text, 9), None);
    }

    #[test]
    fn diacritics() {
        assert_eq!(remove_diacritics("café øre straße"), "cafe ore strasse");
        assert_eq!(remove_accent("café øre straße"), "cafe øre straße");
    }
}
