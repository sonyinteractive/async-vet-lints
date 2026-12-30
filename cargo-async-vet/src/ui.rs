//! Progress and error lines on stderr, in Cargo's style.

use std::io::{IsTerminal, Write};

pub struct Ui {
    color: bool,
}

impl Ui {
    pub fn new() -> Self {
        let color = match std::env::var("CARGO_TERM_COLOR").as_deref() {
            Ok("always") => true,
            Ok("never") => false,
            _ => std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
        };
        Self { color }
    }

    pub fn color(&self) -> bool {
        self.color
    }

    /// A right-aligned green verb, as in `    Checking foo v0.1.0`.
    pub fn status(&self, verb: &str, message: &str) {
        self.line("\x1b[1;32m", verb, message);
    }

    pub fn warn(&self, message: &str) {
        self.prefixed("\x1b[1;33m", "warning", message);
    }

    pub fn error(&self, message: &str) {
        self.prefixed("\x1b[1;31m", "error", message);
    }

    pub fn note(&self, message: &str) {
        self.prefixed("\x1b[1;36m", "note", message);
    }

    fn line(&self, style: &str, verb: &str, message: &str) {
        let mut stderr = std::io::stderr().lock();
        let _ = if self.color {
            writeln!(stderr, "{style}{verb:>12}\x1b[0m {message}")
        } else {
            writeln!(stderr, "{verb:>12} {message}")
        };
    }

    fn prefixed(&self, style: &str, label: &str, message: &str) {
        let mut stderr = std::io::stderr().lock();
        let _ = if self.color {
            writeln!(stderr, "{style}{label}\x1b[0m\x1b[1m:\x1b[0m {message}")
        } else {
            writeln!(stderr, "{label}: {message}")
        };
    }
}
