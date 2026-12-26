use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Severity { #[default] Warning, Error }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic { pub severity: Severity, pub code: String, pub message: String, pub line: Option<usize> }

impl Diagnostic {
    pub fn warning(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { severity: Severity::Warning, code: code.into(), message: message.into(), line: None }
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { severity: Severity::Error, code: code.into(), message: message.into(), line: None }
    }

    pub fn with_line(mut self, line: usize) -> Self { self.line = Some(line); self }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { if let Some(line) = self.line { write!(f, "line {line}: ")?; } f.write_str(&self.message) }
}
