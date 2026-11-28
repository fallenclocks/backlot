use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Human,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// Machine- and human-readable diagnostic emitted by every `backlot-cli` subcommand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticReport {
    pub command: String,
    pub ok: bool,
    pub diagnostics: Vec<Diagnostic>,
}

impl DiagnosticReport {
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            ok: true,
            diagnostics: Vec::new(),
        }
    }

    pub fn push(&mut self, diag: Diagnostic) {
        if diag.severity == Severity::Error {
            self.ok = false;
        }
        self.diagnostics.push(diag);
    }

    pub fn render(&self, format: OutputFormat) -> String {
        match format {
            OutputFormat::Json => {
                serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
            }
            OutputFormat::Human => {
                let mut out = String::new();
                let status = if self.ok { "OK" } else { "FAILED" };
                out.push_str(&format!("[backlot-cli {}] {}\n", self.command, status));
                for d in &self.diagnostics {
                    let sev = match d.severity {
                        Severity::Error => "ERROR",
                        Severity::Warning => "WARN ",
                        Severity::Info => "INFO ",
                    };
                    out.push_str(&format!("  {} [{}] {}", sev, d.code, d.message));
                    if let Some(path) = &d.path {
                        out.push_str(&format!(" ({})", path));
                    }
                    if let Some(field) = &d.field {
                        out.push_str(&format!(" @ {}", field));
                    }
                    out.push('\n');
                    if let Some(hint) = &d.hint {
                        out.push_str(&format!("        hint: {}\n", hint));
                    }
                }
                out
            }
        }
    }
}
