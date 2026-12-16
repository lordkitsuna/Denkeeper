//! Upstream's parser test cases (converted by `corpus/convert.py`) and a
//! runner that reports every failing case at once.
// Test code, which STYLE.md exempts from `expect` over `unwrap`.
#![allow(clippy::unwrap_used, dead_code)]

use serde_json::Value;

/// One fixture: method name to its cases.
pub struct Fixture {
    pub source: String,
    pub methods: Vec<(String, Vec<Case>)>,
}

pub struct Case {
    pub args: Vec<Value>,
    pub named: serde_json::Map<String, Value>,
}

impl Case {
    pub fn str(&self, index: usize) -> &str {
        self.args[index]
            .as_str()
            .unwrap_or_else(|| panic!("arg {index} isn't a string: {:?}", self.args))
    }

    pub fn int(&self, index: usize) -> i64 {
        self.args[index]
            .as_i64()
            .unwrap_or_else(|| panic!("arg {index} isn't an int: {:?}", self.args))
    }

    pub fn bool(&self, index: usize) -> bool {
        self.args[index]
            .as_bool()
            .unwrap_or_else(|| panic!("arg {index} isn't a bool: {:?}", self.args))
    }

    /// An enum member's name (`Language.French` -> `French`).
    pub fn reference(&self, index: usize) -> &str {
        let full = self.args[index]["ref"]
            .as_str()
            .unwrap_or_else(|| panic!("arg {index} isn't a reference: {:?}", self.args));
        full.rsplit('.').next().unwrap_or(full)
    }
}

pub fn load(json: &str) -> Fixture {
    let value: Value = serde_json::from_str(json).unwrap();
    let methods = value["methods"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, cases)| {
            let cases = cases
                .as_array()
                .unwrap()
                .iter()
                .map(|case| Case {
                    args: case["args"].as_array().unwrap().clone(),
                    named: case["named"].as_object().unwrap().clone(),
                })
                .collect();
            (name.clone(), cases)
        })
        .collect();
    Fixture {
        source: value["source"].as_str().unwrap().to_owned(),
        methods,
    }
}

/// Runs `check` on every case of every method it handles (it returns
/// `None` for methods it doesn't), and fails listing every mismatch. Cases
/// upstream marks `Ignore` are skipped, as upstream skips them. Methods in
/// `skipped` must be explained by the caller.
pub fn run(
    fixture: &Fixture,
    skipped: &[&str],
    mut check: impl FnMut(&str, &Case) -> Option<Result<(), String>>,
) {
    let mut failures = Vec::new();
    let mut passed = 0;
    let mut unhandled = Vec::new();
    for (method, cases) in &fixture.methods {
        if skipped.contains(&method.as_str()) {
            continue;
        }
        for case in cases {
            if case.named.contains_key("Ignore") {
                continue;
            }
            match check(method, case) {
                None => {
                    if !unhandled.contains(method) {
                        unhandled.push(method.clone());
                    }
                }
                Some(Ok(())) => passed += 1,
                Some(Err(message)) => failures.push(format!("{method}{:?}: {message}", case.args)),
            }
        }
    }
    assert!(
        unhandled.is_empty(),
        "{}: methods without a ported assertion: {unhandled:?}",
        fixture.source
    );
    assert!(
        failures.is_empty(),
        "{}: {} of {} cases failed:\n{}",
        fixture.source,
        failures.len(),
        failures.len() + passed,
        failures.join("\n")
    );
}

/// `Err` describing the difference, for `run`.
pub fn expect_eq<T: PartialEq + std::fmt::Debug>(
    what: &str,
    got: T,
    want: T,
) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!("{what}: got {got:?}, want {want:?}"))
    }
}
