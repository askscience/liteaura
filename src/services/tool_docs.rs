//! The tool docs in two levels.
//!
//! The planning prompt carries a compact index: the core rules in full, then
//! one short entry per tool (what it is for and one example call) and, for
//! each plugin, when to use it. The full docs reach the model on demand: the
//! runner hands them over the first time a tool is used, and the `tool_docs`
//! action returns them when the model asks. A local model reads the prompt at
//! a few dozen tokens a second, so every section left out of it is seconds
//! saved on each turn; a cloud model pays for fewer tokens.
//!
//! The `ai.tool_docs` preference set to `full` restores the whole docs in the
//! prompt.

/// The preference that restores the full docs (`"full"`); anything else is
/// the compact index.
pub const PREF_KEY: &str = "ai.tool_docs";

/// How the model gets the rest, appended after the index.
pub const DOCS_LINE: &str = "Each entry above is a summary. The full docs of a tool or plugin arrive \
     the first time you use it; to read them before, call \
     {\"action\":\"tool_docs\",\"params\":{\"name\":\"<tool or plugin>\"}}.";

/// The longest "when to use" line kept for a plugin, in characters.
const WHEN_MAX: usize = 400;

/// Whether this user wants the full docs in the prompt.
pub async fn full_wanted(pool: &sqlx::SqlitePool, user_id: &str) -> bool {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM user_preferences WHERE user_id = ? AND key = ?")
            .bind(user_id)
            .bind(PREF_KEY)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("full"))
}

/// A markdown section: its heading line (without the `#`s), its level and
/// its body up to the next heading of the same or a higher level.
struct Section<'a> {
    title: &'a str,
    level: usize,
    body: &'a str,
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &line[level..];
    rest.starts_with(' ').then(|| (level, rest.trim()))
}

/// Every heading of `md` at `level`, with the text that belongs to it
/// (deeper headings included). Headings inside code fences do not count.
fn sections(md: &str, level: usize) -> Vec<Section<'_>> {
    let mut starts: Vec<(usize, usize, &str)> = Vec::new(); // (title line start, body start, title)
    let mut ends: Vec<usize> = Vec::new();
    let mut offset = 0;
    let mut fenced = false;
    for line in md.split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']);
        if text.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced {
            if let Some((l, title)) = heading(text) {
                if l <= level && !starts.is_empty() && ends.len() < starts.len() {
                    ends.push(offset);
                }
                if l == level {
                    starts.push((offset, offset + line.len(), title));
                }
            }
        }
        offset += line.len();
    }
    if ends.len() < starts.len() {
        ends.push(md.len());
    }
    starts
        .into_iter()
        .zip(ends)
        .map(|((_, body_start, title), end)| Section {
            title,
            level,
            body: &md[body_start..end],
        })
        .collect()
}

/// The first prose paragraph of a body: no headings, no code, no list items.
fn first_paragraph(body: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut fenced = false;
    for line in body.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            fenced = !fenced;
            if !out.is_empty() {
                break;
            }
            continue;
        }
        if fenced {
            continue;
        }
        if t.is_empty() {
            if out.is_empty() {
                continue;
            }
            break;
        }
        if heading(t).is_some() || t.starts_with("- ") || t.starts_with("* ") || t.starts_with('|') {
            if out.is_empty() {
                continue;
            }
            break;
        }
        out.push(t);
    }
    out.join(" ")
}

/// The first sentence of a paragraph: up to the first `. ` (or `: ` when that
/// ends a short lead-in is not treated as a stop), at most `max` characters.
fn first_sentence(paragraph: &str, max: usize) -> String {
    let mut end = paragraph.len();
    for (at, _) in paragraph.match_indices(". ") {
        // "e.g. " and "i.e. " are not the end of a sentence.
        let before = &paragraph[..at];
        if before.ends_with("e.g") || before.ends_with("i.e") || before.ends_with("etc") {
            continue;
        }
        end = at + 1;
        break;
    }
    let sentence = paragraph[..end].trim();
    if sentence.chars().count() <= max {
        return sentence.to_string();
    }
    let cut: String = sentence.chars().take(max).collect();
    match cut.rfind(' ') {
        Some(space) => format!("{}…", &cut[..space]),
        None => format!("{cut}…"),
    }
}

/// The JSON object that starts at byte `start` of `text` (a `{`), or `None`
/// when it never closes.
fn json_object_at(text: &str, start: usize) -> Option<&str> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in text[start..].char_indices() {
        if in_string {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[start..start + i + 1]);
                }
            }
            '\n' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// The first example call of `action` in `text`, on one line.
pub fn action_example(text: &str, action: &str) -> Option<String> {
    for pattern in [
        format!("{{\"action\":\"{action}\""),
        format!("{{\"action\": \"{action}\""),
    ] {
        if let Some(start) = text.find(&pattern) {
            if let Some(object) = json_object_at(text, start) {
                return Some(object.split_whitespace().collect::<Vec<_>>().join(" "));
            }
        }
    }
    None
}

/// Every action named in an example call of `text`, in the order they
/// appear, once each.
pub fn example_actions(text: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for pattern in ["{\"action\":\"", "{\"action\": \""] {
        for (at, _) in text.match_indices(pattern) {
            let name: String = text[at + pattern.len()..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.' || *c == '-')
                .collect();
            if !name.is_empty() && name != "tool_name" {
                found.push((at, name));
            }
        }
    }
    found.sort();
    let mut out: Vec<String> = Vec::new();
    for (_, name) in found {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// One tool section of the core skill as an index entry.
fn core_entry(section: &Section<'_>) -> String {
    let lead = first_sentence(&first_paragraph(section.body), 220);
    let children = sections(section.body, section.level + 1);
    let mut entry = format!("- **{}**: {lead}", section.title);
    if children.is_empty() {
        let actions = example_actions(section.body);
        let examples: Vec<String> = actions
            .iter()
            .filter_map(|a| action_example(section.body, a))
            .take(1)
            .collect();
        for example in examples {
            entry.push_str(&format!(" `{example}`"));
        }
    } else {
        for child in children {
            match action_example(child.body, child.title) {
                Some(example) => entry.push_str(&format!("\n  - `{example}`")),
                None => entry.push_str(&format!("\n  - {}", child.title)),
            }
        }
    }
    entry
}

/// The core skill with its `## Tools` part as an index; the rules before it
/// stay whole.
pub fn compact_core(core: &str) -> String {
    let Some(tools_at) = find_heading(core, 2, "Tools") else {
        return core.to_string();
    };
    let (rules, tools) = core.split_at(tools_at);
    let entries: Vec<String> = sections(tools, 3).iter().map(core_entry).collect();
    format!("{}## Tools\n\n{}\n", rules, entries.join("\n"))
}

/// The byte offset of the heading `title` at `level`, outside code fences.
fn find_heading(md: &str, level: usize, title: &str) -> Option<usize> {
    let mut offset = 0;
    let mut fenced = false;
    for line in md.split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']);
        if text.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced && heading(text) == Some((level, title)) {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

/// The full text of the core tool section that documents `name`: the
/// section titled so (`generate_image`, `Desktop control`), or the one that
/// holds a sub-section or an example call of that tool (`workspace_move`).
pub fn core_section(core: &str, name: &str) -> Option<String> {
    let tools_at = find_heading(core, 2, "Tools")?;
    let tools = &core[tools_at..];
    let wanted = name.trim();
    let all = sections(tools, 3);
    let render = |s: &Section<'_>| format!("### {}\n{}", s.title, s.body.trim_end());
    if let Some(s) = all.iter().find(|s| s.title.eq_ignore_ascii_case(wanted)) {
        return Some(render(s));
    }
    all.iter()
        .find(|s| {
            sections(s.body, 4).iter().any(|c| c.title.eq_ignore_ascii_case(wanted))
                || example_actions(s.body).iter().any(|a| a == wanted)
        })
        .map(render)
}

/// The core tool names the compact index summarizes, so the runner knows
/// which core calls have fuller docs to hand over.
pub fn core_section_title(core: &str, action: &str) -> Option<String> {
    let section = core_section(core, action)?;
    section
        .lines()
        .next()
        .map(|l| l.trim_start_matches('#').trim().to_string())
}

/// A plugin's skill as an index entry: what it is, when to use it (and when
/// not), and one example call per tool it owns.
pub fn compact_plugin(name: &str, skill: &str, tools: &[String]) -> String {
    let mut out = format!("### {name}\n");
    let intro = sections(skill, 1)
        .first()
        .map(|s| first_paragraph(s.body))
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| first_paragraph(skill));
    let lead = first_sentence(&intro, 220);
    if !lead.is_empty() {
        out.push_str(&lead);
        out.push('\n');
    }
    if let Some(when) = when_line(skill) {
        out.push_str(&format!("When: {when}\n"));
    }
    let mut names: Vec<&String> = tools.iter().collect();
    names.sort();
    for tool in names {
        out.push_str(&format!("- {}\n", tool_line(skill, tool)));
    }
    out
}

/// How the index shows one plugin tool: its example call, else the clause
/// that documents it (from its name to the next `;` or sentence end, e.g.
/// `` `calendar_get`: one day `{"date":"2026-08-14"}` ``), else the bare name.
fn tool_line(skill: &str, tool: &str) -> String {
    if let Some(example) = action_example(skill, tool) {
        return format!("`{example}`");
    }
    let quoted = format!("`{tool}`");
    for item in logical_lines(skill) {
        if let Some(at) = item.find(&quoted) {
            return clause(&item[at..], 240);
        }
    }
    tool.to_string()
}

/// The text as logical lines: a paragraph's wrapped lines joined, each list
/// item on its own line, code blocks left out.
fn logical_lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut fenced = false;
    let mut flush = |current: &mut String, out: &mut Vec<String>| {
        if !current.trim().is_empty() {
            out.push(std::mem::take(current));
        }
        current.clear();
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            fenced = !fenced;
            flush(&mut current, &mut out);
            continue;
        }
        if fenced {
            continue;
        }
        if t.is_empty() || heading(t).is_some() {
            flush(&mut current, &mut out);
            continue;
        }
        if let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            flush(&mut current, &mut out);
            current.push_str(item);
            continue;
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(t);
    }
    flush(&mut current, &mut out);
    out
}

/// From the start of `text` to the first `; `, `. ` or `, `` ` `` outside backticks, at
/// most `max` characters.
fn clause(text: &str, max: usize) -> String {
    let mut in_code = false;
    let mut end = text.len();
    let bytes = text.as_bytes();
    for (i, c) in text.char_indices() {
        match c {
            '`' => in_code = !in_code,
            ';' | '.' if !in_code && bytes.get(i + 1) == Some(&b' ') => {
                end = if c == '.' { i + 1 } else { i };
                break;
            }
            // `a` (…), `b` …: the next tool's clause starts.
            ',' if !in_code && text[i..].starts_with(", `") && i > 0 => {
                end = i;
                break;
            }
            _ => {}
        }
    }
    first_sentence(text[..end].trim(), max)
}

/// The plugin's "when to use" guidance in one line: the first sentence of the
/// section about it, plus the first sentence that says when not to.
fn when_line(skill: &str) -> Option<String> {
    let section = (1..=3).flat_map(|level| sections(skill, level)).find(|s| {
        let t = s.title.to_ascii_lowercase();
        t.contains("when to use") || t.starts_with("when ") || t.contains("quando")
    })?;
    let mut line = first_sentence(&first_paragraph(section.body), WHEN_MAX);
    let not = section
        .body
        .split("\n\n")
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|p| {
            let lower = p.to_ascii_lowercase();
            lower.starts_with("do not") || lower.starts_with("don't") || lower.starts_with("never")
        });
    if let Some(not) = not {
        line.push(' ');
        line.push_str(&first_sentence(&not, WHEN_MAX));
    }
    (!line.trim().is_empty()).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORE: &str = "# Core\n\nIntro.\n\n## Tool call format (required)\n\nRules stay.\n\n```text\n{\"action\": \"tool_name\", \"params\": {}}\n```\n\n## Tools\n\n### web_search\n\nSearch the web for current facts. More detail here.\n\n```text\n{\"action\": \"web_search\", \"params\": {\"query\": \"what\"}}\n```\n\nUse it whenever needed.\n\n### Desktop control\n\nThe screen is a tiling desktop. Long explanation.\n\n#### desktop_focus\n\nFocus a window.\n\n```text\n{\"action\": \"desktop_focus\", \"params\": {\"name\": \"traveler\"}}\n```\n\n#### workspace_move\n\nMove a window.\n\n```text\n{\"action\": \"workspace_move\", \"params\": {\"name\": \"radio\", \"to\": 2}}\n```\n";

    #[test]
    fn the_core_index_keeps_the_rules_and_one_line_per_tool() {
        let index = compact_core(CORE);
        assert!(index.contains("Rules stay."), "{index}");
        assert!(index.contains("- **web_search**: Search the web for current facts."), "{index}");
        assert!(index.contains("`{\"action\": \"web_search\", \"params\": {\"query\": \"what\"}}`"), "{index}");
        assert!(!index.contains("Use it whenever needed."), "{index}");
        assert!(!index.contains("More detail here."), "{index}");
        assert!(index.contains("- **Desktop control**: The screen is a tiling desktop."), "{index}");
        assert!(index.contains("  - `{\"action\": \"workspace_move\", \"params\": {\"name\": \"radio\", \"to\": 2}}`"), "{index}");
        assert!(index.len() < CORE.len());
    }

    #[test]
    fn a_core_section_is_found_by_title_sub_tool_or_example() {
        let by_title = core_section(CORE, "web_search").unwrap();
        assert!(by_title.contains("Use it whenever needed."));
        let by_child = core_section(CORE, "workspace_move").unwrap();
        assert!(by_child.starts_with("### Desktop control"));
        assert!(by_child.contains("Long explanation."));
        assert_eq!(core_section_title(CORE, "desktop_focus").as_deref(), Some("Desktop control"));
        assert!(core_section(CORE, "nope").is_none());
    }

    #[test]
    fn a_plugin_entry_names_every_tool_with_its_example() {
        let skill = "# Notes plugin: agent tools\n\nYou keep the user's notes. Every note belongs to the user.\n\n## When to use Notes\n\nUse the Notes tools whenever the user asks to write something down. More.\n\nDo NOT use Notes for your own memory of the user. Other text.\n\n## The JSON contract\n\n- `notes_create`: `{\"action\":\"notes_create\",\"params\":{\"title\":\"Shopping\",\"body\":\"- [ ] milk\"}}`. Long explanation.\n";
        let entry = compact_plugin(
            "notes",
            skill,
            &["notes_list".to_string(), "notes_create".to_string()],
        );
        assert!(entry.starts_with("### notes\nYou keep the user's notes.\n"), "{entry}");
        assert!(entry.contains("When: Use the Notes tools whenever the user asks to write something down. Do NOT use Notes for your own memory of the user."), "{entry}");
        assert!(entry.contains("- `{\"action\":\"notes_create\",\"params\":{\"title\":\"Shopping\",\"body\":\"- [ ] milk\"}}`"), "{entry}");
        assert!(entry.contains("- notes_list\n"), "{entry}");
        let calendar = "# Calendar\n\nYou manage the calendar.\n\n- `calendar_list`: occurrences in a period: `{\"month\":\"2026-08\"}`. Each item has more.\n\nAsk the time with `clock_time_in` with `city`. Then answer.\n";
        let entry = compact_plugin("calendar", calendar, &["calendar_list".into(), "clock_time_in".into()]);
        assert!(entry.contains("- `calendar_list`: occurrences in a period: `{\"month\":\"2026-08\"}`.\n"), "{entry}");
        assert!(entry.contains("- `clock_time_in` with `city`.\n"), "{entry}");
        let caldav = "# Calendar\n\n- **CalDAV:** `calendar_account_add` `{url, name?}` adds one; `calendar_account_remove`\n  `{account}` removes it.\n";
        let entry = compact_plugin("calendar", caldav, &["calendar_account_add".into(), "calendar_account_remove".into()]);
        assert!(entry.contains("- `calendar_account_add` `{url, name?}` adds one\n"), "{entry}");
        assert!(entry.contains("- `calendar_account_remove` `{account}` removes it.\n"), "{entry}");
        let listed = "# C\n\n- `cal_list` (all of them), `cal_make` `{name}` makes one.\n";
        let entry = compact_plugin("c", listed, &["cal_list".into(), "cal_make".into()]);
        assert!(entry.contains("- `cal_list` (all of them)\n- `cal_make` `{name}` makes one.\n"), "{entry}");
        assert!(!entry.contains("Long explanation"), "{entry}");
    }

    #[test]
    fn json_examples_with_braces_in_strings_close_where_they_should() {
        let text = "x {\"action\":\"a\",\"params\":{\"t\":\"} {\"}} y";
        assert_eq!(action_example(text, "a").as_deref(), Some("{\"action\":\"a\",\"params\":{\"t\":\"} {\"}}"));
        assert_eq!(example_actions("{\"action\": \"b\"} {\"action\":\"c\"} {\"action\":\"tool_name\"}"), vec!["b", "c"]);
    }

    #[test]
    fn a_long_sentence_is_cut_at_a_word() {
        let s = first_sentence("one two three four five six", 12);
        assert_eq!(s, "one two…");
        assert_eq!(first_sentence("Use it, e.g. for maps. Then more.", 100), "Use it, e.g. for maps.");
    }
}
