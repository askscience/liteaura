//! The sources of a plugin from the store, fetched from the public repository
//! so the assistant can change its engine too, not only its window.
//!
//! Only what the plugin needs is downloaded: its own folder (without the store
//! page and the docs) and the repository crates it depends on that the SDK
//! bundle does not already hold. The SDK itself comes from the bundle on this
//! machine, the one of the server that will run the plugin, as for a plugin
//! the assistant creates.
//!
//! Which commit: the `source.json` the publication writes next to the
//! manifest; for a plugin published before that, the commit that raised
//! `plugin.toml` to the installed version.

use std::collections::{BTreeSet, VecDeque};
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

/// Written by `scripts/stage-plugin.sh` next to a published plugin's manifest.
pub const SOURCE_FILE: &str = "source.json";
const DEFAULT_REPO: &str = "askscience/liteaura";
/// Overridable for tests: the GitHub API and the raw file host.
const API_ENV: &str = "SHINY_PLUGIN_SOURCE_API";
const RAW_ENV: &str = "SHINY_PLUGIN_SOURCE_RAW";
const API: &str = "https://api.github.com";
const RAW: &str = "https://raw.githubusercontent.com";
/// Crates the SDK bundle holds: taken from there, never downloaded.
const BUNDLED: &[&str] = &["shiny-plugin-sdk", "shiny-plugin-protocol"];
/// Parts of a plugin's folder that are not its sources.
const SKIPPED_DIRS: &[&str] = &["store", "docs", "target"];
/// Limits: one file, and the whole download.
const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_TOTAL: u64 = 40 * 1024 * 1024;
/// Commits of `plugin.toml` looked at to find the installed version's.
const MAX_HISTORY: usize = 40;
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Where a published plugin was built from.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Origin {
    pub repo: String,
    pub commit: String,
    pub path: String,
}

impl Origin {
    fn valid(&self) -> bool {
        valid_repo(&self.repo) && valid_commit(&self.commit) && valid_folder(&self.path)
    }
}

fn valid_commit(text: &str) -> bool {
    text.len() == 40 && text.chars().all(|c| c.is_ascii_hexdigit())
}

fn valid_repo(text: &str) -> bool {
    let mut parts = text.split('/');
    let ok = |part: Option<&str>| {
        part.is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)))
    };
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

fn valid_folder(text: &str) -> bool {
    !text.is_empty() && text.split('/').all(|part| !part.is_empty() && part != ".." && part != ".")
}

/// The `source.json` of an installed plugin, when it has a valid one.
pub fn read_origin(installed: &Path) -> Option<Origin> {
    let text = std::fs::read_to_string(installed.join(SOURCE_FILE)).ok()?;
    let origin: Origin = serde_json::from_str(&text).ok()?;
    origin.valid().then_some(origin)
}

/// What was downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub commit: String,
    pub files: usize,
    pub bytes: u64,
}

fn base(env: &str, default: &str) -> String {
    std::env::var(env).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.into()).trim_end_matches('/').to_string()
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent("LiteAura plugin builder")
        .build()
        .map_err(|e| e.to_string())
}

async fn get(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let response = client.get(url).send().await.map_err(|e| format!("could not reach {url}: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{url} answered {status}"));
    }
    Ok(response.bytes().await.map_err(|e| e.to_string())?.to_vec())
}

/// The version in a manifest's text.
fn manifest_version(text: &str) -> Option<String> {
    let table: toml::Value = toml::from_str(text).ok()?;
    table.get("version")?.as_str().map(str::to_string)
}

/// Among commits of `plugin.toml`, newest first, with the version each one
/// set: the commit that raised it to `version` (the oldest of the newest run
/// of commits at that version).
fn bump_commit(history: &[(String, Option<String>)], version: &str) -> Option<String> {
    let mut found = None;
    for (commit, at) in history {
        if at.as_deref() == Some(version) {
            found = Some(commit.clone());
        } else if found.is_some() {
            break;
        }
    }
    found
}

/// The commit a plugin published without `source.json` was built from.
async fn find_origin(client: &reqwest::Client, name: &str, version: &str) -> Result<Origin, String> {
    let api = base(API_ENV, API);
    let raw = base(RAW_ENV, RAW);
    let path = format!("plugins/{name}");
    let url = format!("{api}/repos/{DEFAULT_REPO}/commits?path={path}/plugin.toml&per_page={MAX_HISTORY}");
    let list: Value = serde_json::from_slice(&get(client, &url).await?).map_err(|e| e.to_string())?;
    let commits: Vec<String> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("sha")?.as_str().map(str::to_string))
        .filter(|sha| valid_commit(sha))
        .collect();
    let mut history = Vec::new();
    for commit in commits {
        let text = get(client, &format!("{raw}/{DEFAULT_REPO}/{commit}/{path}/plugin.toml")).await?;
        let at = manifest_version(&String::from_utf8_lossy(&text));
        let matches = at.as_deref() == Some(version);
        history.push((commit, at));
        // Past the run of commits at this version: the bump is known.
        if !matches && history.iter().any(|(_, v)| v.as_deref() == Some(version)) {
            break;
        }
    }
    let commit = bump_commit(&history, version)
        .ok_or_else(|| format!("no commit of {path}/plugin.toml has version {version}"))?;
    Ok(Origin { repo: DEFAULT_REPO.into(), commit, path })
}

/// The paths a manifest's `path = "..."` dependencies point to.
fn path_deps(cargo_toml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = cargo_toml;
    while let Some(at) = rest.find("path = \"") {
        rest = &rest[at + 8..];
        if let Some(end) = rest.find('"') {
            out.push(rest[..end].to_string());
            rest = &rest[end..];
        }
    }
    out
}

/// The repository crate a dependency path names, seen from a plugin folder
/// (`../../crates/x`) or from a crate (`../x`).
fn crate_of(dep: &str, from_crate: bool) -> Option<String> {
    let name = if from_crate { dep.strip_prefix("../")? } else { dep.strip_prefix("../../crates/")? };
    let name = name.trim_end_matches('/');
    (!name.is_empty() && !name.contains('/') && name != "..").then(|| name.to_string())
}

/// The plugin's manifest, pointed at this workspace: bundled crates at the
/// SDK bundle, the other repository crates under `crates/`, the vendored ones
/// at the bundle's `vendor/`; built on its own, with the repository's patches.
fn rewrite_plugin_manifest(text: &str, sdk: &str, root_patches: &str) -> String {
    let mut out = text.to_string();
    for name in BUNDLED {
        out = out.replace(&format!("\"../../crates/{name}\""), &format!("\"{sdk}/crates/{name}\""));
    }
    out = out.replace("\"../../crates/", "\"crates/");
    out = out.replace("\"../../vendor/", &format!("\"{sdk}/vendor/"));
    if !out.lines().any(|line| line.trim() == "[workspace]") {
        out.push_str("\n# Built on its own: this directory is not part of another workspace.\n[workspace]\n");
    }
    if !out.contains("[patch.crates-io]") && !root_patches.trim().is_empty() {
        out.push_str("\n[patch.crates-io]\n");
        out.push_str(root_patches.trim_end());
        out.push('\n');
    }
    out
}

/// A repository crate's manifest, pointed at the bundle for the crates and the
/// vendored code it holds.
fn rewrite_crate_manifest(text: &str, sdk: &str) -> String {
    let mut out = text.to_string();
    for name in BUNDLED {
        out = out.replace(&format!("\"../{name}\""), &format!("\"{sdk}/crates/{name}\""));
    }
    out.replace("\"../../vendor/", &format!("\"{sdk}/vendor/"))
}

/// Every package name the lock file says `root` depends on, itself included.
fn lock_closure(lock: &str, root: &str) -> BTreeSet<String> {
    let Ok(table) = toml::from_str::<toml::Value>(lock) else {
        return BTreeSet::new();
    };
    let packages = table.get("package").and_then(toml::Value::as_array).cloned().unwrap_or_default();
    let deps_of = |name: &str| -> Vec<String> {
        packages
            .iter()
            .filter(|p| p.get("name").and_then(toml::Value::as_str) == Some(name))
            .flat_map(|p| p.get("dependencies").and_then(toml::Value::as_array).cloned().unwrap_or_default())
            .filter_map(|d| d.as_str().and_then(|d| d.split_whitespace().next()).map(str::to_string))
            .collect()
    };
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::from([root.to_string()]);
    while let Some(name) = queue.pop_front() {
        if seen.insert(name.clone()) {
            queue.extend(deps_of(&name));
        }
    }
    seen
}

/// The package name in a manifest.
fn package_name(cargo_toml: &str) -> Option<String> {
    let table: toml::Value = toml::from_str(cargo_toml).ok()?;
    table.get("package")?.get("name")?.as_str().map(str::to_string)
}

/// The `[patch.crates-io]` entries of the repository's manifest that this
/// plugin needs (`used`, from the lock file) and that make sense outside the
/// repository: git sources as they are, the vendored path ones at the bundle.
/// An unused git patch is dropped: cargo would clone its repository anyway.
fn root_patches(root_toml: &str, sdk: &str, used: &BTreeSet<String>) -> String {
    let mut inside = false;
    let mut lines = Vec::new();
    for line in root_toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == "[patch.crates-io]";
            continue;
        }
        if !inside || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let key = trimmed.split('=').next().unwrap_or_default().trim().trim_matches('"');
        if !used.contains(key) {
            continue;
        }
        if trimmed.contains("path = \"vendor/") {
            lines.push(trimmed.replace("path = \"vendor/", &format!("path = \"{sdk}/vendor/")));
        } else if !trimmed.contains("path = ") {
            lines.push(trimmed.to_string());
        }
    }
    lines.join("\n")
}

/// Whether a file under a plugin's folder is part of its sources.
fn wanted_in_plugin(relative: &str) -> bool {
    let first = relative.split('/').next().unwrap_or_default();
    !SKIPPED_DIRS.contains(&first) && !relative.split('/').any(|part| part.starts_with('.'))
}

fn wanted_in_crate(relative: &str) -> bool {
    let first = relative.split('/').next().unwrap_or_default();
    !matches!(first, "target" | "docs" | "benches") && !relative.split('/').any(|part| part.starts_with('.'))
}

/// One file of the repository tree.
struct Blob {
    path: String,
    size: u64,
}

/// Download the sources of `name` (installed at `installed`, version
/// `version`) into `workspace_dir`. Files already there (the window, skill
/// and manifest copied from the installed plugin, or the user's own changes)
/// are kept: only what is missing is written.
pub async fn fetch_into(
    workspace_dir: &Path,
    name: &str,
    installed: &Path,
    version: &str,
    sdk_root: &Path,
) -> Result<Fetched, String> {
    let client = client()?;
    let origin = match read_origin(installed) {
        Some(origin) => origin,
        None => find_origin(&client, name, version).await?,
    };
    let api = base(API_ENV, API);
    let raw = base(RAW_ENV, RAW);
    let tree_url = format!("{api}/repos/{}/git/trees/{}?recursive=1", origin.repo, origin.commit);
    let tree: Value = serde_json::from_slice(&get(&client, &tree_url).await?).map_err(|e| e.to_string())?;
    if tree.get("truncated").and_then(Value::as_bool) == Some(true) {
        return Err("the repository listing came back incomplete".into());
    }
    let blobs: Vec<Blob> = tree
        .get("tree")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("blob"))
        .filter_map(|item| {
            Some(Blob { path: item.get("path")?.as_str()?.to_string(), size: item.get("size")?.as_u64().unwrap_or(0) })
        })
        .collect();
    let sdk = sdk_root.to_string_lossy().into_owned();
    let file_url = |path: &str| format!("{raw}/{}/{}/{path}", origin.repo, origin.commit);

    // What to download, as (repository path, workspace path).
    let plugin_prefix = format!("{}/", origin.path.trim_end_matches('/'));
    let mut wanted: Vec<(String, String)> = blobs
        .iter()
        .filter_map(|blob| {
            let relative = blob.path.strip_prefix(&plugin_prefix)?;
            wanted_in_plugin(relative).then(|| (blob.path.clone(), relative.to_string()))
        })
        .collect();
    if !wanted.iter().any(|(_, relative)| relative == "Cargo.toml") {
        return Err(format!("{} has no Cargo.toml at commit {}: it is not a Rust plugin", origin.path, origin.commit));
    }

    // The repository crates the plugin uses, and theirs in turn.
    let plugin_toml = String::from_utf8_lossy(&get(&client, &file_url(&format!("{plugin_prefix}Cargo.toml"))).await?)
        .into_owned();
    let mut queue: VecDeque<String> = path_deps(&plugin_toml).iter().filter_map(|d| crate_of(d, false)).collect();
    let mut crates = BTreeSet::new();
    while let Some(krate) = queue.pop_front() {
        if BUNDLED.contains(&krate.as_str()) || !crates.insert(krate.clone()) {
            continue;
        }
        let prefix = format!("crates/{krate}/");
        let text = get(&client, &file_url(&format!("{prefix}Cargo.toml"))).await?;
        queue.extend(path_deps(&String::from_utf8_lossy(&text)).iter().filter_map(|d| crate_of(d, true)));
        wanted.extend(blobs.iter().filter_map(|blob| {
            let relative = blob.path.strip_prefix(&prefix)?;
            wanted_in_crate(relative).then(|| (blob.path.clone(), format!("{prefix}{relative}")))
        }));
    }

    // The versions the plugin was published with, and from them the patches
    // it needs.
    let lock = get(&client, &file_url("Cargo.lock")).await.unwrap_or_default();
    let used = package_name(&plugin_toml)
        .map(|name| lock_closure(&String::from_utf8_lossy(&lock), &name))
        .unwrap_or_default();
    let root = get(&client, &file_url("Cargo.toml")).await.unwrap_or_default();
    let patches = root_patches(&String::from_utf8_lossy(&root), &sdk, &used);

    let sizes: std::collections::HashMap<&str, u64> = blobs.iter().map(|b| (b.path.as_str(), b.size)).collect();
    let mut total = 0u64;
    let mut files = 0usize;
    for (repo_path, relative) in &wanted {
        let destination = workspace_dir.join(relative);
        if destination.exists() {
            continue;
        }
        let size = sizes.get(repo_path.as_str()).copied().unwrap_or(0);
        if size > MAX_FILE {
            continue;
        }
        total += size;
        if total > MAX_TOTAL {
            return Err(format!("the sources of {name} are larger than {} MB", MAX_TOTAL / (1024 * 1024)));
        }
        let mut bytes = get(&client, &file_url(repo_path)).await?;
        if relative == "Cargo.toml" {
            bytes = rewrite_plugin_manifest(&String::from_utf8_lossy(&bytes), &sdk, &patches).into_bytes();
        } else if relative.starts_with("crates/") && relative.ends_with("/Cargo.toml") && relative.matches('/').count() == 2 {
            bytes = rewrite_crate_manifest(&String::from_utf8_lossy(&bytes), &sdk).into_bytes();
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&destination, &bytes).map_err(|e| e.to_string())?;
        files += 1;
    }
    // The build then fetches as little as it can.
    let lock_path = workspace_dir.join("Cargo.lock");
    if !lock_path.exists() && !lock.is_empty() {
        std::fs::write(&lock_path, &lock).map_err(|e| e.to_string())?;
    }
    Ok(Fetched { commit: origin.commit, files, bytes: total })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bump_commit_is_the_oldest_of_the_newest_run_at_that_version() {
        let h = |v: &[(&str, &str)]| v.iter().map(|(c, v)| (c.to_string(), Some(v.to_string()))).collect::<Vec<_>>();
        let history = h(&[("e", "0.3.7"), ("d", "0.3.6"), ("c", "0.3.6"), ("b", "0.3.5"), ("a", "0.3.6")]);
        assert_eq!(bump_commit(&history, "0.3.6").as_deref(), Some("c"));
        assert_eq!(bump_commit(&history, "0.3.7").as_deref(), Some("e"));
        assert_eq!(bump_commit(&history, "0.1.0"), None);
    }

    #[test]
    fn dependencies_point_at_the_bundle_or_the_workspace() {
        let plugin = "[package]\nname = \"x\"\n\n[dependencies]\nshiny-plugin-sdk = { path = \"../../crates/shiny-plugin-sdk\" }\nshiny-filter = { path = \"../../crates/shiny-filter\" }\n";
        let out = rewrite_plugin_manifest(plugin, "/sdk", "libsqlite3-sys = { path = \"/sdk/vendor/libsqlite3-sys\" }");
        assert!(out.contains("path = \"/sdk/crates/shiny-plugin-sdk\""), "{out}");
        assert!(out.contains("path = \"crates/shiny-filter\""), "{out}");
        assert!(out.contains("\n[workspace]\n"));
        assert!(out.contains("[patch.crates-io]\nlibsqlite3-sys = { path = \"/sdk/vendor/libsqlite3-sys\" }"));

        let krate = "[dependencies]\nshiny-plugin-sdk = { path = \"../shiny-plugin-sdk\" }\ncore = { path = \"../shiny-filter-core\" }\n";
        let out = rewrite_crate_manifest(krate, "/sdk");
        assert!(out.contains("\"/sdk/crates/shiny-plugin-sdk\"") && out.contains("\"../shiny-filter-core\""), "{out}");
    }

    #[test]
    fn only_the_patches_that_make_sense_outside_the_repository_are_kept() {
        let root = "[workspace]\nmembers = []\n\n[patch.crates-io]\n# comment\nlibsqlite3-sys = { path = \"vendor/libsqlite3-sys\" }\nhayro = { git = \"https://example.org/x\", rev = \"abc\" }\nkrilla = { git = \"https://example.org/k\" }\nlocal = { path = \"crates/local\" }\n\n[profile.release]\nlto = \"thin\"\n";
        let lock = "version = 4\n\n[[package]]\nname = \"plug\"\nversion = \"0.1.0\"\ndependencies = [\"sdk\", \"hayro 0.2.0\", \"local\"]\n\n[[package]]\nname = \"sdk\"\nversion = \"0.1.0\"\ndependencies = [\"libsqlite3-sys\"]\n\n[[package]]\nname = \"krilla\"\nversion = \"1.0.0\"\n";
        let used = lock_closure(lock, "plug");
        assert!(used.contains("hayro") && used.contains("libsqlite3-sys") && !used.contains("krilla"), "{used:?}");
        let patches = root_patches(root, "/sdk", &used);
        assert_eq!(
            patches,
            "libsqlite3-sys = { path = \"/sdk/vendor/libsqlite3-sys\" }\nhayro = { git = \"https://example.org/x\", rev = \"abc\" }"
        );
    }

    #[test]
    fn crates_are_found_from_a_plugin_and_from_a_crate() {
        let deps = path_deps("a = { path = \"../../crates/shiny-osm\" }\nb = { path = \"../shiny-dsp\" }\n");
        assert_eq!(deps, vec!["../../crates/shiny-osm", "../shiny-dsp"]);
        assert_eq!(crate_of(&deps[0], false).as_deref(), Some("shiny-osm"));
        assert_eq!(crate_of(&deps[1], true).as_deref(), Some("shiny-dsp"));
        assert_eq!(crate_of("../../vendor/x", false), None);
        assert!(wanted_in_plugin("src/lib.rs") && !wanted_in_plugin("store/changes.json") && !wanted_in_plugin("docs/a.md"));
    }

    /// Downloads from GitHub: `cargo test -- --ignored live_sources`, with
    /// `LIVE_SOURCES_OUT` naming a directory to keep the result in.
    #[tokio::test]
    #[ignore]
    async fn live_sources() {
        let out = std::path::PathBuf::from(std::env::var("LIVE_SOURCES_OUT").expect("LIVE_SOURCES_OUT"));
        let name = std::env::var("LIVE_SOURCES_PLUGIN").unwrap_or_else(|_| "browser".into());
        let version = std::env::var("LIVE_SOURCES_VERSION").expect("LIVE_SOURCES_VERSION");
        let sdk = std::env::current_dir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let done = fetch_into(&out, &name, empty.path(), &version, &sdk).await.unwrap();
        eprintln!("{done:?}");
        assert!(out.join("Cargo.toml").is_file() && out.join("src").is_dir());
    }

    #[test]
    fn an_origin_names_a_real_commit_and_folder() {
        let dir = tempfile::tempdir().unwrap();
        let good = r#"{"repo":"askscience/liteaura","commit":"0123456789abcdef0123456789abcdef01234567","path":"plugins/browser"}"#;
        std::fs::write(dir.path().join(SOURCE_FILE), good).unwrap();
        assert_eq!(read_origin(dir.path()).unwrap().path, "plugins/browser");
        let bad = r#"{"repo":"askscience/liteaura","commit":"0123456789abcdef0123456789abcdef01234567","path":"../etc"}"#;
        std::fs::write(dir.path().join(SOURCE_FILE), bad).unwrap();
        assert_eq!(read_origin(dir.path()), None);
    }
}
