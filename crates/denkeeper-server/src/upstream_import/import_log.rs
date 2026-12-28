//! What applying an import (D35, D176, D177) did, item by item.

/// What applying did, a line per item, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportLog {
    pub lines: Vec<String>,
    /// Items that should have been written but weren't.
    pub failures: usize,
}

impl ImportLog {
    pub fn done(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    pub fn failed(&mut self, line: impl Into<String>) {
        self.failures += 1;
        self.lines.push(format!("FAILED {}", line.into()));
    }

    /// A value of `item` that couldn't come as it was, and what was done
    /// instead: `WARNING <item>: <field> <value>: <what was done>`. Not a
    /// failure: the item was written.
    pub fn warned(&mut self, item: &str, field: &str, value: impl std::fmt::Display, done: &str) {
        self.lines
            .push(format!("WARNING {item}: {field} {value}: {done}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warning_names_the_item_field_value_and_what_was_done() {
        let mut log = ImportLog::default();
        log.warned(
            "Download client Box",
            "priority",
            70,
            "set to 50, the highest allowed",
        );
        assert_eq!(
            log.lines,
            ["WARNING Download client Box: priority 70: set to 50, the highest allowed"],
            "one line, all four parts"
        );
        assert_eq!(log.failures, 0, "a warning isn't a failure");
    }
}
