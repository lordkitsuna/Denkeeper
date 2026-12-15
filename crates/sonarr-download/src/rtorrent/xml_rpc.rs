//! The little XML-RPC rTorrent needs (upstream's `XmlRpcRequestBuilder`
//! and its `XDocument` reading): calls with string and base64 parameters,
//! and responses read with roxmltree into [`XmlValue`]s.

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

/// Reads a `methodResponse` (with roxmltree, as NZBs are read); `None`
/// when it isn't one.
pub(crate) fn response(text: &str) -> Option<Response> {
    let document = roxmltree::Document::parse(text).ok()?;
    let root = document.root_element();
    if root.tag_name().name() != "methodResponse" {
        return None;
    }
    let first = root.children().find(roxmltree::Node::is_element)?;
    let value_of = |parent: roxmltree::Node<'_, '_>| {
        parent
            .descendants()
            .find(|node| node.has_tag_name("value"))
            .and_then(value)
    };
    match first.tag_name().name() {
        "fault" => {
            let XmlValue::Struct(members) = value_of(first)? else {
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
        "params" => Some(Response::Value(value_of(first)?)),
        _ => None,
    }
}

fn elements<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
) -> impl Iterator<Item = roxmltree::Node<'a, 'input>> {
    node.children().filter(roxmltree::Node::is_element)
}

/// A `<value>` element's value; bare text is a string.
fn value(node: roxmltree::Node<'_, '_>) -> Option<XmlValue> {
    let Some(typed) = elements(node).next() else {
        return Some(XmlValue::String(node.text().unwrap_or_default().to_owned()));
    };
    let text = || typed.text().unwrap_or_default();
    Some(match typed.tag_name().name() {
        "string" | "base64" => XmlValue::String(text().to_owned()),
        "i4" | "i8" | "int" | "boolean" => XmlValue::Int(text().trim().parse().ok()?),
        "double" => XmlValue::Double(text().trim().parse().ok()?),
        "array" => {
            let data = elements(typed).find(|node| node.has_tag_name("data"))?;
            XmlValue::Array(
                elements(data)
                    .filter(|node| node.has_tag_name("value"))
                    .filter_map(value)
                    .collect(),
            )
        }
        "struct" => XmlValue::Struct(
            elements(typed)
                .filter(|node| node.has_tag_name("member"))
                .filter_map(|member| {
                    let name = elements(member).find(|node| node.has_tag_name("name"))?;
                    let inner = elements(member).find(|node| node.has_tag_name("value"))?;
                    Some((name.text().unwrap_or_default().to_owned(), value(inner)?))
                })
                .collect(),
        ),
        _ => return None,
    })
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
