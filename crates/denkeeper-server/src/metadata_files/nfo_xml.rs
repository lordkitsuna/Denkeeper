//! [`NfoXml`]: the little XML the NFOs need, indented as upstream's
//! `XmlWriter` with `Indent = true` writes it.

use std::fmt::Write;

/// An XML document being written.
pub(crate) struct NfoXml {
    out: String,
    depth: usize,
}

/// Text with XML's special characters escaped as `XmlWriter` does:
/// quotes only in attribute values.
fn escape(text: &str, in_attribute: bool) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' if in_attribute => escaped.push_str("&quot;"),
            other => escaped.push(other),
        }
    }
    escaped
}

impl NfoXml {
    /// A document starting with `declaration`, the `<?xml …?>` line.
    pub(crate) fn new(declaration: &str) -> Self {
        Self {
            out: declaration.to_owned(),
            depth: 0,
        }
    }

    fn indent(&mut self) {
        self.out.push('\n');
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
    }

    pub(crate) fn open(&mut self, name: &str) {
        self.open_with(name, &[]);
    }

    /// An element to put others in, with attributes.
    pub(crate) fn open_with(&mut self, name: &str, attributes: &[(&str, &str)]) {
        self.indent();
        let _ = write!(self.out, "<{name}");
        for (key, value) in attributes {
            let _ = write!(self.out, " {key}=\"{}\"", escape(value, true));
        }
        self.out.push('>');
        self.depth += 1;
    }

    pub(crate) fn close(&mut self, name: &str) {
        self.depth = self.depth.saturating_sub(1);
        self.indent();
        let _ = write!(self.out, "</{name}>");
    }

    /// `<name>text</name>`, or `<name />` with no text (upstream's
    /// `XElement` with `null` content).
    pub(crate) fn element(&mut self, name: &str, text: Option<&str>) {
        self.element_with(name, &[], text);
    }

    /// `<name>text</name>` even when `text` is empty (upstream's `XElement`
    /// with an empty string rather than `null`).
    pub(crate) fn text_element(&mut self, name: &str, text: &str) {
        self.indent();
        let _ = write!(self.out, "<{name}>{}</{name}>", escape(text, false));
    }

    /// An element with attributes.
    pub(crate) fn element_with(
        &mut self,
        name: &str,
        attributes: &[(&str, &str)],
        text: Option<&str>,
    ) {
        self.indent();
        let _ = write!(self.out, "<{name}");
        for (key, value) in attributes {
            let _ = write!(self.out, " {key}=\"{}\"", escape(value, true));
        }
        match text.filter(|text| !text.is_empty()) {
            Some(text) => {
                let _ = write!(self.out, ">{}</{name}>", escape(text, false));
            }
            None => self.out.push_str(" />"),
        }
    }

    pub(crate) fn finish(self) -> String {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_indented_escaped_elements() {
        let mut xml = NfoXml::new("<?xml version=\"1.0\"?>");
        xml.open("tvshow");
        xml.element("title", Some("Tom & \"Jerry\" <3"));
        xml.element("mpaa", None);
        xml.element_with(
            "uniqueid",
            &[("type", "tvdb"), ("default", "true")],
            Some("12"),
        );
        xml.close("tvshow");
        assert_eq!(
            xml.finish(),
            "<?xml version=\"1.0\"?>\n<tvshow>\n  <title>Tom &amp; \"Jerry\" &lt;3</title>\n  <mpaa />\n  <uniqueid type=\"tvdb\" default=\"true\">12</uniqueid>\n</tvshow>"
        );
    }
}
