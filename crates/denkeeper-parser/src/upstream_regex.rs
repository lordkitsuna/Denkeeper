//! Upstream's .NET regular expressions on `fancy-regex`, with the two .NET
//! behaviours the parser relies on and `fancy-regex` lacks (D20):
//!
//! - **Capture history.** .NET keeps every capture of a repeated group
//!   (`Group.Captures`); upstream reads them for multi-episode ranges, seasons
//!   and alternate titles. Each repeated group that holds a named group is
//!   wrapped in a hidden group; after a match, that span is split back into
//!   units by matching the repeated part's own pattern from each unit's end,
//!   against the full text so lookarounds see what they saw in the match. When
//!   the units don't tile the span exactly, the last capture alone is reported.
//! - **`IgnorePatternWhitespace`** as .NET applies it: whitespace and `#`
//!   comments outside character classes are dropped; inside them they stay.
//!
//! Also as .NET: duplicate group names are one group, group numbers count
//! unnamed groups first and named groups after (for `$1` in replacements),
//! and a group's value is its last capture.

use std::collections::HashMap;

/// A pattern that didn't compile; a bug in a pattern, as they are fixed text.
#[derive(Debug)]
pub struct PatternError {
    pub pattern: String,
    pub source: Box<fancy_regex::Error>,
}

impl std::fmt::Display for PatternError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "pattern {:?} doesn't compile: {}",
            self.pattern, self.source
        )
    }
}

impl std::error::Error for PatternError {}

/// .NET `RegexOptions` the parser uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Options {
    pub ignore_case: bool,
    pub ignore_pattern_whitespace: bool,
}

impl Options {
    pub const NONE: Self = Self {
        ignore_case: false,
        ignore_pattern_whitespace: false,
    };
    pub const IGNORE_CASE: Self = Self {
        ignore_case: true,
        ignore_pattern_whitespace: false,
    };
}

#[derive(Debug)]
struct NamedGroup {
    internal: String,
    public: String,
    /// The outermost repeated group holding it (or being it), if any.
    top_repeat: Option<usize>,
    /// Unnamed: units number their own groups, so these take the outer
    /// match's last capture only.
    numbered: bool,
}

#[derive(Debug)]
struct RepeatGroup {
    internal: String,
    unit: UpstreamRegex,
    /// Is inside another repeated group (then that one's unit handles it).
    nested: bool,
}

/// A compiled upstream pattern.
#[derive(Debug)]
pub struct UpstreamRegex {
    regex: fancy_regex::Regex,
    groups: Vec<NamedGroup>,
    repeats: Vec<RepeatGroup>,
    /// .NET group number (from 1) to public group name.
    numbers: Vec<String>,
}

/// A capture: byte offsets into the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capture<'t> {
    text: &'t str,
    pub start: usize,
    pub end: usize,
}

impl<'t> Capture<'t> {
    #[must_use]
    pub fn as_str(&self) -> &'t str {
        &self.text[self.start..self.end]
    }
}

/// One match, with every capture of every named group.
#[derive(Debug, Clone)]
pub struct Captures<'t> {
    text: &'t str,
    whole: (usize, usize),
    groups: HashMap<String, Vec<(usize, usize)>>,
    numbers: Vec<String>,
}

impl<'t> Captures<'t> {
    #[must_use]
    pub fn whole(&self) -> Capture<'t> {
        Capture {
            text: self.text,
            start: self.whole.0,
            end: self.whole.1,
        }
    }

    /// Every capture of `name`, in order (.NET `Group.Captures`).
    #[must_use]
    pub fn all(&self, name: &str) -> Vec<Capture<'t>> {
        self.groups.get(name).map_or_else(Vec::new, |list| {
            list.iter()
                .map(|&(start, end)| Capture {
                    text: self.text,
                    start,
                    end,
                })
                .collect()
        })
    }

    /// The last capture of `name` (.NET `Group.Value` when `Success`).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Capture<'t>> {
        self.groups
            .get(name)
            .and_then(|list| list.last())
            .map(|&(start, end)| Capture {
                text: self.text,
                start,
                end,
            })
    }

    /// .NET `Group.Success`.
    #[must_use]
    pub fn success(&self, name: &str) -> bool {
        self.groups.get(name).is_some_and(|list| !list.is_empty())
    }

    /// .NET `Group.Value`: the last capture, or `""`.
    #[must_use]
    pub fn value(&self, name: &str) -> &'t str {
        self.get(name).map_or("", |capture| capture.as_str())
    }

    /// By .NET group number; 0 is the whole match.
    #[must_use]
    pub fn number(&self, number: usize) -> Option<Capture<'t>> {
        if number == 0 {
            return Some(self.whole());
        }
        self.numbers.get(number - 1).and_then(|name| self.get(name))
    }
}

/// One group as the scanner found it in the pattern.
#[derive(Debug, Clone)]
struct ScannedGroup {
    /// Index of `(`.
    open: usize,
    /// Index after `)`.
    close: usize,
    /// Index after the quantifier, `close` without one.
    quantified_end: usize,
    kind: GroupKind,
    parent: Option<usize>,
    repeats: bool,
    holds_capture: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GroupKind {
    /// Name and the char range it occupies, to rename it.
    Named {
        name: String,
        name_start: usize,
        name_end: usize,
    },
    /// A plain `(`, numbered by .NET.
    Numbered,
    Lookaround,
    Other,
}

impl UpstreamRegex {
    /// Compiles an upstream pattern.
    pub fn new(pattern: &str, options: Options) -> Result<Self, PatternError> {
        let chars: Vec<char> = if options.ignore_pattern_whitespace {
            strip_pattern_whitespace(pattern)
        } else {
            pattern.chars().collect()
        };
        let leading_flags = leading_flag_group(&chars);
        let (mut scanned, backrefs) = scan(&chars);
        mark_repeats(&mut scanned);

        let mut groups = Vec::new();
        let mut numbered = Vec::new();
        let mut named_order: Vec<String> = Vec::new();
        let mut repeats = Vec::new();
        let mut repeat_of_group: HashMap<usize, usize> = HashMap::new();
        // Insertions: (char index, ordering key, text). Opens sort before the
        // original char, closes after.
        let mut edits: Vec<(usize, i64, String)> = Vec::new();
        for (index, group) in scanned.iter().enumerate() {
            if group.repeats {
                let repeat_index = repeats.len();
                let internal = format!("zr{repeat_index}");
                let unit_source: String = leading_flags
                    .iter()
                    .chain(chars[group.open..group.close].iter())
                    .collect();
                let unit = Self::new(
                    &unit_source,
                    Options {
                        ignore_pattern_whitespace: false,
                        ..options
                    },
                )?;
                let nested = ancestors(&scanned, index).any(|ancestor| scanned[ancestor].repeats);
                repeats.push(RepeatGroup {
                    internal: internal.clone(),
                    unit,
                    nested,
                });
                repeat_of_group.insert(index, repeat_index);
                // Outer wrappers open first and close last.
                let depth = i64::try_from(ancestors(&scanned, index).count()).unwrap_or(0);
                edits.push((group.open, -1000 + depth, format!("(?<{internal}>")));
                edits.push((group.quantified_end, -500 - depth, ")".to_owned()));
            }
        }
        let mut groups_by_scan: Vec<Option<String>> = vec![None; scanned.len()];
        for (index, group) in scanned.iter().enumerate() {
            // Innermost first, so the last repeated one is the outermost.
            let top_repeat = std::iter::once(index)
                .chain(ancestors(&scanned, index))
                .filter(|candidate| scanned[*candidate].repeats)
                .last()
                .and_then(|outermost| repeat_of_group.get(&outermost).copied());
            match &group.kind {
                GroupKind::Named {
                    name,
                    name_start,
                    name_end,
                } => {
                    let internal = format!("zg{}", groups.len());
                    edits.push((
                        *name_start,
                        0,
                        format!("\u{0}{internal}\u{1}{}", name_end - name_start),
                    ));
                    if !named_order.contains(name) {
                        named_order.push(name.clone());
                    }
                    groups_by_scan[index] = Some(internal.clone());
                    groups.push(NamedGroup {
                        internal,
                        public: name.clone(),
                        top_repeat,
                        numbered: false,
                    });
                }
                GroupKind::Numbered => {
                    let internal = format!("zg{}", groups.len());
                    let public = format!("{}", numbered.len() + 1);
                    numbered.push(public.clone());
                    edits.push((group.open + 1, 0, format!("?<{internal}>")));
                    groups.push(NamedGroup {
                        internal,
                        public,
                        top_repeat,
                        numbered: true,
                    });
                }
                GroupKind::Lookaround | GroupKind::Other => {}
            }
        }
        // A backreference names a group; with duplicate names, the nearest
        // one before it (the one in its own alternative) is meant.
        for backref in &backrefs {
            let target = scanned
                .iter()
                .zip(groups_by_scan.iter())
                .filter_map(|(group, internal)| match (&group.kind, internal) {
                    (GroupKind::Named { name, .. }, Some(internal)) if *name == backref.name => {
                        Some((group.open, internal.clone()))
                    }
                    _ => None,
                })
                .rfind(|(open, _)| *open < backref.name_start);
            if let Some((_, internal)) = target {
                edits.push((
                    backref.name_start,
                    0,
                    format!(
                        "\u{0}{internal}\u{1}{}",
                        backref.name_end - backref.name_start
                    ),
                ));
            }
        }
        let transformed = apply_edits(&chars, &mut edits);
        let mut builder = fancy_regex::RegexBuilder::new(&transformed);
        builder.case_insensitive(options.ignore_case);
        let regex = builder.build().map_err(|source| PatternError {
            pattern: pattern.to_owned(),
            source: Box::new(source),
        })?;
        let mut numbers = numbered;
        numbers.extend(named_order);
        Ok(Self {
            regex,
            groups,
            repeats,
            numbers,
        })
    }

    /// Like [`Self::new`], for upstream's fixed patterns.
    ///
    /// # Panics
    /// When the pattern doesn't compile, a bug the test suite catches.
    #[must_use]
    pub fn fixed(pattern: &str, options: Options) -> Self {
        match Self::new(pattern, options) {
            Ok(regex) => regex,
            Err(error) => panic!("upstream pattern must compile: {error}"),
        }
    }

    #[must_use]
    pub fn is_match(&self, text: &str) -> bool {
        match self.regex.is_match(text) {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(%error, "regex gave up; treated as no match");
                false
            }
        }
    }

    /// The first match from the start (.NET `Match`).
    #[must_use]
    pub fn captures<'t>(&self, text: &'t str) -> Option<Captures<'t>> {
        self.captures_from(text, 0)
    }

    /// Every match, left to right without overlap (.NET `Matches`).
    #[must_use]
    pub fn captures_all<'t>(&self, text: &'t str) -> Vec<Captures<'t>> {
        let mut found = Vec::new();
        let mut position = 0;
        while position <= text.len() {
            let Some(captures) = self.captures_from(text, position) else {
                break;
            };
            let (start, end) = captures.whole;
            position = if end > start {
                end
            } else {
                next_char(text, end)
            };
            found.push(captures);
        }
        found
    }

    fn captures_from<'t>(&self, text: &'t str, position: usize) -> Option<Captures<'t>> {
        let found = match self.regex.captures_from_pos(text, position) {
            Ok(found) => found?,
            Err(error) => {
                tracing::warn!(%error, "regex gave up; treated as no match");
                return None;
            }
        };
        let whole = found.get(0).map(|m| (m.start(), m.end()))?;
        let mut events: Vec<(usize, usize, String)> = Vec::new();
        for group in self
            .groups
            .iter()
            .filter(|group| group.top_repeat.is_none() || group.numbered)
        {
            if let Some(m) = found.name(&group.internal) {
                events.push((m.start(), m.end(), group.public.clone()));
            }
        }
        for (index, repeat) in self
            .repeats
            .iter()
            .enumerate()
            .filter(|(_, repeat)| !repeat.nested)
        {
            let Some(span) = found.name(&repeat.internal) else {
                continue;
            };
            match repeat.unit.split(text, span.start(), span.end()) {
                Some(units) => {
                    for unit in units {
                        for (name, list) in unit.groups {
                            if name.parse::<usize>().is_ok() {
                                continue;
                            }
                            events.extend(
                                list.into_iter()
                                    .map(|(start, end)| (start, end, name.clone())),
                            );
                        }
                    }
                }
                None => {
                    tracing::debug!(pattern = %self.regex.as_str(), "repeated group didn't split; last capture only");
                    for group in self
                        .groups
                        .iter()
                        .filter(|group| group.top_repeat == Some(index) && !group.numbered)
                    {
                        if let Some(m) = found.name(&group.internal) {
                            events.push((m.start(), m.end(), group.public.clone()));
                        }
                    }
                }
            }
        }
        events.sort_by_key(|(start, end, _)| (*start, *end));
        let mut groups: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for (start, end, name) in events {
            groups.entry(name).or_default().push((start, end));
        }
        Some(Captures {
            text,
            whole,
            groups,
            numbers: self.numbers.clone(),
        })
    }

    /// Splits `start..end` into consecutive matches of this (unit) pattern.
    fn split<'t>(&self, text: &'t str, start: usize, end: usize) -> Option<Vec<Captures<'t>>> {
        let mut units = Vec::new();
        let mut position = start;
        while position < end {
            let unit = self.captures_from(text, position)?;
            let (unit_start, unit_end) = unit.whole;
            if unit_start != position || unit_end == position || unit_end > end {
                return None;
            }
            position = unit_end;
            units.push(unit);
        }
        Some(units)
    }

    /// .NET `Regex.Replace`: every match replaced; `$1`, `${name}`, `$0`,
    /// `$&` and `$$` expand as .NET expands them.
    #[must_use]
    pub fn replace_all(&self, text: &str, replacement: &str) -> String {
        self.replace_with(text, |captures| expand(replacement, captures))
    }

    /// .NET `Regex.Replace` with a `MatchEvaluator`.
    pub fn replace_with(
        &self,
        text: &str,
        mut replace: impl FnMut(&Captures<'_>) -> String,
    ) -> String {
        let mut result = String::with_capacity(text.len());
        let mut copied = 0;
        for captures in self.captures_all(text) {
            let (start, end) = captures.whole;
            result.push_str(&text[copied..start]);
            result.push_str(&replace(&captures));
            copied = end;
        }
        result.push_str(&text[copied..]);
        result
    }
}

fn next_char(text: &str, position: usize) -> usize {
    text[position..]
        .chars()
        .next()
        .map_or(position + 1, |c| position + c.len_utf8())
}

/// `$n`, `${name}`, `${n}`, `$0`, `$&`, `$$`; anything else stays literal.
fn expand(replacement: &str, captures: &Captures<'_>) -> String {
    let chars: Vec<char> = replacement.chars().collect();
    let mut out = String::with_capacity(replacement.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' || i + 1 == chars.len() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let next = chars[i + 1];
        if next == '$' {
            out.push('$');
            i += 2;
        } else if next == '&' {
            out.push_str(captures.whole().as_str());
            i += 2;
        } else if next == '{' {
            match chars[i + 2..].iter().position(|c| *c == '}') {
                Some(length) => {
                    let name: String = chars[i + 2..i + 2 + length].iter().collect();
                    out.push_str(&group_text(captures, &name));
                    i += length + 3;
                }
                None => {
                    out.push('$');
                    i += 1;
                }
            }
        } else if next.is_ascii_digit() {
            let digits: String = chars[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            out.push_str(&group_text(captures, &digits));
            i += 1 + digits.chars().count();
        } else {
            out.push('$');
            i += 1;
        }
    }
    out
}

fn group_text(captures: &Captures<'_>, name: &str) -> String {
    match name.parse::<usize>() {
        Ok(number) => captures
            .number(number)
            .map(|c| c.as_str().to_owned())
            .unwrap_or_default(),
        Err(_) => captures.value(name).to_owned(),
    }
}

fn ancestors(scanned: &[ScannedGroup], index: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(scanned[index].parent, |parent| scanned[*parent].parent)
}

/// A leading `(?i)`-style flag group, copied onto unit patterns.
fn leading_flag_group(chars: &[char]) -> Vec<char> {
    if chars.len() > 3
        && chars[0] == '('
        && chars[1] == '?'
        && let Some(close) = chars.iter().position(|c| *c == ')')
        && chars[2..close]
            .iter()
            .all(|c| c.is_ascii_alphabetic() || *c == '-')
    {
        return chars[..=close].to_vec();
    }
    Vec::new()
}

/// A `\k<name>` backreference: where its name sits.
#[derive(Debug, Clone)]
struct Backref {
    name: String,
    name_start: usize,
    name_end: usize,
}

/// Finds every group (its kind and quantifier) and every named backreference.
fn scan(chars: &[char]) -> (Vec<ScannedGroup>, Vec<Backref>) {
    let mut groups: Vec<ScannedGroup> = Vec::new();
    let mut backrefs = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if chars.get(i + 1) == Some(&'k')
                && matches!(chars.get(i + 2), Some('<') | Some('\'')) =>
            {
                let terminator = if chars[i + 2] == '<' { '>' } else { '\'' };
                let name_start = i + 3;
                let name_end = chars[name_start..]
                    .iter()
                    .position(|c| *c == terminator)
                    .map_or(chars.len(), |length| name_start + length);
                backrefs.push(Backref {
                    name: chars[name_start..name_end].iter().collect(),
                    name_start,
                    name_end,
                });
                i = name_end + 1;
            }
            '\\' => i += 2,
            '[' => i = class_end(chars, i),
            '(' => {
                let (kind, skip) = group_kind(chars, i);
                groups.push(ScannedGroup {
                    open: i,
                    close: i,
                    quantified_end: i,
                    kind,
                    parent: stack.last().copied(),
                    repeats: false,
                    holds_capture: false,
                });
                stack.push(groups.len() - 1);
                i += skip;
            }
            ')' => {
                if let Some(index) = stack.pop() {
                    let (end, repeats) = quantifier(chars, i + 1);
                    groups[index].close = i + 1;
                    groups[index].quantified_end = end;
                    groups[index].repeats = repeats;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    (groups, backrefs)
}

/// Keeps `repeats` only on repeated groups that hold a capturing group and
/// aren't inside a lookaround.
fn mark_repeats(groups: &mut [ScannedGroup]) {
    for index in 0..groups.len() {
        if matches!(
            groups[index].kind,
            GroupKind::Named { .. } | GroupKind::Numbered
        ) {
            let mut current = Some(index);
            while let Some(at) = current {
                groups[at].holds_capture = true;
                current = groups[at].parent;
            }
        }
    }
    let in_lookaround: Vec<bool> = (0..groups.len())
        .map(|index| {
            ancestors(groups, index).any(|ancestor| groups[ancestor].kind == GroupKind::Lookaround)
        })
        .collect();
    for (index, group) in groups.iter_mut().enumerate() {
        group.repeats = group.repeats
            && group.holds_capture
            && group.kind != GroupKind::Lookaround
            && !in_lookaround[index];
    }
}

/// The index after a character class starting at `start`.
fn class_end(chars: &[char], start: usize) -> usize {
    let mut j = start + 1;
    if chars.get(j) == Some(&'^') {
        j += 1;
    }
    if chars.get(j) == Some(&']') {
        j += 1;
    }
    while j < chars.len() && chars[j] != ']' {
        j += if chars[j] == '\\' { 2 } else { 1 };
    }
    j + 1
}

/// What a `(` at `at` opens, and how many chars to skip.
fn group_kind(chars: &[char], at: usize) -> (GroupKind, usize) {
    let rest = &chars[at + 1..];
    if rest.first() != Some(&'?') {
        return (GroupKind::Numbered, 1);
    }
    match rest.get(1) {
        Some('<') | Some('\'') if !matches!(rest.get(2), Some('=') | Some('!')) => {
            let terminator = if rest[1] == '<' { '>' } else { '\'' };
            named(chars, at, at + 3, terminator)
        }
        Some('P') if rest.get(2) == Some(&'<') => named(chars, at, at + 4, '>'),
        Some('<') | Some('=') | Some('!') => (GroupKind::Lookaround, 2),
        _ => (GroupKind::Other, 2),
    }
}

fn named(chars: &[char], at: usize, name_start: usize, terminator: char) -> (GroupKind, usize) {
    let name_end = chars[name_start..]
        .iter()
        .position(|c| *c == terminator)
        .map_or(chars.len(), |length| name_start + length);
    let name: String = chars[name_start..name_end].iter().collect();
    (
        GroupKind::Named {
            name,
            name_start,
            name_end,
        },
        name_end + 1 - at,
    )
}

/// The index after a quantifier at `at` (or `at`), and whether it allows
/// more than one repetition.
fn quantifier(chars: &[char], at: usize) -> (usize, bool) {
    let (end, repeats) = match chars.get(at) {
        Some('*') | Some('+') => (at + 1, true),
        Some('?') => (at + 1, false),
        Some('{') => match chars[at..].iter().position(|c| *c == '}') {
            Some(length) => {
                let body: String = chars[at + 1..at + length].iter().collect();
                let mut parts = body.splitn(2, ',');
                let low = parts.next().unwrap_or_default();
                let high = parts.next();
                let valid = !low.is_empty()
                    && low.chars().all(|c| c.is_ascii_digit())
                    && high.is_none_or(|high| high.chars().all(|c| c.is_ascii_digit()));
                if !valid {
                    return (at, false);
                }
                let many = match high {
                    None => low.parse::<u32>().is_ok_and(|n| n > 1),
                    Some("") => true,
                    Some(high) => high.parse::<u32>().is_ok_and(|n| n > 1),
                };
                (at + length + 1, many)
            }
            None => return (at, false),
        },
        _ => return (at, false),
    };
    // Lazy or possessive suffix.
    match chars.get(end) {
        Some('?') | Some('+') => (end + 1, repeats),
        _ => (end, repeats),
    }
}

/// Builds the rewritten pattern. Name edits carry their length after `\u{1}`.
fn apply_edits(chars: &[char], edits: &mut [(usize, i64, String)]) -> String {
    edits.sort_by_key(|(at, order, _)| (*at, *order));
    let mut out = String::with_capacity(chars.len() + edits.len() * 8);
    let mut copied = 0;
    for (at, _, text) in edits.iter() {
        if *at < copied {
            continue;
        }
        out.extend(&chars[copied..*at]);
        if let Some(rest) = text.strip_prefix('\u{0}') {
            // A rename: write the new name and skip the old one.
            let (name, length) = rest.split_once('\u{1}').unwrap_or((rest, "0"));
            out.push_str(name);
            copied = *at + length.parse::<usize>().unwrap_or(0);
        } else {
            out.push_str(text);
            copied = *at;
        }
    }
    out.extend(&chars[copied.min(chars.len())..]);
    out
}

/// .NET `IgnorePatternWhitespace`: drops whitespace and `#` comments outside
/// character classes.
fn strip_pattern_whitespace(pattern: &str) -> Vec<char> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                out.extend(chars[i..(i + 2).min(chars.len())].iter());
                i += 2;
            }
            '[' => {
                let end = class_end(&chars, i).min(chars.len());
                out.extend(chars[i..end].iter());
                i = end;
            }
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            c if c.is_whitespace() => i += 1,
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values<'a>(captures: &Captures<'a>, name: &str) -> Vec<&'a str> {
        captures.all(name).iter().map(Capture::as_str).collect()
    }

    #[test]
    fn repeated_groups_keep_every_capture() {
        let regex = UpstreamRegex::fixed(
            r"S(?<season>\d{2})(?:E(?<episode>\d{2}))+",
            Options::IGNORE_CASE,
        );
        let captures = regex.captures("Show.s01e01E02e03.720p").unwrap();
        assert_eq!(values(&captures, "episode"), vec!["01", "02", "03"]);
        assert_eq!(captures.value("episode"), "03", "value is the last capture");
        assert_eq!(values(&captures, "season"), vec!["01"]);
        assert!(
            !captures.success("missing"),
            "a group the pattern lacks never succeeds"
        );
    }

    #[test]
    fn nested_repeats_and_lookarounds_inside_units() {
        // Seasons repeated, each with repeated episodes; a lookbehind in the unit.
        let regex = UpstreamRegex::fixed(
            r"(?:(?<=\.|^)S(?<season>\d+)(?:E(?<episode>\d+))+\.)+",
            Options::NONE,
        );
        let captures = regex.captures("S01E01E02.S02E05.").unwrap();
        assert_eq!(values(&captures, "season"), vec!["01", "02"]);
        assert_eq!(values(&captures, "episode"), vec!["01", "02", "05"]);
    }

    #[test]
    fn duplicate_names_are_one_group_and_numbers_follow_dotnet() {
        let regex = UpstreamRegex::fixed(r"(?<title>a+)-(x)|(?<title>b+)-(y)", Options::NONE);
        assert_eq!(regex.captures("bb-y").unwrap().value("title"), "bb");
        assert_eq!(regex.captures("aa-x").unwrap().value("title"), "aa");
        // .NET numbers unnamed groups first: $1 is (x), $2 is (y), $3 is title.
        assert_eq!(regex.replace_all("aa-x", "[$1|$3|${title}]"), "[x|aa|aa]");
        assert_eq!(regex.replace_all("q aa-x q", "$$&$0"), "q $&aa-x q");
    }

    #[test]
    fn backreferences_follow_renamed_groups() {
        let regex = UpstreamRegex::fixed(
            r"(?<y>\d{4})(?<sep>[-_]?)(?<m>\d{2})\k<sep>(?<d>\d{2})",
            Options::NONE,
        );
        assert!(
            regex.is_match("2024-05-06"),
            "the back-reference follows the renamed separator group"
        );
        assert!(
            regex.is_match("20240506"),
            "an empty separator matches the empty back-reference"
        );
        assert!(!regex.is_match("2024-05_06"), "separators must match");
    }

    #[test]
    fn ignore_pattern_whitespace_keeps_class_whitespace() {
        let regex = UpstreamRegex::fixed(
            "a [ ] b # a comment\n c",
            Options {
                ignore_case: false,
                ignore_pattern_whitespace: true,
            },
        );
        assert!(
            regex.is_match("a bc"),
            "the space inside a class stays under ignore pattern whitespace"
        );
        assert!(!regex.is_match("abc"), "the space in [ ] is required");
    }

    #[test]
    fn matches_iterate_like_dotnet() {
        let regex = UpstreamRegex::fixed(r"\d*", Options::NONE);
        let found: Vec<&str> = regex
            .captures_all("a12b")
            .iter()
            .map(|c| c.whole().as_str())
            .collect();
        assert_eq!(found, vec!["", "12", "", ""]);
        assert_eq!(regex.replace_all("a12b", "-"), "-a--b-");
    }

    #[test]
    fn quantifiers_and_lazy_suffixes() {
        assert_eq!(
            quantifier(&"{2,3}?x".chars().collect::<Vec<_>>(), 0),
            (6, true)
        );
        assert_eq!(
            quantifier(&"{1}".chars().collect::<Vec<_>>(), 0),
            (3, false)
        );
        assert_eq!(
            quantifier(&"{a}".chars().collect::<Vec<_>>(), 0),
            (0, false)
        );
        assert_eq!(quantifier(&"??".chars().collect::<Vec<_>>(), 0), (2, false));
    }
}
