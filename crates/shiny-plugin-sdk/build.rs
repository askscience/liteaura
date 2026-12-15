//! Computes `SHINY_PLUGIN_ABI`, the fingerprint the host and an in-process
//! (cdylib) plugin must share before the host calls into the plugin.
//!
//! Rust has no stable ABI: the trait objects, `ActionOutcome`, `ToolRequest`
//! and every dependency type crossing `dlopen` are laid out by the compiler
//! from this crate's source, the workspace's dependency versions and the
//! compiler itself. A plugin built against an older SDK still loads, and its
//! first tool call reads the host's structs with the old layout: corrupt
//! results, then a segfault that takes the whole server down. The fingerprint
//! hashes exactly those inputs, so a mismatch is refused at load time instead.
use std::path::{Path, PathBuf};

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash ^= u64::from(*b);
        *hash = hash.wrapping_mul(0x100_0000_01b3);
    }
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

    let mut sources = Vec::new();
    files(&manifest.join("src"), &mut sources);
    sources.sort();
    for path in &sources {
        fnv(
            &mut hash,
            path.strip_prefix(&manifest)
                .unwrap_or(path)
                .to_string_lossy()
                .as_bytes(),
        );
        fnv(&mut hash, &std::fs::read(path).unwrap_or_default());
    }
    println!("cargo:rerun-if-changed=src");

    // The workspace lock pins every dependency whose types cross the boundary.
    let lock = manifest.join("../../Cargo.lock");
    if let Ok(bytes) = std::fs::read(&lock) {
        fnv(&mut hash, &bytes);
        println!("cargo:rerun-if-changed={}", lock.display());
    }

    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    if let Ok(out) = std::process::Command::new(rustc).arg("-vV").output() {
        fnv(&mut hash, &out.stdout);
    }
    fnv(
        &mut hash,
        std::env::var("TARGET").unwrap_or_default().as_bytes(),
    );

    println!("cargo:rustc-env=SHINY_PLUGIN_ABI={hash:016x}");
}
