//! Finding a setting by its name, for the launcher's search.
//!
//! The settings are read from the Settings sources (`settings_index`): each
//! is a section, the i18n key of a field's label and the heading it sits
//! under. A setting matches when every word typed starts a word of its
//! label (in the request's language or in English), of its heading or of its
//! section, and at least one of them starts a word of the label itself; a
//! section matches on its own name. Accents and case do not count.

use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

use crate::i18n;
use crate::services::settings_index;

/// Sections a child's account does not get (the Settings window hides them too).
pub const CHILD_HIDDEN: &[&str] = &["assistant", "voice", "images", "remote", "system"];

/// At most this many settings per answer.
pub const LIMIT: usize = 6;

/// One setting found: where it lives and what to call it.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Hit {
    /// The Settings section (`appearance`, `voice`…).
    pub section: String,
    /// The label's i18n key; `None` when the hit is the section itself.
    pub key: Option<String>,
    /// The label in the request's language.
    pub title: String,
    /// The section, and the heading above the setting when it has one.
    pub path: String,
    /// The section's icon.
    pub icon: String,
}

/// Lower case, without accents: "Velocità" and "velocita" are the same.
fn fold(text: &str) -> String {
    text.nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .flat_map(char::to_lowercase)
        .collect()
}

fn words(text: &str) -> Vec<String> {
    fold(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn starts_any(word: &str, list: &[String]) -> bool {
    list.iter().any(|w| w.starts_with(word))
}

/// A key's text in `locale`, else in English.
fn text(locale: &str, key: &str) -> Option<String> {
    i18n::t(locale, key).or_else(|| i18n::t("en", key))
}

/// The settings `query` names, best first. `hidden` says which sections
/// this person does not get.
pub fn search(locale: &str, query: &str, hidden: &dyn Fn(&str) -> bool) -> Vec<Hit> {
    let wanted = words(query);
    if wanted.is_empty() || fold(query.trim()).chars().count() < 2 {
        return Vec::new();
    }
    let whole = fold(query.trim());
    let index = settings_index::current();
    // A section found says it is in Settings.
    let settings_name = text(locale, "settings.rail.title").unwrap_or_else(|| "Settings".into());
    let mut scored: Vec<(u32, usize, Hit)> = Vec::new();
    for (order, section) in index.sections.iter().enumerate() {
        if hidden(&section.id) {
            continue;
        }
        let Some(name) = text(locale, &section.label) else { continue };
        let mut own = words(&name);
        own.extend(i18n::t("en", &section.label).map(|e| words(&e)).unwrap_or_default());
        if !wanted.iter().all(|w| starts_any(w, &own)) {
            continue;
        }
        let bonus = if fold(&name) == whole { 5 } else if fold(&name).starts_with(&whole) { 3 } else { 0 };
        let score = 4 * wanted.len() as u32 + bonus + 1;
        scored.push((score, order, Hit {
            section: section.id.clone(),
            key: None,
            title: name,
            path: settings_name.clone(),
            icon: section.icon.clone(),
        }));
    }
    let base = index.sections.len();
    for (order, entry) in index.entries.iter().enumerate() {
        if hidden(&entry.section) {
            continue;
        }
        let Some(section) = index.sections.iter().find(|s| s.id == entry.section) else { continue };
        let Some(title) = text(locale, &entry.key) else { continue };
        let label = words(&title);
        let english = i18n::t("en", &entry.key).map(|e| words(&e)).unwrap_or_default();
        let group_name = entry.group.as_deref().and_then(|g| text(locale, g));
        let group = group_name.as_deref().map(words).unwrap_or_default();
        let section_name = text(locale, &section.label).unwrap_or_else(|| section.id.clone());
        let place = words(&section_name);
        let mut score = 0;
        let mut on_label = false;
        let mut all = true;
        for w in &wanted {
            let points = if starts_any(w, &label) {
                4
            } else if starts_any(w, &english) {
                3
            } else if starts_any(w, &group) || starts_any(w, &place) {
                1
            } else {
                0
            };
            if points == 0 {
                all = false;
                break;
            }
            on_label |= points >= 3;
            score += points;
        }
        if !all || !on_label {
            continue;
        }
        if fold(&title) == whole {
            score += 5;
        } else if fold(&title).starts_with(&whole) {
            score += 3;
        }
        let path = match group_name {
            Some(g) if fold(&g) != fold(&title) => format!("{section_name} · {g}"),
            _ => section_name,
        };
        scored.push((score, base + order, Hit {
            section: entry.section.clone(),
            key: Some(entry.key.clone()),
            title,
            path,
            icon: section.icon.clone(),
        }));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    // A setting named like its section ("Touch Bar") shows once.
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut out = Vec::new();
    for (_, _, hit) in scored {
        let id = (hit.section.clone(), fold(&hit.title));
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        out.push(hit);
        if out.len() == LIMIT {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> bool {
        false
    }

    fn keys(hits: &[Hit]) -> Vec<Option<&str>> {
        hits.iter().map(|h| h.key.as_deref()).collect()
    }

    #[test]
    fn finds_a_setting_by_its_label_in_the_language_and_in_english() {
        let it = search("it", "set di icone", &none);
        assert_eq!(it.first().and_then(|h| h.key.as_deref()), Some("settings.appearance.iconset"));
        assert!(it[0].path.starts_with("Aspetto"), "{:?}", it[0]);
        let en = search("it", "icon set", &none);
        assert_eq!(en.first().and_then(|h| h.key.as_deref()), Some("settings.appearance.iconset"));
    }

    #[test]
    fn the_exact_name_comes_first() {
        let hits = search("it", "tema", &none);
        assert_eq!(hits.first().and_then(|h| h.key.as_deref()), Some("settings.appearance.theme"), "{:?}", keys(&hits));
    }

    #[test]
    fn accents_and_case_do_not_count() {
        let a = search("it", "VELOCITA", &none);
        let b = search("it", "velocità", &none);
        assert!(!a.is_empty());
        assert_eq!(a, b);
    }

    #[test]
    fn a_section_name_finds_the_section_not_all_of_it() {
        let hits = search("it", "aspetto", &none);
        assert_eq!(hits.first().map(|h| (h.section.as_str(), h.key.as_deref())), Some(("appearance", None)));
        assert_eq!(hits[0].path, "Impostazioni");
        assert!(hits.len() < 4, "{:?}", keys(&hits));
    }

    #[test]
    fn a_heading_narrows_but_does_not_match_alone() {
        // "Engine" is in both speech groups; the group word picks one.
        let hits = search("en", "engine output", &none);
        assert_eq!(hits.first().and_then(|h| h.key.as_deref()), Some("settings.voice.ttsEngine"));
        assert!(search("en", "output", &none).iter().all(|h| h.key.as_deref() != Some("settings.voice.ttsEngine")));
    }

    #[test]
    fn hidden_sections_and_short_queries_give_nothing() {
        let child = |s: &str| CHILD_HIDDEN.contains(&s);
        assert!(search("en", "whisper", &child).is_empty());
        assert!(!search("en", "whisper", &none).is_empty());
        assert!(search("en", "w", &none).is_empty());
        assert!(search("en", "  ", &none).is_empty());
        assert!(search("en", "xyzzy nothing", &none).is_empty());
    }

    #[test]
    fn at_most_the_limit() {
        assert!(search("en", "window", &none).len() <= LIMIT);
    }
}
