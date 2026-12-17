//! Short hints for a tool call that went wrong, so the model can try again
//! the right way instead of stopping or guessing.
//!
//! A failed call gets one line of correct use (an example call taken from
//! the tool's own docs, see `agent_runner::usage_line`), every time it fails:
//! the full docs are handed over once per turn, and a model that already
//! had them still retried blind. A made-up name gets the closest real names
//! ([`closest`]); a call that could not be read at all gets the exact format
//! and, when the broken text shows which tool it meant ([`guess_action`]),
//! that tool's use.

/// The `n` names in `names` closest to `name`: same words first, then the
/// fewest edits. Names far from it are left out.
pub fn closest(name: &str, names: &[String], n: usize) -> Vec<String> {
    let name = name.to_ascii_lowercase();
    let words: Vec<&str> = name
        .split(['_', '.', '-', ':'])
        .filter(|w| w.len() > 2)
        .collect();
    let mut scored: Vec<(usize, usize, &String)> = names
        .iter()
        .filter(|c| c.to_ascii_lowercase() != name)
        .filter_map(|c| {
            let lower = c.to_ascii_lowercase();
            let shared = words.iter().filter(|w| lower.contains(*w)).count();
            let edits = edit_distance(&name, &lower);
            // Close enough: a shared word, or a few typos.
            (shared > 0 || edits <= name.len().max(4) / 3).then_some((
                usize::MAX - shared,
                edits,
                c,
            ))
        })
        .collect();
    scored.sort();
    let mut out: Vec<String> = Vec::new();
    for (_, _, c) in scored {
        if !out.contains(c) {
            out.push(c.clone());
        }
        if out.len() == n {
            break;
        }
    }
    out
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            row.push((prev[j] + cost).min(prev[j + 1] + 1).min(row[j] + 1));
        }
        prev = row;
    }
    prev[b.len()]
}

/// The tool a call that could not be read meant: the value after
/// `"action"`, `"name"` or `<function=`, else the longest known name the
/// text mentions.
pub fn guess_action(text: &str, names: &[String]) -> Option<String> {
    for key in ["\"action\"", "\"name\"", "'action'"] {
        if let Some(i) = text.find(key) {
            let rest = text[i + key.len()..]
                .trim_start()
                .trim_start_matches([':', '='])
                .trim_start();
            let value: String = rest
                .trim_start_matches(['"', '\''])
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.' || *c == '-')
                .collect();
            if names.contains(&value) {
                return Some(value);
            }
        }
    }
    if let Some(i) = text.find("<function=") {
        let value: String = text[i + "<function=".len()..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.' || *c == '-')
            .collect();
        if names.contains(&value) {
            return Some(value);
        }
    }
    names
        .iter()
        .filter(|n| n.len() > 3 && text.contains(n.as_str()))
        .max_by_key(|n| n.len())
        .cloned()
}

/// The use of `action` as its docs give it: an example call when there is
/// one, else the first line that names the tool (a list entry or heading
/// with its parameters), so a tool added later is covered as soon as its
/// plugin documents it.
pub fn usage_from_docs(docs: &str, action: &str) -> Option<String> {
    if let Some(example) = crate::services::tool_docs::action_example(docs, action) {
        return Some(example);
    }
    let named = |line: &str| {
        line.match_indices(action).any(|(i, _)| {
            let before = line[..i].chars().next_back();
            let after = line[i + action.len()..].chars().next();
            let edge =
                |c: Option<char>| c.map_or(true, |c| !(c.is_ascii_alphanumeric() || c == '_'));
            edge(before) && edge(after)
        })
    };
    let line = docs
        .lines()
        .map(str::trim)
        .find(|l| l.len() > action.len() + 3 && named(l))?;
    let line = line.trim_start_matches(['-', '*', '#', ' ']);
    Some(if line.chars().count() > 240 {
        format!("{}…", line.chars().take(240).collect::<String>())
    } else {
        line.to_string()
    })
}

/// The note for a call that could not be read: the exact format, and the
/// meant tool's use when known.
pub fn unreadable_note(usage: Option<&str>) -> String {
    let mut note = "[Note] That tool call could not be read, so nothing ran. Write one JSON object and nothing else: \
{\"action\": \"<tool name>\", \"params\": {…}}, with double quotes and no comments. Or answer the user in plain words."
        .to_string();
    if let Some(u) = usage {
        note.push_str(&format!(" The tool you meant is used like this: {u}"));
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        [
            "file_search",
            "file_list",
            "file_read",
            "terminal_exec",
            "doc_create",
            "calc_write",
            "weather",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    #[test]
    fn a_made_up_name_gets_the_real_ones_nearby() {
        let near = closest("file_find", &names(), 3);
        assert_eq!(near.len(), 3);
        assert!(
            near.contains(&"file_search".to_string()) && near.contains(&"file_list".to_string())
        );
        assert_eq!(closest("terminal_run", &names(), 3)[0], "terminal_exec");
        assert_eq!(closest("wether", &names(), 3), ["weather"]);
        assert!(closest("zzz", &names(), 3).is_empty());
    }

    #[test]
    fn the_tool_a_broken_call_meant_is_found() {
        assert_eq!(
            guess_action(
                r#"{"action": "file_search", "params": {query: scacchi}"#,
                &names()
            )
            .as_deref(),
            Some("file_search")
        );
        assert_eq!(
            guess_action("<function=terminal_exec><parameter=command>df", &names()).as_deref(),
            Some("terminal_exec")
        );
        assert_eq!(
            guess_action("I will call doc_create now {broken", &names()).as_deref(),
            Some("doc_create")
        );
        assert_eq!(guess_action("{\"foo\": 1", &names()), None);
        let docs =
            "## Weather\n- `weather_now` (city): the weather now.\nUse weather_now for today.";
        assert_eq!(
            usage_from_docs(docs, "weather_now").as_deref(),
            Some("`weather_now` (city): the weather now.")
        );
        assert_eq!(
            usage_from_docs(
                "{\"action\": \"weather_now\", \"params\": {}}",
                "weather_now"
            )
            .as_deref(),
            Some("{\"action\": \"weather_now\", \"params\": {}}")
        );
        assert_eq!(usage_from_docs(docs, "forecast"), None);
        let note = unreadable_note(Some(
            "{\"action\":\"weather\",\"params\":{\"city\":\"Roma\"}}",
        ));
        assert!(note.contains("\"action\": \"<tool name>\"") && note.contains("weather"));
    }
}
