use std::{
    collections::BTreeMap,
    io::IsTerminal,
    sync::atomic::{AtomicBool, Ordering},
};

use serde::{Deserialize, Serialize};

static FORCE_NO_COLOR: AtomicBool = AtomicBool::new(false);

/// Globally disable ANSI colors (for example from `--no-color`).
pub fn set_no_color(no_color: bool) {
    FORCE_NO_COLOR.store(no_color, Ordering::Relaxed);
}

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

/// Optional 1-based source location highlight rendered under a human diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSpan {
    pub line: usize,
    pub col: usize,
    pub len: usize,
    pub source_line: String,
}

/// Compute a 1-based [`SourceSpan`] from a UTF-8 byte offset inside `source`.
pub fn extract_source_span_from_offset(
    source: &str,
    byte_offset: usize,
    len: usize,
) -> Option<SourceSpan> {
    if source.is_empty() {
        return None;
    }
    let clamped = byte_offset.min(source.len());
    let prefix = source.get(..clamped)?;
    let line_idx = prefix.bytes().filter(|&b| b == b'\n').count();
    let line_start = prefix.rfind('\n').map_or(0, |p| p + 1);
    let rest = &source[line_start..];
    let line_end = rest.find('\n').map_or(source.len(), |p| line_start + p);
    let source_line = source[line_start..line_end].trim_end_matches('\r').to_string();
    let col = source[line_start..clamped].chars().count() + 1;
    let span_len = len.max(1).min(source_line.chars().count().saturating_sub(col - 1).max(1));
    Some(SourceSpan {
        line: line_idx + 1,
        col,
        len: span_len,
        source_line,
    })
}

/// Locate the first line containing `needle` (trimmed dot/key token) and return a [`SourceSpan`].
pub fn find_source_span_for_needle(source: &str, needle: &str) -> Option<SourceSpan> {
    let key = needle
        .trim()
        .rsplit('.')
        .next()
        .unwrap_or(needle)
        .trim();
    if key.is_empty() {
        return None;
    }
    for (idx, line) in source.lines().enumerate() {
        if let Some(byte_col) = line.find(key) {
            let col = line[..byte_col].chars().count() + 1;
            return Some(SourceSpan {
                line: idx + 1,
                col,
                len: key.chars().count().max(1),
                source_line: line.trim_end_matches('\r').to_string(),
            });
        }
    }
    None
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub spans: BTreeMap<usize, SourceSpan>,
}

impl DiagnosticReport {
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            ok: true,
            diagnostics: Vec::new(),
            spans: BTreeMap::new(),
        }
    }

    pub fn push(&mut self, diag: Diagnostic) {
        if diag.severity == Severity::Error {
            self.ok = false;
        }
        self.diagnostics.push(diag);
    }

    pub fn push_with_span(&mut self, diag: Diagnostic, span: Option<SourceSpan>) {
        let idx = self.diagnostics.len();
        self.push(diag);
        if let Some(sp) = span {
            self.spans.insert(idx, sp);
        }
    }

    pub fn render(&self, format: OutputFormat) -> String {
        let use_color = format == OutputFormat::Human
            && !FORCE_NO_COLOR.load(Ordering::Relaxed)
            && std::env::var_os("NO_COLOR").is_none()
            && std::io::stdout().is_terminal();
        self.render_with_color(format, use_color)
    }

    pub fn render_with_color(&self, format: OutputFormat, use_color: bool) -> String {
        match format {
            OutputFormat::Json => {
                serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
            }
            OutputFormat::Human => {
                let mut out = String::new();
                let (bold, reset, red, yellow, cyan, green) = if use_color {
                    ("\x1b[1m", "\x1b[0m", "\x1b[31m", "\x1b[33m", "\x1b[36m", "\x1b[32m")
                } else {
                    ("", "", "", "", "", "")
                };
                let status = if self.ok {
                    format!("{green}OK{reset}")
                } else {
                    format!("{red}FAILED{reset}")
                };
                out.push_str(&format!("{bold}[backlot-cli {}]{reset} {status}\n", self.command));
                for (idx, d) in self.diagnostics.iter().enumerate() {
                    let (sev_color, sev) = match d.severity {
                        Severity::Error => (red, "ERROR"),
                        Severity::Warning => (yellow, "WARN "),
                        Severity::Info => (cyan, "INFO "),
                    };
                    out.push_str(&format!(
                        "  {sev_color}{bold}{sev}{reset} [{bold}{}{reset}] {}",
                        d.code, d.message
                    ));
                    if let Some(path) = &d.path {
                        out.push_str(&format!(" ({path})"));
                    }
                    if let Some(field) = &d.field {
                        out.push_str(&format!(" @ {field}"));
                    }
                    out.push('\n');
                    if let Some(span) = self.spans.get(&idx) {
                        let line_num = span.line.to_string();
                        let gutter = " ".repeat(line_num.len() + 2);
                        let pad = " ".repeat(span.col.saturating_sub(1));
                        let carets = "^".repeat(span.len.max(1));
                        out.push_str(&format!("  {cyan}{line_num} |{reset} {}\n", span.source_line));
                        out.push_str(&format!("  {cyan}{gutter}|{reset} {pad}{sev_color}{carets}{reset}\n"));
                    }
                    if let Some(hint) = &d.hint {
                        out.push_str(&format!("        {cyan}hint:{reset} {hint}\n"));
                    }
                }
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_span_extraction_and_ansi_color_rendering_work() {
        let doc = "schema_version = 1\n[pack]\nid = \"Bad ID\"\n";
        let sp = find_source_span_for_needle(doc, "pack.id").expect("locate id");
        assert_eq!(sp.line, 3);
        assert_eq!(sp.col, 1);

        let sp_off = extract_source_span_from_offset(doc, 27, 6).expect("byte offset span");
        assert_eq!(sp_off.line, 3);
        assert!(sp_off.source_line.contains("Bad ID"));

        let mut report = DiagnosticReport::new("lint");
        report.push_with_span(
            Diagnostic {
                code: "E0200".into(),
                severity: Severity::Error,
                path: Some("manifest.toml".into()),
                field: Some("pack.id".into()),
                message: "invalid pack id".into(),
                hint: Some("Run with `--fix`.".into()),
            },
            Some(sp),
        );
        let plain = report.render_with_color(OutputFormat::Human, false);
        assert!(!plain.contains("\x1b["));
        assert!(plain.contains("3 | id = \"Bad ID\""));
        assert!(plain.contains("^^"));

        let colored = report.render_with_color(OutputFormat::Human, true);
        assert!(colored.contains("\x1b[31m"));

        let json = report.render_with_color(OutputFormat::Json, true);
        assert!(!json.contains("\x1b["));
        assert!(json.contains("\"line\": 3"));
    }
}
