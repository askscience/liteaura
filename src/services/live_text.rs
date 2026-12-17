//! What the model is writing right now, while its answer streams in.
//!
//! A tool call that carries a whole file takes a local model minutes to
//! write, and a chat that shows nothing meanwhile looks stuck. The streamed
//! text is collected here; the agent loop reads a short label from it twice a
//! second: the file being written (or the tool being called) and how much has
//! been written so far.

use std::sync::Mutex;

#[derive(Default)]
pub struct LiveText {
    text: Mutex<String>,
}

/// What the status line shows while an answer streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveLabel {
    /// The tool the answer is calling, once its name is in the text.
    pub action: Option<String>,
    /// The file it writes, last path component only.
    pub file: Option<String>,
    /// Written so far, as a short number ("850", "2.1k").
    pub size: String,
    pub chars: usize,
}

/// Below this, an answer is too short to be worth a moving counter.
const SHOW_AFTER_CHARS: usize = 300;

impl LiveText {
    pub fn push(&self, delta: &str) {
        if let Ok(mut text) = self.text.lock() {
            text.push_str(delta);
        }
    }

    pub fn clear(&self) {
        if let Ok(mut text) = self.text.lock() {
            text.clear();
        }
    }

    /// The label for the text so far, or `None` while it is still short.
    pub fn label(&self) -> Option<LiveLabel> {
        let text = self.text.lock().ok()?;
        label_for(&text)
    }
}

pub fn label_for(text: &str) -> Option<LiveLabel> {
    let chars = text.chars().count();
    if chars < SHOW_AFTER_CHARS {
        return None;
    }
    let action = json_value(text, "action")
        .or_else(|| tag_value(text, "<function="))
        .or_else(|| attr_after(text, "<invoke name=\""))
        .or_else(|| attr_after(text, "invoke name=\""))
        .filter(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.'));
    let path = json_value(text, "path")
        .or_else(|| tag_value(text, "<parameter=path>"))
        .or_else(|| attr_after(text, "<parameter name=\"path\">"));
    let file = path
        .map(|path| path.rsplit('/').next().unwrap_or(&path).to_string())
        .filter(|name| !name.is_empty() && name.len() <= 80);
    Some(LiveLabel { action, file, size: short_size(chars / 4), chars })
}

/// Roughly how many tokens: "850", "2.1k", "14k".
fn short_size(tokens: usize) -> String {
    match tokens {
        0..=999 => tokens.to_string(),
        1000..=9_999 => format!("{:.1}k", tokens as f64 / 1000.0),
        _ => format!("{}k", tokens / 1000),
    }
}

/// The string value of `"key": "value"` once its closing quote has arrived.
fn json_value(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let at = text.find(&needle)? + needle.len();
    let rest = text[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string()).filter(|v| !v.is_empty())
}

/// `<function=name>` / `<parameter=path>value</parameter>`: the text after
/// `open` up to the next `<` or `>`.
fn tag_value(text: &str, open: &str) -> Option<String> {
    let at = text.find(open)? + open.len();
    let rest = &text[at..];
    let end = rest.find(['<', '>', '\n'])?;
    Some(rest[..end].trim().to_string()).filter(|v| !v.is_empty())
}

/// `<invoke name="x">`: the text after `open` up to the closing quote, or up
/// to the next `<` for a parameter body.
fn attr_after(text: &str, open: &str) -> Option<String> {
    let at = text.find(open)? + open.len();
    let rest = &text[at..];
    let end = if open.ends_with('"') { rest.find('"')? } else { rest.find('<')? };
    Some(rest[..end].trim().to_string()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long(head: &str) -> String {
        format!("{head}{}", "x".repeat(400))
    }

    #[test]
    fn a_file_write_shows_its_file_and_size() {
        let text = long(r#"Now the window. {"action": "plugin_dev_write", "params": {"path": "web/plugin.css", "content": ""#);
        let label = label_for(&text).unwrap();
        assert_eq!(label.action.as_deref(), Some("plugin_dev_write"));
        assert_eq!(label.file.as_deref(), Some("plugin.css"));
        assert_eq!(label.size, (label.chars / 4).to_string());
    }

    #[test]
    fn markup_calls_are_read_too() {
        let qwen = long("<function=plugin_dev_write>\n<parameter=path>src/tools.rs</parameter>\n<parameter=content>");
        let label = label_for(&qwen).unwrap();
        assert_eq!(label.action.as_deref(), Some("plugin_dev_write"));
        assert_eq!(label.file.as_deref(), Some("tools.rs"));
        let dsml = long(r#"<invoke name="plugin_dev_patch"><parameter name="path">web/plugin.js</parameter>"#);
        let label = label_for(&dsml).unwrap();
        assert_eq!(label.action.as_deref(), Some("plugin_dev_patch"));
        assert_eq!(label.file.as_deref(), Some("plugin.js"));
    }

    #[test]
    fn short_or_plain_answers() {
        assert_eq!(label_for("Sure."), None);
        let plain = label_for(&"word ".repeat(2000)).unwrap();
        assert_eq!((plain.action, plain.file), (None, None));
        assert_eq!(plain.size, "2.5k");
        assert_eq!(short_size(14_200), "14k");
        // A path whose closing quote has not arrived yet is not shown half.
        let open = long(r#"{"action": "plugin_dev_write", "params": {"path": "web/plu"#);
        assert_eq!(label_for(&open).unwrap().file, None);
    }
}
