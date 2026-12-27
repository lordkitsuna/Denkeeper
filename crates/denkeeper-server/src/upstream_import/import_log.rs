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
}
