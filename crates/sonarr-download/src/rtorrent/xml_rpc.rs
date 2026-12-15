//! The little XML-RPC rTorrent needs (upstream's `XmlRpcRequestBuilder`
//! and its `XDocument` reading): calls with string and base64 parameters,
//! and responses read into [`XmlValue`]s.

use std::fmt::Write;

/// A request parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Param {
    String(String),
    Base64(String),
}

/// A response value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum XmlValue {
    String(String),
    Int(i64),
    Double(f64),
    Array(Vec<XmlValue>),
    Struct(Vec<(String, XmlValue)>),
}

impl XmlValue {
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    /// Upstream's `GetLongValue`: integers, or text that is one.
    pub(crate) fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(number) => Some(*number),
            Self::String(text) => text.trim().parse().ok(),
            Self::Double(number) => Some(*number as i64),
            _ => None,
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A `methodCall` document.
pub(crate) fn call(method: &str, params: &[Param]) -> String {
    let mut out = String::from(r#"<?xml version="1.0"?><methodCall><methodName>"#);
    out.push_str(&escape(method));
    out.push_str("</methodName><params>");
    for param in params {
        let _ = match param {
            Param::String(text) => write!(
                out,
                "<param><value><string>{}</string></value></param>",
                escape(text)
            ),
            Param::Base64(data) => {
                write!(out, "<param><value><base64>{data}</base64></value></param>")
            }
        };
    }
    out.push_str("</params></methodCall>");
    out
}

/// What a `methodResponse` held.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Response {
    Value(XmlValue),
    /// `faultCode`, `faultString`.
    Fault(i64, String),
}

/// Reads a `methodResponse`; `None` when it isn't one.
pub(crate) fn response(text: &str) -> Option<Response> {
    let mut reader = Reader { text, at: 0 };
    reader.until_tag("methodResponse")?;
    let next = reader.next_open()?;
    match next {
        "fault" => {
            reader.until_tag("value")?;
            let fault = reader.value()?;
            let XmlValue::Struct(members) = fault else {
                return None;
            };
            let member = |name: &str| {
                members
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.clone())
            };
            Some(Response::Fault(
                member("faultCode")
                    .and_then(|code| code.as_i64())
                    .unwrap_or(0),
                member("faultString")
                    .and_then(|text| text.as_str().map(str::to_owned))
                    .unwrap_or_default(),
            ))
        }
        "params" => {
            reader.until_tag("value")?;
            Some(Response::Value(reader.value()?))
        }
        _ => None,
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(character) => out.push(character),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// A cursor over the response text.
struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    /// Moves past the next `<name>` (or `<name/>`), skipping anything
    /// before it.
    fn until_tag(&mut self, name: &str) -> Option<()> {
        loop {
            let open = self.next_open()?;
            if open == name {
                return Some(());
            }
        }
    }

    /// The name of the next opening tag, moving past it; skips the
    /// declaration, comments and closing tags.
    fn next_open(&mut self) -> Option<&'a str> {
        loop {
            let start = self.text[self.at..].find('<')? + self.at;
            let end = self.text[start..].find('>')? + start;
            self.at = end + 1;
            let inside = &self.text[start + 1..end];
            if inside.starts_with('?') || inside.starts_with('!') || inside.starts_with('/') {
                continue;
            }
            let name = inside
                .trim_end_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or_default();
            return Some(name);
        }
    }

    /// The text up to `</name>`, moving past it.
    fn text_until_close(&mut self, name: &str) -> Option<&'a str> {
        let close = format!("</{name}>");
        let end = self.text[self.at..].find(&close)? + self.at;
        let text = &self.text[self.at..end];
        self.at = end + close.len();
        Some(text)
    }

    /// Whether the next tag is `</name>` (without moving).
    fn closes(&self, name: &str) -> bool {
        self.text[self.at..]
            .trim_start()
            .starts_with(&format!("</{name}>"))
    }

    fn skip_close(&mut self, name: &str) -> Option<()> {
        let close = format!("</{name}>");
        let end = self.text[self.at..].find(&close)? + self.at;
        self.at = end + close.len();
        Some(())
    }

    /// The value after a `<value>` just read, through its `</value>`.
    fn value(&mut self) -> Option<XmlValue> {
        let rest = &self.text[self.at..];
        let trimmed = rest.trim_start();
        // `<value>text</value>` is a string.
        if !trimmed.starts_with('<') || trimmed.starts_with("</value>") {
            let text = self.text_until_close("value")?;
            return Some(XmlValue::String(unescape(text)));
        }
        let kind = self.next_open()?;
        let self_closing = self.text[..self.at].ends_with("/>");
        let value = match kind {
            "string" if self_closing => XmlValue::String(String::new()),
            "string" => XmlValue::String(unescape(self.text_until_close("string")?)),
            "i4" | "i8" | "int" => XmlValue::Int(self.text_until_close(kind)?.trim().parse().ok()?),
            "boolean" => XmlValue::Int(self.text_until_close(kind)?.trim().parse().ok()?),
            "double" => XmlValue::Double(self.text_until_close(kind)?.trim().parse().ok()?),
            "base64" => XmlValue::String(self.text_until_close(kind)?.trim().to_owned()),
            "array" => {
                self.until_tag("data")?;
                let mut items = Vec::new();
                while !self.closes("data") {
                    self.until_tag("value")?;
                    items.push(self.value()?);
                }
                self.skip_close("data")?;
                self.skip_close("array")?;
                XmlValue::Array(items)
            }
            "struct" => {
                let mut members = Vec::new();
                while !self.closes("struct") {
                    self.until_tag("member")?;
                    self.until_tag("name")?;
                    let name = unescape(self.text_until_close("name")?);
                    self.until_tag("value")?;
                    members.push((name, self.value()?));
                    self.skip_close("member")?;
                }
                self.skip_close("struct")?;
                XmlValue::Struct(members)
            }
            _ => return None,
        };
        self.skip_close("value")?;
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_escape_their_strings() {
        assert_eq!(
            call(
                "d.custom1.set",
                &[
                    Param::String("a&b".to_owned()),
                    Param::Base64("AA==".to_owned())
                ]
            ),
            "<?xml version=\"1.0\"?><methodCall><methodName>d.custom1.set</methodName><params>\
             <param><value><string>a&amp;b</string></value></param>\
             <param><value><base64>AA==</base64></value></param></params></methodCall>"
        );
    }

    #[test]
    fn responses_read_arrays_ints_and_faults() {
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<methodResponse><params><param><value><array><data>
<value><array><data><value><string>Show &amp; Tell</string></value><value><i8>42</i8></value>
<value>bare</value><value><string/></value></data></array></value>
</data></array></value></param></params></methodResponse>"#;
        let Some(Response::Value(XmlValue::Array(rows))) = response(text) else {
            panic!("an array");
        };
        assert_eq!(
            rows[0],
            XmlValue::Array(vec![
                XmlValue::String("Show & Tell".to_owned()),
                XmlValue::Int(42),
                XmlValue::String("bare".to_owned()),
                XmlValue::String(String::new()),
            ])
        );
        let fault = r#"<methodResponse><fault><value><struct>
<member><name>faultCode</name><value><i4>-501</i4></value></member>
<member><name>faultString</name><value><string>Could not find info-hash.</string></value></member>
</struct></value></fault></methodResponse>"#;
        assert_eq!(
            response(fault),
            Some(Response::Fault(
                -501,
                "Could not find info-hash.".to_owned()
            ))
        );
        assert_eq!(
            response(
                "<methodResponse><params><param><value><i4>0</i4></value></param></params></methodResponse>"
            ),
            Some(Response::Value(XmlValue::Int(0)))
        );
    }
}
