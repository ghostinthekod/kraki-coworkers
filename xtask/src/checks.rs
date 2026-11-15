//! Pass and fail counting for the smoke suites.

pub(crate) struct Checks {
    passed: u32,
    failed: Vec<String>,
}

impl Checks {
    pub(crate) fn new() -> Self {
        Checks { passed: 0, failed: Vec::new() }
    }

    pub(crate) fn check(&mut self, what: &str, ok: bool, detail: &str) {
        if ok {
            self.passed += 1;
            println!("  pass: {what}");
        } else {
            println!("  FAIL: {what}: {detail}");
            self.failed.push(what.to_string());
        }
    }

    /// Prints the suite's summary line; true when every check passed.
    pub(crate) fn report(&self, suite: &str) -> bool {
        let failed = if self.failed.is_empty() { String::new() } else { format!("; failed: {}", self.failed.join("; ")) };
        println!("\n{suite}: {}/{} checks passed{failed}", self.passed, self.passed + self.failed.len() as u32);
        self.failed.is_empty()
    }
}
