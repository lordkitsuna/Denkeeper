//! The pages' markup as tests read it: elements found by tag and
//! attribute, whatever the attributes' order, quoting or the whitespace
//! around them, so a check says what it means (the option selected, a
//! cell's text, a link) instead of repeating one template's exact markup.
//! Plain string scanning, enough for the server's own templates; not a
//! general HTML parser (comments and scripts are scanned like the rest).

/// Elements without content or an end tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// One element of a page: its attributes, decoded, and what it encloses.
#[derive(Debug, Clone)]
pub struct Element<'a> {
    /// Names in lowercase, values with their character references decoded.
    attributes: Vec<(String, String)>,
    inner: &'a str,
    /// Byte offset in the page just past the element (its end tag, or its
    /// start tag when it has none).
    end: usize,
}

impl<'a> Element<'a> {
    /// The attribute's decoded value: `Some("")` for one written bare
    /// (`selected`), `None` when the element doesn't carry it.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn has_attribute(&self, name: &str) -> bool {
        self.attribute(name).is_some()
    }

    /// Whether the `class` attribute lists every class in `classes`
    /// (space-separated), in any order and among others.
    pub fn has_classes(&self, classes: &str) -> bool {
        let own: Vec<&str> = self
            .attribute("class")
            .unwrap_or("")
            .split_whitespace()
            .collect();
        classes.split_whitespace().all(|class| own.contains(&class))
    }

    /// The markup between the start and end tags, as written.
    pub fn inner_html(&self) -> &'a str {
        self.inner
    }

    /// The text inside: tags dropped, character references decoded,
    /// whitespace (no-break spaces too) collapsed to single spaces and
    /// trimmed.
    pub fn text(&self) -> String {
        text_of(self.inner)
    }
}

/// Every `tag` element of `html` (the name in any case), in page order,
/// nested ones included. An element whose end tag is missing ends at the
/// next tag (`<option>` may be written so).
pub fn elements<'a>(html: &'a str, tag: &str) -> Vec<Element<'a>> {
    let void = VOID.iter().any(|name| name.eq_ignore_ascii_case(tag));
    let mut found = Vec::new();
    let mut next = 0;
    while let Some(offset) = html.get(next..).and_then(|rest| rest.find('<')) {
        let name_start = next + offset + 1;
        next = name_start;
        let Some(after_name) = html
            .get(name_start..)
            .and_then(|rest| after_tag_name(rest, tag))
        else {
            continue;
        };
        let attributes_start = name_start + tag.len();
        let (attributes, consumed) = parse_attributes(after_name);
        let content_start = attributes_start + consumed;
        let (inner, end) = if void {
            ("", content_start)
        } else {
            let rest = html.get(content_start..).unwrap_or("");
            let (length, close) = content_length(rest, tag);
            (
                rest.get(..length).unwrap_or(""),
                content_start + length + close,
            )
        };
        found.push(Element {
            attributes,
            inner,
            end,
        });
        next = content_start;
    }
    found
}

/// One `<option>`: its value (its text when it has no `value`), its
/// label (its text) and whether it's marked `selected`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub label: String,
    pub selected: bool,
}

/// The options of the first `<select>` named `name`, in order; empty
/// when the page has no such select.
pub fn select_options(html: &str, name: &str) -> Vec<Choice> {
    let Some(select) = elements(html, "select")
        .into_iter()
        .find(|select| select.attribute("name") == Some(name))
    else {
        return Vec::new();
    };
    elements(select.inner_html(), "option")
        .into_iter()
        .map(|option| {
            let label = option.text();
            Choice {
                value: option
                    .attribute("value")
                    .map_or_else(|| label.clone(), str::to_owned),
                selected: option.has_attribute("selected"),
                label,
            }
        })
        .collect()
}

/// The option whose value is `value` in the first `<select>` named
/// `select`; `None` when it has none or there's no select.
pub fn option(html: &str, select: &str, value: &str) -> Option<Choice> {
    select_options(html, select)
        .into_iter()
        .find(|choice| choice.value == value)
}

/// Whether any `<option>` on the page, in any select, has the value
/// `value`.
pub fn has_option_value(html: &str, value: &str) -> bool {
    elements(html, "option")
        .iter()
        .any(|option| option.attribute("value") == Some(value))
}

/// The first selected option of the first `<select>` named `name`, as
/// `(value, label)`; `None` when none is selected or there's no select.
pub fn selected_option(html: &str, name: &str) -> Option<(String, String)> {
    select_options(html, name)
        .into_iter()
        .find(|choice| choice.selected)
        .map(|choice| (choice.value, choice.label))
}

/// Whether some `<td>`'s text (trimmed, whitespace collapsed) is `text`.
pub fn has_cell(html: &str, text: &str) -> bool {
    elements(html, "td").iter().any(|cell| cell.text() == text)
}

/// Whether some `tag` element carrying every class in `classes` (see
/// [`Element::has_classes`]; `""` for any) has the text `text`.
pub fn has_text(html: &str, tag: &str, classes: &str, text: &str) -> bool {
    elements(html, tag)
        .iter()
        .any(|element| element.has_classes(classes) && element.text() == text)
}

/// Whether some `<a>` links to `href` (compared decoded).
pub fn has_link(html: &str, href: &str) -> bool {
    !link_texts(html, href).is_empty()
}

/// Whether some `<a>` links to `href` with the text `text`.
pub fn has_link_text(html: &str, href: &str, text: &str) -> bool {
    link_texts(html, href).iter().any(|shown| shown == text)
}

/// The texts of the `<a>`s that link to `href`, in page order.
pub fn link_texts(html: &str, href: &str) -> Vec<String> {
    elements(html, "a")
        .iter()
        .filter(|link| link.attribute("href") == Some(href))
        .map(Element::text)
        .collect()
}

/// The `value` of the first `<input>` named `name` (`""` when it has
/// none); `None` when there's no such input.
pub fn input_value(html: &str, name: &str) -> Option<String> {
    input_values(html, name).into_iter().next()
}

/// The `value`s of every `<input>` named `name`, in page order.
pub fn input_values(html: &str, name: &str) -> Vec<String> {
    elements(html, "input")
        .iter()
        .filter(|input| input.attribute("name") == Some(name))
        .map(|input| input.attribute("value").unwrap_or("").to_owned())
        .collect()
}

/// The text of the first `<textarea>` named `name`, as written but with
/// its character references decoded (line breaks kept); `None` when
/// there's no such textarea.
pub fn textarea_value(html: &str, name: &str) -> Option<String> {
    elements(html, "textarea")
        .iter()
        .find(|textarea| textarea.attribute("name") == Some(name))
        .map(|textarea| decode(textarea.inner_html()))
}

/// Whether the first `<input>` named `name` is checked; `None` when
/// there's no such input.
pub fn checkbox_checked(html: &str, name: &str) -> Option<bool> {
    elements(html, "input")
        .iter()
        .find(|input| input.attribute("name") == Some(name))
        .map(|input| input.has_attribute("checked"))
}

/// Whether the `<input>` named `name` whose value is `value` (one of
/// several checkboxes or radios sharing a name) is checked; `None` when
/// there's no such input.
pub fn choice_checked(html: &str, name: &str, value: &str) -> Option<bool> {
    elements(html, "input")
        .iter()
        .find(|input| {
            input.attribute("name") == Some(name) && input.attribute("value") == Some(value)
        })
        .map(|input| input.has_attribute("checked"))
}

/// The `method` of the first `<form>` whose `action` is `action` (`""`
/// when it has none); `None` when there's no such form.
pub fn form_method(html: &str, action: &str) -> Option<String> {
    elements(html, "form")
        .iter()
        .find(|form| form.attribute("action") == Some(action))
        .map(|form| form.attribute("method").unwrap_or("").to_owned())
}

/// The text of the `<dd>` right after a `<dt>` whose text is `term`
/// (a definition list's entry); `None` when there's no such pair.
pub fn description(html: &str, term: &str) -> Option<String> {
    elements(html, "dt")
        .iter()
        .filter(|dt| dt.text() == term)
        .find_map(|dt| {
            let rest = html.get(dt.end..)?.trim_start();
            after_tag_name(rest.strip_prefix('<')?, "dd")?;
            elements(rest, "dd").first().map(Element::text)
        })
}

/// What follows `tag` when `rest` (the text after a `<`) starts with that
/// tag name, in any case, followed by the end of the name.
fn after_tag_name<'a>(rest: &'a str, tag: &str) -> Option<&'a str> {
    let name = rest.get(..tag.len())?;
    if !name.eq_ignore_ascii_case(tag) {
        return None;
    }
    let after = rest.get(tag.len()..)?;
    match after.bytes().next() {
        None => Some(after),
        Some(byte) if byte.is_ascii_whitespace() || byte == b'>' || byte == b'/' => Some(after),
        Some(_) => None,
    }
}

/// The attributes of a start tag whose name has been read, and the bytes
/// up to and including its `>` (all of `rest` when it never closes).
fn parse_attributes(rest: &str) -> (Vec<(String, String)>, usize) {
    let bytes = rest.as_bytes();
    let mut attributes = Vec::new();
    let mut at = 0;
    loop {
        while at < bytes.len() && (bytes[at].is_ascii_whitespace() || bytes[at] == b'/') {
            at += 1;
        }
        match bytes.get(at) {
            None => return (attributes, bytes.len()),
            Some(b'>') => return (attributes, at + 1),
            Some(b'=') => {
                // A stray `=`, without a name: skip it.
                at += 1;
                continue;
            }
            Some(_) => {}
        }
        let name_start = at;
        while at < bytes.len()
            && !bytes[at].is_ascii_whitespace()
            && !matches!(bytes[at], b'=' | b'>' | b'/')
        {
            at += 1;
        }
        let name = rest.get(name_start..at).unwrap_or("").to_ascii_lowercase();
        let mut look = at;
        while look < bytes.len() && bytes[look].is_ascii_whitespace() {
            look += 1;
        }
        let mut value = String::new();
        if bytes.get(look) == Some(&b'=') {
            at = look + 1;
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            match bytes.get(at) {
                Some(&quote) if quote == b'"' || quote == b'\'' => {
                    let value_start = at + 1;
                    let value_end = rest
                        .get(value_start..)
                        .and_then(|tail| tail.find(char::from(quote)))
                        .map_or(bytes.len(), |offset| value_start + offset);
                    value = decode(rest.get(value_start..value_end).unwrap_or(""));
                    at = (value_end + 1).min(bytes.len());
                }
                _ => {
                    let value_start = at;
                    while at < bytes.len() && !bytes[at].is_ascii_whitespace() && bytes[at] != b'>'
                    {
                        at += 1;
                    }
                    value = decode(rest.get(value_start..at).unwrap_or(""));
                }
            }
        }
        attributes.push((name, value));
    }
}

/// The length of an element's content in `rest` (what follows its start
/// tag) and of the end tag after it: up to the `</tag>` that closes it,
/// nested `tag`s counted, or up to the next tag (with no end tag to
/// skip) when it has none.
fn content_length(rest: &str, tag: &str) -> (usize, usize) {
    let mut depth = 0usize;
    let mut next = 0;
    while let Some(offset) = rest.get(next..).and_then(|tail| tail.find('<')) {
        let at = next + offset;
        next = at + 1;
        let after = rest.get(at + 1..).unwrap_or("");
        if let Some(closing) = after.strip_prefix('/')
            && let Some(tail) = after_tag_name(closing, tag)
        {
            if depth == 0 {
                let tail_start = rest.len() - tail.len();
                let close_end = tail.find('>').map_or(rest.len(), |gt| tail_start + gt + 1);
                return (at, close_end - at);
            }
            depth -= 1;
        } else if after_tag_name(after, tag).is_some() {
            depth += 1;
        }
    }
    let length = rest.find('<').unwrap_or(rest.len());
    (length, 0)
}

/// `markup`'s text: tags dropped, character references decoded and
/// whitespace (no-break spaces too) collapsed to single spaces, trimmed.
fn text_of(markup: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for character in markup.chars() {
        match character {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => text.push(character),
            _ => {}
        }
    }
    let decoded = decode(&text);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `raw` with its character references decoded: the named ones the
/// templates' escaping writes (`&amp;` `&lt;` `&gt;` `&quot;` `&apos;`
/// `&nbsp;`) and numeric ones; anything else is kept as written.
fn decode(raw: &str) -> String {
    let mut decoded = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        decoded.push_str(rest.get(..at).unwrap_or(""));
        let tail = rest.get(at..).unwrap_or("");
        let reference = tail
            .get(1..)
            .and_then(|after| {
                after
                    .find(';')
                    .filter(|&end| end <= 10)
                    .map(|end| (after, end))
            })
            .and_then(|(after, end)| {
                let name = after.get(..end)?;
                character(name).map(|character| (character, end + 2))
            });
        match reference {
            Some((character, length)) => {
                decoded.push(character);
                rest = tail.get(length..).unwrap_or("");
            }
            None => {
                decoded.push('&');
                rest = tail.get(1..).unwrap_or("");
            }
        }
    }
    decoded.push_str(rest);
    decoded
}

/// The character a reference's name (between `&` and `;`) stands for.
fn character(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<form action="/series/search" method="get">
  <select id="country" name="country">
    <option value="gb">United Kingdom</option>
    <option selected value='us' >United
      States</option>
  </select>
  <SELECT name="tags" multiple><option value="1" selected>kids</option><option value="2">docs &amp; more</option><option>bare</option></SELECT>
  <input type="checkbox" checked name="copy.series" value="on">
  <input name="copy.movies" type="checkbox" value="on" />
  <input name=retention value=30>
  <textarea name="required" rows="4">1080p
720p &amp; up</textarea>
  <input name="ids" value="7"><input name="ids" value="9">
  <input type="checkbox" name="col" value="path"><input type="checkbox" name="col" checked value="size">
</form>
<table><tr><td class="hide-small"> /tv/Zebra Show </td><td>2160p</td></tr></table>
<a class="poster" href="/series/zebra-show"><img src="/p.jpg"></a>
<a href="/series/zebra-show"> Zebra <span>Show</span></a>
<a href="/activity/cleanup?reason=leftover&#38;page=2">Next</a>
<span class="episode-state missing">Missing</span>
<dl><dt>Indexer</dt>
  <dd>Fake Indexer</dd><dt>Series</dt><dd>1</dd></dl>
<div><div>outer <div>inner</div></div></div>"#;

    #[test]
    fn options_are_read_whatever_the_attributes_order_and_whitespace() {
        assert_eq!(
            selected_option(PAGE, "country"),
            Some(("us".to_owned(), "United States".to_owned())),
            "the selected country, written with `selected` first and its label across lines"
        );
        assert_eq!(
            select_options(PAGE, "tags"),
            vec![
                Choice {
                    value: "1".to_owned(),
                    label: "kids".to_owned(),
                    selected: true
                },
                Choice {
                    value: "2".to_owned(),
                    label: "docs & more".to_owned(),
                    selected: false
                },
                Choice {
                    value: "bare".to_owned(),
                    label: "bare".to_owned(),
                    selected: false
                },
            ],
            "an upper-case SELECT's options; one without a value is its text"
        );
        assert_eq!(
            option(PAGE, "tags", "2").map(|choice| (choice.label, choice.selected)),
            Some(("docs & more".to_owned(), false)),
            "one option, found by value"
        );
        assert_eq!(option(PAGE, "tags", "3"), None, "no such option");
        assert!(has_option_value(PAGE, "gb"), "an option of any select");
        assert!(!has_option_value(PAGE, "fr"), "no such option anywhere");
        assert_eq!(selected_option(PAGE, "nothing"), None, "no such select");
        assert!(select_options(PAGE, "nothing").is_empty(), "no such select");
    }

    #[test]
    fn inputs_give_their_values_and_checked_state() {
        assert_eq!(
            input_value(PAGE, "retention").as_deref(),
            Some("30"),
            "unquoted value"
        );
        assert_eq!(
            input_values(PAGE, "ids"),
            vec!["7", "9"],
            "every input of a name"
        );
        assert_eq!(input_value(PAGE, "nothing"), None, "no such input");
        assert_eq!(
            textarea_value(PAGE, "required").as_deref(),
            Some("1080p\n720p & up"),
            "a textarea's lines, decoded"
        );
        assert_eq!(
            textarea_value(PAGE, "retention"),
            None,
            "an input isn't a textarea"
        );
        assert_eq!(
            checkbox_checked(PAGE, "copy.series"),
            Some(true),
            "checked, written first"
        );
        assert_eq!(
            checkbox_checked(PAGE, "copy.movies"),
            Some(false),
            "self-closed, unchecked"
        );
        assert_eq!(checkbox_checked(PAGE, "nothing"), None, "no such checkbox");
        assert_eq!(
            choice_checked(PAGE, "col", "path"),
            Some(false),
            "one of a name, off"
        );
        assert_eq!(
            choice_checked(PAGE, "col", "size"),
            Some(true),
            "one of a name, on"
        );
        assert_eq!(choice_checked(PAGE, "col", "title"), None, "no such value");
        assert_eq!(
            form_method(PAGE, "/series/search").as_deref(),
            Some("get"),
            "the form's method"
        );
        assert_eq!(form_method(PAGE, "/nowhere"), None, "no such form");
    }

    #[test]
    fn cells_links_and_texts_are_matched_on_their_trimmed_text() {
        assert!(
            has_cell(PAGE, "/tv/Zebra Show"),
            "a cell with a class, padded"
        );
        assert!(has_cell(PAGE, "2160p"), "a bare cell");
        assert!(!has_cell(PAGE, "Zebra"), "only the whole text matches");
        assert!(has_link(PAGE, "/series/zebra-show"), "a link");
        assert!(!has_link(PAGE, "/series"), "only the whole href matches");
        assert!(
            has_link_text(PAGE, "/series/zebra-show", "Zebra Show"),
            "the second link's text"
        );
        assert!(
            !has_link_text(PAGE, "/series/zebra-show", "Zebra"),
            "only the whole text matches"
        );
        assert_eq!(
            link_texts(PAGE, "/series/zebra-show"),
            vec!["", "Zebra Show"],
            "both links, the poster's without text, the other's across a span"
        );
        assert!(
            has_link(PAGE, "/activity/cleanup?reason=leftover&page=2"),
            "hrefs compared decoded"
        );
        assert!(
            has_text(PAGE, "span", "missing episode-state", "Missing"),
            "classes in any order"
        );
        assert!(has_text(PAGE, "span", "", "Missing"), "any class");
        assert!(
            !has_text(PAGE, "span", "downloaded", "Missing"),
            "a class it lacks"
        );
    }

    #[test]
    fn definition_lists_pair_each_term_with_its_description() {
        assert_eq!(
            description(PAGE, "Indexer").as_deref(),
            Some("Fake Indexer"),
            "across a line break"
        );
        assert_eq!(
            description(PAGE, "Series").as_deref(),
            Some("1"),
            "the second entry"
        );
        assert_eq!(
            description(PAGE, "Fake Indexer"),
            None,
            "a description isn't a term"
        );
    }

    #[test]
    fn nested_elements_close_at_their_own_end_tag() {
        let divs = elements(PAGE, "div");
        assert_eq!(divs.len(), 3, "every div, nested ones included");
        assert_eq!(divs[0].text(), "outer inner", "the outer div holds both");
        assert_eq!(divs[2].text(), "inner", "the innermost");
        assert!(
            elements(PAGE, "d").is_empty(),
            "a tag name is matched whole"
        );
        let unclosed = elements("<option value=a>A<option value=b>B</select>", "option");
        assert_eq!(
            unclosed.iter().map(Element::text).collect::<Vec<_>>(),
            vec!["A", "B"],
            "options without end tags end at the next tag"
        );
    }

    #[test]
    fn character_references_are_decoded() {
        assert_eq!(
            decode("a &amp; b &#39;c&#x27; &lt;d&gt; &bogus; &"),
            "a & b 'c' <d> &bogus; &",
            "named and numeric"
        );
        assert_eq!(
            text_of(" one&nbsp;<b>two</b>\n three "),
            "one two three",
            "tags dropped, spaces collapsed"
        );
    }
}
