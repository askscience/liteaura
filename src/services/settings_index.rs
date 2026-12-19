//! The list of settings the launcher's search can find, read from the
//! Settings sources themselves, so a setting added there is found with no
//! list to keep by hand.
//!
//! `web/js/settingsWindow.js` gives the sections (id, name key, icon and the
//! file that builds each). In each section's file, and in the
//! `./settings/` files it imports, every label written as a literal
//! `t('key')` in `field(`, `sliderField(`, `heading(`, `pageHeading(`,
//! `toggleRow({ label: … })`, `switchRow(` or `choice(` is a setting; a
//! local helper `const tr = (key…) => t(\`prefix.${key}\`)` counts as `t`
//! with that prefix. A setting gets as its group the heading of the list
//! that places it (`[heading(..), a, b]`). The list is read again when one
//! of those files changes.

use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Index {
    pub sections: Vec<Section>,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub id: String,
    pub label: String,
    pub icon: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub section: String,
    pub key: String,
    pub group: Option<String>,
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("settings index pattern")
}

static IMPORTS: LazyLock<Regex> = LazyLock::new(|| re(r"import \{ ([^}]+) \} from '\./settings/([\w-]+)\.js'"));
static SECTION: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\{\s*id: '([\w-]+)',\s*labelKey: '([\w.-]+)',\s*descKey: '[\w.-]+',\s*icon: '([\w/-]+)',\s*build: (\w+),?\s*\}")
});
static LOCAL_IMPORT: LazyLock<Regex> = LazyLock::new(|| re(r"from '\./([\w-]+\.js)'"));
static HELPER: LazyLock<Regex> = LazyLock::new(|| re(r"const (\w+) = \(key[^)]*\) => t\(`([\w.-]*)\$\{key\}`"));
static DECL: LazyLock<Regex> = LazyLock::new(|| re(r"(?:const|let)\s+\w+\s*=\s*$"));
static DECL_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"(?:const|let)\s+(\w+)\s*=\s*$"));
static IDENT: LazyLock<Regex> = LazyLock::new(|| re(r"[A-Za-z_$][\w$]*"));

/// The patterns of one file: `t` and its local helpers, each with the
/// prefix it puts before the key.
struct Patterns {
    heading: Vec<(Regex, String)>,
    labels: Vec<(Regex, String)>,
}

fn patterns(src: &str) -> Patterns {
    let mut callers: Vec<(String, String)> = vec![("t".into(), String::new())];
    for m in HELPER.captures_iter(src) {
        callers.push((m[1].to_string(), m[2].to_string()));
    }
    let mut heading = Vec::new();
    let mut labels = Vec::new();
    for (name, prefix) in callers {
        let call = format!(r"{}\(\s*'([\w.-]+)'", regex::escape(&name));
        heading.push((re(&format!(r"\b(?:heading|pageHeading)\(\s*{call}")), prefix.clone()));
        labels.push((re(&format!(r"\b(?:field|sliderField)\(\s*{call}")), prefix.clone()));
        labels.push((re(&format!(r"(?s)\btoggleRow\(\{{[^}}]*?label:\s*{call}")), prefix.clone()));
        labels.push((re(&format!(r"\bswitchRow\([^)]*?{call}")), prefix.clone()));
        labels.push((re(&format!(r"\bchoice\([^)]*?{call}")), prefix));
    }
    Patterns { heading, labels }
}

/// Is the match at `at` a call of its own (not `x.field(` or `myfield(`)?
fn free_call(src: &str, at: usize) -> bool {
    src[..at].chars().next_back().is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '.'))
}

fn before(src: &str, at: usize, n: usize) -> &str {
    let mut from = at.saturating_sub(n);
    while !src.is_char_boundary(from) {
        from += 1;
    }
    &src[from..at]
}

/// Where the list a heading sits in goes on (or the next heading in it).
fn list_end(src: &str, from: usize, headings: &HashSet<usize>) -> usize {
    let mut depth = 0i32;
    for (i, c) in src[from..].char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth < 0 {
                    return from + i;
                }
            }
            _ => {}
        }
        if depth == 0 && i > 0 && headings.contains(&(from + i)) {
            return from + i;
        }
    }
    src.len()
}

/// The labels of one file, in source order, each with its group.
pub fn scan(src: &str, section: &str) -> Vec<Entry> {
    let pats = patterns(src);
    // (position, key, is_heading)
    let mut found: Vec<(usize, String, bool)> = Vec::new();
    let mut taken = HashSet::new();
    for (rx, prefix) in &pats.heading {
        for c in rx.captures_iter(src) {
            let at = c.get(0).map_or(0, |m| m.start());
            if free_call(src, at) && taken.insert(at) {
                found.push((at, format!("{prefix}{}", &c[1]), true));
            }
        }
    }
    for (rx, prefix) in &pats.labels {
        for c in rx.captures_iter(src) {
            let at = c.get(0).map_or(0, |m| m.start());
            if free_call(src, at) && taken.insert(at) {
                found.push((at, format!("{prefix}{}", &c[1]), false));
            }
        }
    }
    found.sort_by_key(|f| f.0);

    let mut out: Vec<Entry> = Vec::new();
    let mut at_of: Vec<Option<usize>> = Vec::new();
    let mut by_var: HashMap<String, usize> = HashMap::new();
    let mut headings: Vec<(usize, String)> = Vec::new();
    for (at, key, is_heading) in found {
        let lead = before(src, at, 80);
        if is_heading {
            // A heading kept in a variable opens no list of its own here.
            if !DECL.is_match(lead) {
                headings.push((at, key.clone()));
            }
            out.push(Entry { section: section.into(), key, group: None });
            at_of.push(None);
            continue;
        }
        out.push(Entry { section: section.into(), key, group: None });
        match DECL_NAME.captures(lead) {
            Some(d) => {
                by_var.insert(d[1].to_string(), out.len() - 1);
                at_of.push(None);
            }
            None => at_of.push(Some(at)),
        }
    }
    let starts: HashSet<usize> = headings.iter().map(|h| h.0).collect();
    for (at, key) in &headings {
        let end = list_end(src, *at, &starts);
        for (i, e) in out.iter_mut().enumerate() {
            if let Some(p) = at_of[i] {
                if p > *at && p < end && e.group.is_none() && &e.key != key {
                    e.group = Some(key.clone());
                }
            }
        }
        let part = &src[*at..end];
        for m in IDENT.find_iter(part) {
            let prev = part[..m.start()].chars().next_back();
            if prev.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '.' || c == '\'') {
                continue;
            }
            if let Some(&i) = by_var.get(m.as_str()) {
                if out[i].group.is_none() && &out[i].key != key {
                    out[i].group = Some(key.clone());
                }
            }
        }
    }
    out
}

/// The section's file and the `./` files it imports, once each.
fn files_of(dir: &Path, file: &str, seen: &mut HashSet<String>, out: &mut Vec<(String, String)>) {
    if file == "controls.js" || !seen.insert(file.to_string()) {
        return;
    }
    let Ok(src) = std::fs::read_to_string(dir.join(file)) else { return };
    let imports: Vec<String> = LOCAL_IMPORT.captures_iter(&src).map(|c| c[1].to_string()).collect();
    out.push((file.to_string(), src));
    for f in imports {
        files_of(dir, &f, seen, out);
    }
}

/// Read the settings of the UI in `web_dir`.
pub fn build(web_dir: &Path) -> Index {
    let js = web_dir.join("js");
    let Ok(window) = std::fs::read_to_string(js.join("settingsWindow.js")) else {
        return Index::default();
    };
    let mut builders: HashMap<String, String> = HashMap::new();
    for c in IMPORTS.captures_iter(&window) {
        for name in c[1].split(',').map(str::trim) {
            builders.insert(name.to_string(), format!("{}.js", &c[2]));
        }
    }
    let mut sections: Vec<(Section, Option<String>)> = SECTION
        .captures_iter(&window)
        .map(|c| (Section { id: c[1].into(), label: c[2].into(), icon: c[3].into() }, builders.get(&c[4]).cloned()))
        .collect();
    // Users comes after Account in the window (for administrators).
    if let Some(u) = sections.iter().position(|s| s.0.id == "users") {
        let users = sections.remove(u);
        let at = sections.iter().position(|s| s.0.id == "account").map_or(0, |a| a + 1);
        sections.insert(at, users);
    }
    let dir = js.join("settings");
    let mut entries = Vec::new();
    let mut seen_entries = HashSet::new();
    for (section, file) in &sections {
        let Some(file) = file else { continue };
        let mut files = Vec::new();
        files_of(&dir, file, &mut HashSet::new(), &mut files);
        for (_, src) in files {
            for e in scan(&src, &section.id) {
                if seen_entries.insert((e.section.clone(), e.key.clone())) {
                    entries.push(e);
                }
            }
        }
    }
    Index { sections: sections.into_iter().map(|s| s.0).collect(), entries }
}

/// What the Settings sources look like now: their names, sizes and times.
fn signature(web_dir: &Path) -> Vec<(PathBuf, u64, Option<SystemTime>)> {
    let js = web_dir.join("js");
    let mut paths = vec![js.join("settingsWindow.js")];
    if let Ok(dir) = std::fs::read_dir(js.join("settings")) {
        paths.extend(dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "js")));
    }
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let meta = std::fs::metadata(&p).ok();
            let len = meta.as_ref().map_or(0, |m| m.len());
            let time = meta.and_then(|m| m.modified().ok());
            (p, len, time)
        })
        .collect()
}

type Cached = (Vec<(PathBuf, u64, Option<SystemTime>)>, Arc<Index>);
static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

/// The settings of the served UI, read again when a source changed.
pub fn current() -> Arc<Index> {
    let web_dir = crate::i18n::web_dir();
    let sig = signature(&web_dir);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((old, index)) = cache.as_ref() {
        if *old == sig {
            return index.clone();
        }
    }
    let index = Arc::new(build(&web_dir));
    *cache = Some((sig, index.clone()));
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(entries: &[Entry]) -> Vec<(&str, Option<&str>)> {
        entries.iter().map(|e| (e.key.as_str(), e.group.as_deref())).collect()
    }

    #[test]
    fn labels_and_their_headings() {
        let src = r#"
          const speed = sliderField(t('a.speed', null, 'Speed'), '1', c);
          const tap = toggleRow({ checked, label: t('a.tap', null, 'Tap'), onChange });
          const other = x.field(t('a.not', null, 'Method call'));
          return [
            heading(t('a.head', null, 'Head')),
            speed,
            field(t('a.inline', null, 'Inline'), c),
            heading(t('a.second', null, 'Second')),
            tap.row,
          ];
        "#;
        assert_eq!(keys(&scan(src, "s")), vec![
            ("a.speed", Some("a.head")),
            ("a.tap", Some("a.second")),
            ("a.head", None),
            ("a.inline", Some("a.head")),
            ("a.second", None),
        ]);
    }

    #[test]
    fn a_local_helper_counts_as_t_with_its_prefix() {
        let src = "const tr = (key, fallback) => t(`x.share.${key}`, null, fallback);\nconst h = heading(tr('heading', 'Sharing'));\nconst f = field(tr('url', 'URL'), input);";
        assert_eq!(keys(&scan(src, "s")), vec![("x.share.heading", None), ("x.share.url", None)]);
    }

    #[test]
    fn the_real_settings_are_all_there() {
        let index = build(Path::new("web"));
        let ids: Vec<&str> = index.sections.iter().map(|s| s.id.as_str()).collect();
        for id in ["account", "users", "appearance", "voice", "music", "remote", "system"] {
            assert!(ids.contains(&id), "no section {id}: {ids:?}");
        }
        assert_eq!(ids[1], "users");
        assert!(index.entries.len() >= 130, "{}", index.entries.len());
        let find = |k: &str| index.entries.iter().find(|e| e.key == k);
        assert!(find("settings.appearance.iconset").is_some());
        assert!(find("settings.pointer.tapToClick").is_some());
        assert!(find("settings.remote.share.url").is_some(), "helper-built labels");
        assert_eq!(find("settings.appearance.windowCorners").and_then(|e| e.group.as_deref()), Some("settings.appearance.windowSurface"));
        for e in &index.entries {
            assert!(crate::i18n::t("en", &e.key).is_some(), "no English text for {}", e.key);
        }
    }

    #[test]
    fn current_is_cached_until_a_source_changes() {
        let a = current();
        let b = current();
        assert!(Arc::ptr_eq(&a, &b));
    }
}
