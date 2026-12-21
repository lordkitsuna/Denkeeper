//! Lidarr's fuzzy string scores (D177): `LevenshteinDistance`,
//! `FuzzyMatch` and `FuzzyContains` (the Bitap search from Google's
//! diff-match-patch, Apache-2.0, Copyright 2018 The diff-match-patch
//! Authors, as Lidarr's `FuzzyContains.cs` incorporates it). Lengths and
//! characters are .NET's UTF-16 code units, so scores match upstream's.
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use std::collections::HashMap;

/// Upstream's `LevenshteinDistance` with its costs (1, 1, 1 by default).
#[must_use]
pub fn levenshtein_distance(text: &str, other: &str) -> usize {
    weighted_distance(&utf16(text), &utf16(other), 1, 1, 1)
}

/// Upstream's `LevenshteinDistanceClean`: lowercase, dots dropped,
/// deleting and substituting cost 3.
#[must_use]
pub fn levenshtein_distance_clean(expected: &str, other: &str) -> usize {
    let clean = |text: &str| utf16(&text.to_lowercase().replace('.', ""));
    weighted_distance(&clean(expected), &clean(other), 1, 3, 3)
}

/// Upstream's single-row distance; its `top` and `left` names are kept.
fn weighted_distance(
    text: &[u16],
    other: &[u16],
    cost_insert: usize,
    cost_delete: usize,
    cost_substitute: usize,
) -> usize {
    if text == other {
        return 0;
    }
    if text.is_empty() {
        return other.len() * cost_insert;
    }
    if other.is_empty() {
        return text.len() * cost_delete;
    }
    let mut matrix: Vec<usize> = (0..=other.len()).map(|i| i * cost_insert).collect();
    for &unit in text {
        let mut top_left = matrix[0];
        matrix[0] += cost_delete;
        for (j, &other_unit) in other.iter().enumerate() {
            let top = matrix[j];
            let left = matrix[j + 1];
            let sum_insert = top + cost_insert;
            let sum_delete = left + cost_delete;
            let sum_substitute = top_left
                + if unit == other_unit {
                    0
                } else {
                    cost_substitute
                };
            top_left = matrix[j + 1];
            matrix[j + 1] = sum_insert.min(sum_delete).min(sum_substitute);
        }
    }
    matrix[other.len()]
}

/// Upstream's `LevenshteinCoefficient`: 1 less the distance over the
/// longer length (NaN for two empty strings, as upstream).
#[must_use]
pub fn levenshtein_coefficient(a: &str, b: &str) -> f64 {
    coefficient(&utf16(a), &utf16(b))
}

#[allow(clippy::cast_precision_loss)] // Lengths of titles.
fn coefficient(a: &[u16], b: &[u16]) -> f64 {
    1.0 - weighted_distance(a, b, 1, 1, 1) as f64 / a.len().max(b.len()) as f64
}

/// Upstream's `FuzzyMatch`: 0 for a blank side; with spaces on both
/// sides, the better of the word-by-word score (words matched across,
/// weighed down by how far they moved) and the whole strings'
/// coefficient; otherwise the coefficient.
#[must_use]
#[allow(clippy::cast_precision_loss)] // Word counts.
pub fn fuzzy_match(a: &str, b: &str) -> f64 {
    if a.trim().is_empty() || b.trim().is_empty() {
        return 0.0;
    }
    if a.contains(' ') && b.contains(' ') {
        let parts_a: Vec<Vec<u16>> = a.split(' ').map(utf16).collect();
        let parts_b: Vec<Vec<u16>> = b.split(' ').map(utf16).collect();
        let coefficient_of_words = (match_components(&parts_a, &parts_b)
            + match_components(&parts_b, &parts_a))
            / (parts_a.len() + parts_b.len()) as f64;
        coefficient_of_words.max(levenshtein_coefficient(a, b))
    } else {
        levenshtein_coefficient(a, b)
    }
}

/// Upstream's `FuzzyMatchComponents`.
#[allow(clippy::cast_precision_loss)] // Word counts.
fn match_components(a: &[Vec<u16>], b: &[Vec<u16>]) -> f64 {
    let weight_denominator = a.len().max(b.len()) as f64;
    let mut sum = 0.0;
    for (i, word) in a.iter().enumerate() {
        let mut high = 0.0;
        let mut index_distance = 0;
        for (x, other) in b.iter().enumerate() {
            let coef = coefficient(word, other);
            // NaN (two empty words) never beats `high`, as upstream.
            if coef > high {
                high = coef;
                index_distance = i.abs_diff(x);
            }
        }
        sum += (1.0 - index_distance as f64 / weight_denominator) * high;
    }
    sum
}

/// Upstream's `FuzzyFind`: where `pattern` best fits in `text` (a UTF-16
/// index) with at least `threshold` accuracy, or -1.
#[must_use]
pub fn fuzzy_find(text: &str, pattern: &str, threshold: f64) -> i64 {
    find(&utf16(text), &utf16(pattern), threshold).0
}

/// Upstream's `FuzzyContains`: how well `pattern` fits somewhere in
/// `text` (1 when it is there as is; the 0.25 floor when nothing fits).
#[must_use]
pub fn fuzzy_contains(text: &str, pattern: &str) -> f64 {
    find(&utf16(text), &utf16(pattern), 0.25).1
}

/// Upstream's `match`: an exact find, else Bitap.
fn find(text: &[u16], pattern: &[u16], threshold: f64) -> (i64, f64) {
    if text.is_empty() || pattern.is_empty() {
        return (-1, 0.0);
    }
    if pattern.len() <= text.len()
        && let Some(at) = text
            .windows(pattern.len())
            .position(|window| window == pattern)
    {
        return (i64::try_from(at).unwrap_or(i64::MAX), 1.0);
    }
    bitap(text, pattern, threshold)
}

/// Upstream's `match_bitap`. Its `BigInteger`s are kept to the pattern's
/// width: every step shifts left or combines bits in place, so bits above
/// the pattern's never reach the one tested.
fn bitap(text: &[u16], pattern: &[u16], threshold: f64) -> (i64, f64) {
    let width = pattern.len();
    // Upstream's `alphabet`: each unit's positions in the pattern.
    let mut alphabet: HashMap<u16, Bits> = HashMap::new();
    for (i, &unit) in pattern.iter().enumerate() {
        alphabet
            .entry(unit)
            .or_insert_with(|| Bits::zero(width))
            .set(width - i - 1);
    }
    let none = Bits::zero(width);
    let mut score_threshold = threshold;
    let mut best_location: i64 = -1;
    let mut last_rd: Vec<Bits> = Vec::new();
    for d in 0..width {
        let finish = text.len() + width;
        let mut rd = vec![Bits::zero(width); finish + 2];
        rd[finish + 1] = Bits::low_ones(width, d);
        for j in (1..=finish).rev() {
            let char_match = text
                .get(j - 1)
                .and_then(|unit| alphabet.get(unit))
                .unwrap_or(&none);
            let mut next = rd[j + 1].shifted_or_one().and(char_match);
            if d > 0 {
                next = next
                    .or(&last_rd[j + 1].or(&last_rd[j]).shifted_or_one())
                    .or(&last_rd[j + 1]);
            }
            if next.test(width - 1) {
                let score = bitap_score(d, width);
                if score >= score_threshold {
                    score_threshold = score;
                    best_location = i64::try_from(j - 1).unwrap_or(i64::MAX);
                }
            }
            rd[j] = next;
        }
        if bitap_score(d + 1, width) < score_threshold {
            break;
        }
        last_rd = rd;
    }
    (best_location, score_threshold)
}

#[allow(clippy::cast_precision_loss)] // Pattern lengths.
fn bitap_score(errors: usize, pattern_length: usize) -> f64 {
    1.0 - errors as f64 / pattern_length as f64
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A fixed-width bit set, the low bits of upstream's `BigInteger`s.
#[derive(Debug, Clone)]
struct Bits(Vec<u64>);

impl Bits {
    fn zero(width: usize) -> Self {
        Self(vec![0; width.div_ceil(64).max(1)])
    }

    /// `(1 << count) - 1`.
    fn low_ones(width: usize, count: usize) -> Self {
        let mut bits = Self::zero(width);
        for bit in 0..count {
            bits.set(bit);
        }
        bits
    }

    fn set(&mut self, bit: usize) {
        self.0[bit / 64] |= 1 << (bit % 64);
    }

    fn test(&self, bit: usize) -> bool {
        self.0[bit / 64] & (1 << (bit % 64)) != 0
    }

    /// `(self << 1) | 1`.
    fn shifted_or_one(&self) -> Self {
        let mut carry = 1;
        let words = self
            .0
            .iter()
            .map(|word| {
                let shifted = (word << 1) | carry;
                carry = word >> 63;
                shifted
            })
            .collect();
        Self(words)
    }

    fn and(&self, other: &Self) -> Self {
        Self(self.0.iter().zip(&other.0).map(|(a, b)| a & b).collect())
    }

    fn or(&self, other: &Self) -> Self {
        Self(self.0.iter().zip(&other.0).map(|(a, b)| a | b).collect())
    }
}
