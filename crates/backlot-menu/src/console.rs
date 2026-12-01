use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Maximum retained output lines in [`DevConsoleState`].
pub const MAX_CONSOLE_LINES: usize = 256;
/// Maximum retained command history entries in [`DevConsoleState`].
pub const MAX_CONSOLE_HISTORY: usize = 64;
/// Maximum custom plugin commands permitted simultaneously in [`DevConsoleState`].
pub const MAX_CONSOLE_COMMANDS: usize = 128;
/// Maximum queued modal text prompts permitted simultaneously in [`TextPromptQueue`].
pub const MAX_PENDING_TEXT_PROMPTS: usize = 16;
/// Maximum allowed character/byte limit for modal text input prompts.
pub const MAX_TEXT_PROMPT_LEN: usize = 1024;

/// Canonical built-in developer console commands and short help summaries.
pub const BUILT_IN_COMMANDS: &[(&str, &str)] = &[
    ("help", "List built-in and plugin-registered console commands"),
    ("mods", "List loaded packs, plugins, and quarantined entries"),
    ("exports", "Summarize host-mediated sync RPC plugin exports"),
    ("emit", "Emit a custom event: emit <topic> [payload]"),
    ("call", "Call a sync RPC export: call <plugin_id> <fn_name> [payload]"),
    ("profile", "Show top per-plugin hook latency stats"),
    ("perf", "Toggle or query the live in-game Perf HUD (alias: resmon)"),
    ("resmon", "Toggle or query the live in-game Perf HUD"),
    ("selftest", "Run the fast math/solver boot self-test suite"),
    ("audio", "Show active audio voices and sub-mix bus status"),
    ("radio", "Show or tune custom virtual radio station: radio [station_id|off]"),
    ("quests", "List registered quests and current stages"),
    ("vfs", "Show VFS mount count, patched docs, and pool plan summary"),
    ("clear", "Clear console scrollback output"),
];

/// Single scrollback line in [`DevConsoleState`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleLine {
    pub level: String,
    pub text: String,
}

/// Plugin-registered developer console command metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleCommandSpec {
    pub name: String,
    pub owner_id: u64,
    pub help: String,
}

/// Result returned when executing a developer console command line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleCommandResult {
    pub ok: bool,
    pub lines: Vec<String>,
}

/// Bounded in-game developer console buffer, history, and tab-completable command registry.
#[derive(Debug, Clone, Default)]
pub struct DevConsoleState {
    pub open: bool,
    pub input_buf: String,
    history: Vec<String>,
    output_lines: Vec<ConsoleLine>,
    commands: BTreeMap<String, ConsoleCommandSpec>,
}

impl DevConsoleState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn print_line(&mut self, level: impl Into<String>, text: impl Into<String>) {
        if self.output_lines.len() >= MAX_CONSOLE_LINES {
            self.output_lines.remove(0);
        }
        self.output_lines.push(ConsoleLine {
            level: level.into(),
            text: text.into(),
        });
    }

    pub fn clear_output(&mut self) {
        self.output_lines.clear();
    }

    pub fn lines(&self) -> &[ConsoleLine] {
        &self.output_lines
    }

    pub fn history(&self) -> &[String] {
        &self.history
    }

    pub fn push_history(&mut self, line: impl Into<String>) {
        let s = line.into();
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.history.last().is_some_and(|prev| prev == trimmed) {
            return;
        }
        if self.history.len() >= MAX_CONSOLE_HISTORY {
            self.history.remove(0);
        }
        self.history.push(trimmed.to_string());
    }

    /// Register a plugin console command (lowercased canonical name). Rejects collisions with
    /// built-in commands or when capacity reaches [`MAX_CONSOLE_COMMANDS`].
    pub fn register_command(&mut self, mut spec: ConsoleCommandSpec) -> bool {
        let name = spec.name.trim().to_ascii_lowercase();
        if name.is_empty()
            || name.contains(char::is_whitespace)
            || BUILT_IN_COMMANDS.iter().any(|(b, _)| *b == name)
        {
            return false;
        }
        if !self.commands.contains_key(&name) && self.commands.len() >= MAX_CONSOLE_COMMANDS {
            return false;
        }
        spec.name = name.clone();
        self.commands.insert(name, spec);
        true
    }

    pub fn unregister_owner(&mut self, owner_id: u64) {
        self.commands.retain(|_, c| c.owner_id != owner_id);
    }

    pub fn custom_commands(&self) -> impl Iterator<Item = &ConsoleCommandSpec> {
        self.commands.values()
    }

    pub fn get_custom_command(&self, name: &str) -> Option<&ConsoleCommandSpec> {
        self.commands.get(&name.trim().to_ascii_lowercase())
    }

    /// Return sorted deduplicated command matches beginning with `prefix`.
    pub fn complete_prefix(&self, prefix: &str) -> Vec<String> {
        let needle = prefix.trim().to_ascii_lowercase();
        let mut matches = Vec::new();
        for (name, _) in BUILT_IN_COMMANDS {
            if name.starts_with(&needle) {
                matches.push((*name).to_string());
            }
        }
        for name in self.commands.keys() {
            if name.starts_with(&needle) && !matches.contains(name) {
                matches.push(name.clone());
            }
        }
        matches.sort();
        matches.dedup();
        matches
    }

    /// Tokenize a command line into arguments, supporting balanced `"..."` quotes and `\"` escapes.
    pub fn tokenize_command_line(line: &str) -> Vec<String> {
        let mut tokens = Vec::new();
        let mut current = String::new();
        let mut in_quotes = false;
        let mut escaped = false;
        let mut has_token = false;

        for ch in line.chars() {
            if escaped {
                current.push(ch);
                escaped = false;
                has_token = true;
                continue;
            }
            if ch == '\\' && in_quotes {
                escaped = true;
                has_token = true;
                continue;
            }
            if ch == '"' {
                in_quotes = !in_quotes;
                has_token = true;
                continue;
            }
            if ch.is_whitespace() && !in_quotes {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            } else {
                current.push(ch);
                has_token = true;
            }
        }
        if has_token {
            tokens.push(current);
        }
        tokens
    }
}

/// Modal free-text prompt queued via `m.ask_text(...)` / `host.ask_text(...)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextPromptRequest {
    pub prompt_id: String,
    pub prompt_id_hash: u64,
    pub owner_id: u64,
    pub title: String,
    pub placeholder: String,
    pub initial_value: String,
    pub max_len: usize,
}

/// Submitted or cancelled outcome for a [`TextPromptRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextPromptResult {
    pub prompt_id: String,
    pub prompt_id_hash: u64,
    pub owner_id: u64,
    pub accepted: bool,
    pub text: String,
}

fn clamp_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// FIFO queue of active modal text input prompts.
#[derive(Debug, Clone, Default)]
pub struct TextPromptQueue {
    pending: Vec<TextPromptRequest>,
    completed: Vec<TextPromptResult>,
}

impl TextPromptQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&mut self, mut req: TextPromptRequest) -> bool {
        if req.prompt_id.trim().is_empty()
            || req.prompt_id_hash == 0
            || req.title.trim().is_empty()
            || self.pending.len() >= MAX_PENDING_TEXT_PROMPTS
        {
            return false;
        }
        req.max_len = req.max_len.clamp(1, MAX_TEXT_PROMPT_LEN);
        req.initial_value = clamp_utf8(&req.initial_value, req.max_len);
        if let Some(existing) = self
            .pending
            .iter_mut()
            .find(|p| p.prompt_id_hash == req.prompt_id_hash && p.owner_id == req.owner_id)
        {
            *existing = req;
        } else {
            self.pending.push(req);
        }
        true
    }

    pub fn active(&self) -> Option<&TextPromptRequest> {
        self.pending.first()
    }

    pub fn is_open(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn clear_owner(&mut self, owner_id: u64) {
        self.pending.retain(|p| p.owner_id != owner_id);
        self.completed.retain(|r| r.owner_id != owner_id);
    }

    pub fn submit_active(&mut self, text: String) -> Option<TextPromptResult> {
        if self.pending.is_empty() {
            return None;
        }
        let req = self.pending.remove(0);
        let res = TextPromptResult {
            prompt_id: req.prompt_id,
            prompt_id_hash: req.prompt_id_hash,
            owner_id: req.owner_id,
            accepted: true,
            text: clamp_utf8(&text, req.max_len),
        };
        if self.completed.len() >= MAX_PENDING_TEXT_PROMPTS {
            self.completed.remove(0);
        }
        self.completed.push(res.clone());
        Some(res)
    }

    pub fn cancel_active(&mut self) -> Option<TextPromptResult> {
        if self.pending.is_empty() {
            return None;
        }
        let req = self.pending.remove(0);
        let res = TextPromptResult {
            prompt_id: req.prompt_id,
            prompt_id_hash: req.prompt_id_hash,
            owner_id: req.owner_id,
            accepted: false,
            text: String::new(),
        };
        if self.completed.len() >= MAX_PENDING_TEXT_PROMPTS {
            self.completed.remove(0);
        }
        self.completed.push(res.clone());
        Some(res)
    }

    pub fn drain_results(&mut self) -> Vec<TextPromptResult> {
        std::mem::take(&mut self.completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_console_completion_tokenization_and_bounds() {
        let mut c = DevConsoleState::new();
        assert!(!c.register_command(ConsoleCommandSpec {
            name: "help".into(),
            owner_id: 1,
            help: "cannot override builtin".into(),
        }));
        assert!(c.register_command(ConsoleCommandSpec {
            name: "spawn_vip".into(),
            owner_id: 7,
            help: "Spawn VIP NPC".into(),
        }));
        assert_eq!(c.complete_prefix("se"), vec!["selftest".to_string()]);
        assert_eq!(c.complete_prefix("sp"), vec!["spawn_vip".to_string()]);

        let toks = DevConsoleState::tokenize_command_line(r#"call acme.mod say "hello \"world\"" 42"#);
        assert_eq!(
            toks,
            vec!["call", "acme.mod", "say", r#"hello "world""#, "42"]
        );

        for i in 0..(MAX_CONSOLE_LINES + 10) {
            c.print_line("INFO", format!("line-{i}"));
        }
        assert_eq!(c.lines().len(), MAX_CONSOLE_LINES);
        assert_eq!(c.lines()[0].text, "line-10");
    }

    #[test]
    fn text_prompt_queue_submit_cancel_and_clamp() {
        let mut q = TextPromptQueue::new();
        assert!(q.enqueue(TextPromptRequest {
            prompt_id: "npc_prompt".into(),
            prompt_id_hash: 0xAA01,
            owner_id: 5,
            title: "Ask NPC".into(),
            placeholder: "Type something...".into(),
            initial_value: String::new(),
            max_len: 5,
        }));
        assert!(q.enqueue(TextPromptRequest {
            prompt_id: "cancel_me".into(),
            prompt_id_hash: 0xAA02,
            owner_id: 5,
            title: "Cancelled".into(),
            placeholder: String::new(),
            initial_value: String::new(),
            max_len: 32,
        }));
        assert!(q.is_open());

        let sub = q.submit_active("HelloWorld".into()).expect("submit first");
        assert!(sub.accepted);
        assert_eq!(sub.text, "Hello");

        let can = q.cancel_active().expect("cancel second");
        assert!(!can.accepted);
        assert_eq!(can.text, "");
        assert!(!q.is_open());
        assert_eq!(q.drain_results().len(), 2);
    }
}
