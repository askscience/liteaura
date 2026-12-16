//! The local model learns which experts this user's chats use.
//!
//! A mixture-of-experts model like Qwen4 picks 8 of 256 experts per layer
//! for every token. Strata keeps as many as fit in VRAM (about 2,000 on an
//! 8 GB card) and the CPU computes the rest from RAM. Within a session its
//! adaptive cache follows the conversation, but every start (and with the
//! idle stop that is often) begins from the profile given with
//! `--expert-profile`: a neutral ranking unless something better is there.
//!
//! Here that something is built from the user's own use. The engine runs
//! with `--dump-routing <dir>/routing.trace`; every 30 s [`harvest`] reads
//! the records written since the last look, adds them to per-expert counts
//! that fade with a half-life of [`HALF_LIFE_TOKENS`], and rewrites
//! `<dir>/expert-profile.bin`: the most used (layer, expert) pairs first,
//! then the base ranking, then every other pair. The engine reads it at its
//! next start. Measured on a 5500M with ten chats learned and six other ones
//! asked: the first answer after a start found 84.5% of its experts in VRAM
//! instead of 76% and was about 5% faster; later answers were even, the
//! adaptive cache having caught up.
//!
//! Only expert numbers are stored, never text. The trace format is the
//! engine's: per token and layer `i32 layer, i32 k, k × i32 id, k × f32
//! weight`. The profile is Strata's `STRP` v1: magic, `u32 version, layers,
//! experts, slots, ranked`, the ranked `(u16 layer, u16 expert)` pairs, then
//! per layer a slot table (`i32`, -1 for an unranked pair).
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Generated tokens after which an old count weighs half.
pub const HALF_LIFE_TOKENS: f64 = 50_000.0;
/// The profile changes only once this many tokens were learned.
pub const MIN_TOKENS: f64 = 1_000.0;
const MAX_K: i32 = 64;

pub const TRACE: &str = "routing.trace";
pub const PROFILE: &str = "expert-profile.bin";
const BASE: &str = "base.bin";
const COUNTS: &str = "counts.bin";
const STATE: &str = "state.json";

#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub layers: usize,
    pub experts: usize,
    pub ranked: Vec<(u16, u16)>,
}

pub fn read_profile(path: &Path) -> Result<Profile, String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let u32_at = |o: usize| {
        b.get(o..o + 4)
            .map(|s| u32::from_le_bytes(s.try_into().unwrap()) as usize)
    };
    if b.get(..4) != Some(b"STRP".as_slice()) {
        return Err(format!("{}: not a Strata expert profile", path.display()));
    }
    let (layers, experts, n) = match (u32_at(8), u32_at(12), u32_at(20)) {
        (Some(l), Some(e), Some(n)) if l > 0 && e > 0 && n <= l * e => (l, e, n),
        _ => return Err(format!("{}: a damaged expert profile", path.display())),
    };
    if b.len() < 24 + 4 * n {
        return Err(format!("{}: a damaged expert profile", path.display()));
    }
    let ranked = (0..n)
        .map(|i| {
            let o = 24 + 4 * i;
            (
                u16::from_le_bytes([b[o], b[o + 1]]),
                u16::from_le_bytes([b[o + 2], b[o + 3]]),
            )
        })
        .collect();
    Ok(Profile {
        layers,
        experts,
        ranked,
    })
}

pub fn profile_bytes(p: &Profile) -> Vec<u8> {
    let mut table = vec![-1i32; p.layers * p.experts];
    for (slot, &(l, e)) in p.ranked.iter().enumerate() {
        table[l as usize * p.experts + e as usize] = slot as i32;
    }
    let n = p.ranked.len() as u32;
    let mut b = Vec::with_capacity(24 + 4 * p.ranked.len() + 4 * table.len());
    b.extend_from_slice(b"STRP");
    for v in [1, p.layers as u32, p.experts as u32, n, n] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for &(l, e) in &p.ranked {
        b.extend_from_slice(&l.to_le_bytes());
        b.extend_from_slice(&e.to_le_bytes());
    }
    for v in table {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

/// The pairs with a count, most used first (ties by layer, then expert),
/// then the base's order, then every pair left (expert-major), as Strata's
/// `make_profile.py --reorder` ranks them.
pub fn rank(counts: &[f64], base: &Profile) -> Profile {
    let (layers, experts) = (base.layers, base.experts);
    let mut seen = vec![false; layers * experts];
    let mut ranked = Vec::with_capacity(layers * experts);
    let mut take = |l: usize, e: usize, ranked: &mut Vec<(u16, u16)>| {
        if l < layers && e < experts && !seen[l * experts + e] {
            seen[l * experts + e] = true;
            ranked.push((l as u16, e as u16));
        }
    };
    let mut used: Vec<usize> = (0..counts.len().min(layers * experts))
        .filter(|&i| counts[i] > 0.0)
        .collect();
    used.sort_by(|&a, &b| counts[b].total_cmp(&counts[a]).then(a.cmp(&b)));
    for i in used {
        take(i / experts, i % experts, &mut ranked);
    }
    for &(l, e) in &base.ranked {
        take(l as usize, e as usize, &mut ranked);
    }
    for e in 0..experts {
        for l in 0..layers {
            take(l, e, &mut ranked);
        }
    }
    Profile {
        layers,
        experts,
        ranked,
    }
}

/// Adds the complete records in `bytes` to `counts`; returns the bytes used
/// and the records counted. A damaged record ends the read (`None` bytes
/// used: skip the rest).
fn count_records(
    bytes: &[u8],
    counts: &mut [f64],
    layers: usize,
    experts: usize,
) -> (Option<usize>, u64) {
    let (mut off, mut records) = (0usize, 0u64);
    let i32_at = |o: usize| i32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    while off + 8 <= bytes.len() {
        let (layer, k) = (i32_at(off), i32_at(off + 4));
        if layer < 0 || layer as usize >= layers || !(1..=MAX_K).contains(&k) {
            return (None, records);
        }
        let len = 8 + 8 * k as usize;
        if off + len > bytes.len() {
            break;
        }
        for j in 0..k as usize {
            let e = i32_at(off + 8 + 4 * j);
            if e >= 0 && (e as usize) < experts {
                counts[layer as usize * experts + e as usize] += 1.0;
            }
        }
        off += len;
        records += 1;
    }
    (Some(off), records)
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct State {
    /// Start time (`/proc/<pid>/stat` field 22) of the engine that wrote the
    /// trace when it was last read; a different one restarted the file.
    engine_start: u64,
    /// Bytes of the trace already counted.
    offset: u64,
    /// Tokens learned, faded like the counts.
    tokens: f64,
}

pub fn trace_path(dir: &Path) -> PathBuf {
    dir.join(TRACE)
}
pub fn profile_path(dir: &Path) -> PathBuf {
    dir.join(PROFILE)
}

/// Make `dir` ready for an engine start: the base ranking kept as
/// `base.bin`, and a profile to read (the base until something is learned).
/// A base of another shape (another model) starts the learning over.
pub fn prepare(dir: &Path, base: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let new = read_profile(base)?;
    let kept = read_profile(&dir.join(BASE)).ok();
    if kept.as_ref().map(|k| (k.layers, k.experts)) != Some((new.layers, new.experts)) {
        for f in [COUNTS, STATE, PROFILE] {
            let _ = std::fs::remove_file(dir.join(f));
        }
    }
    if kept.as_ref() != Some(&new) {
        write_atomic(&dir.join(BASE), &profile_bytes(&new))?;
    }
    if read_profile(&profile_path(dir)).is_err() {
        write_atomic(&profile_path(dir), &profile_bytes(&new))?;
    }
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn load_counts(dir: &Path, n: usize) -> Vec<f64> {
    match std::fs::read(dir.join(COUNTS)) {
        Ok(b) if b.len() == n * 8 => b
            .chunks_exact(8)
            .map(|c| f64::from_le_bytes(c.try_into().unwrap()))
            .collect(),
        _ => vec![0.0; n],
    }
}

/// Start time of the running engine whose command line dumps to `trace`.
fn engine_writing(trace: &Path) -> Option<u64> {
    let want = trace.to_string_lossy();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let pid = entry.file_name();
        if !pid.to_string_lossy().bytes().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(cmd) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let args: Vec<&[u8]> = cmd.split(|&c| c == 0).collect();
        let hit = args
            .windows(2)
            .any(|w| w[0] == b"--dump-routing" && w[1] == want.as_bytes());
        if !hit {
            continue;
        }
        let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
        return stat
            .rsplit_once(')')?
            .1
            .split_whitespace()
            .nth(19)?
            .parse()
            .ok();
    }
    None
}

/// Count what the engine wrote since the last look and, once enough is
/// learned, rewrite the profile. `Ok(true)` when the profile changed.
pub fn harvest(dir: &Path) -> Result<bool, String> {
    let trace = trace_path(dir);
    if !trace.is_file() {
        return Ok(false);
    }
    harvest_with(dir, engine_writing(&trace))
}

/// [`harvest`] with the writing engine's start time given (`None`: none runs).
pub fn harvest_with(dir: &Path, engine: Option<u64>) -> Result<bool, String> {
    let trace = trace_path(dir);
    let base = read_profile(&dir.join(BASE))?;
    let n = base.layers * base.experts;
    let mut state: State = std::fs::read(dir.join(STATE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let len = std::fs::metadata(&trace).map(|m| m.len()).unwrap_or(0);
    // A new engine opened the trace afresh (it truncates on start).
    if engine.is_some_and(|s| s != state.engine_start) || len < state.offset {
        state.offset = 0;
    }
    if let Some(s) = engine {
        state.engine_start = s;
    }
    let mut fresh = vec![0.0; n];
    let mut records = 0;
    if len > state.offset {
        let mut f = std::fs::File::open(&trace).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(state.offset))
            .map_err(|e| e.to_string())?;
        let mut bytes = Vec::with_capacity((len - state.offset) as usize);
        f.take(len - state.offset)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let (used, r) = count_records(&bytes, &mut fresh, base.layers, base.experts);
        records = r;
        state.offset += used.unwrap_or(bytes.len()) as u64;
    }
    // Nothing writes any more and all is counted: free the disk.
    if engine.is_none() && state.offset >= len && len > 0 {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&trace);
        state.offset = 0;
    }
    let mut changed = false;
    if records > 0 {
        let tokens = records as f64 / base.layers as f64;
        let fade = 0.5f64.powf(tokens / HALF_LIFE_TOKENS);
        let mut counts = load_counts(dir, n);
        for (c, f) in counts.iter_mut().zip(&fresh) {
            *c = *c * fade + f;
        }
        state.tokens = state.tokens * fade + tokens;
        let bytes: Vec<u8> = counts.iter().flat_map(|c| c.to_le_bytes()).collect();
        write_atomic(&dir.join(COUNTS), &bytes)?;
        if state.tokens >= MIN_TOKENS {
            write_atomic(&profile_path(dir), &profile_bytes(&rank(&counts, &base)))?;
            changed = true;
        }
    }
    write_atomic(&dir.join(STATE), &serde_json::to_vec(&state).unwrap())?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn neutral(layers: usize, experts: usize) -> Profile {
        let ranked = (0..experts)
            .flat_map(|e| (0..layers).map(move |l| (l as u16, e as u16)))
            .collect();
        Profile {
            layers,
            experts,
            ranked,
        }
    }

    fn record(layer: i32, ids: &[i32]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&layer.to_le_bytes());
        b.extend_from_slice(&(ids.len() as i32).to_le_bytes());
        for i in ids {
            b.extend_from_slice(&i.to_le_bytes());
        }
        for _ in ids {
            b.extend_from_slice(&0.5f32.to_le_bytes());
        }
        b
    }

    fn setup(layers: usize, experts: usize) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join("neutral.bin");
        std::fs::write(&base, profile_bytes(&neutral(layers, experts))).unwrap();
        prepare(&t.path().join("learn"), &base).unwrap();
        t
    }

    #[test]
    fn a_profile_survives_a_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let p = neutral(40, 256);
        let path = t.path().join("p.bin");
        std::fs::write(&path, profile_bytes(&p)).unwrap();
        assert_eq!(read_profile(&path).unwrap(), p);
        // The size of the profiles Strata ships for Qwen4.
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 81_944);
    }

    #[test]
    fn used_pairs_come_first_then_the_base_then_the_rest() {
        let base = Profile {
            layers: 2,
            experts: 3,
            ranked: vec![(1, 2), (0, 0)],
        };
        let mut counts = vec![0.0; 6];
        counts[1 * 3 + 1] = 5.0; // (1,1)
        counts[0 * 3 + 2] = 5.0; // (0,2): tie, lower layer first
        counts[0 * 3 + 1] = 1.0; // (0,1)
        let r = rank(&counts, &base);
        assert_eq!(
            r.ranked,
            vec![(0, 2), (1, 1), (0, 1), (1, 2), (0, 0), (1, 0)]
        );
    }

    #[test]
    fn a_partial_record_waits_and_a_new_engine_starts_over() {
        let t = setup(2, 8);
        let dir = t.path().join("learn");
        let mut trace = Vec::new();
        for _ in 0..600 {
            trace.extend(record(0, &[3, 4]));
            trace.extend(record(1, &[5, 6]));
        }
        let half = record(1, &[7, 7]);
        trace.extend(&half[..10]);
        std::fs::write(trace_path(&dir), &trace).unwrap();
        // 1,200 records over 2 layers = 600 tokens: below MIN_TOKENS.
        assert!(!harvest_with(&dir, Some(42)).unwrap());
        let st: State = serde_json::from_slice(&std::fs::read(dir.join(STATE)).unwrap()).unwrap();
        assert_eq!(st.offset as usize, trace.len() - 10);
        // The rest of the record and more tokens from the same engine.
        let mut more = half[10..].to_vec();
        for _ in 0..600 {
            more.extend(record(0, &[3, 1]));
            more.extend(record(1, &[5, 0]));
        }
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(trace_path(&dir))
            .unwrap();
        std::io::Write::write_all(&mut f, &more).unwrap();
        assert!(harvest_with(&dir, Some(42)).unwrap());
        let p = read_profile(&profile_path(&dir)).unwrap();
        // (0,3) and (1,5) were routed 1,200 times, then (0,4) (1,6) (0,1) (1,0)...
        assert_eq!(&p.ranked[..2], &[(0, 3), (1, 5)]);
        assert_eq!(p.ranked.len(), 16);
        // A new engine truncated the file and wrote a little: read from 0.
        std::fs::write(trace_path(&dir), record(0, &[2, 2])).unwrap();
        harvest_with(&dir, Some(43)).unwrap();
        let counts = load_counts(&dir, 16);
        assert!(counts[2] >= 2.0 && counts[2] < 2.1, "{}", counts[2]);
        // Nothing runs any more: everything counted, the file is emptied.
        harvest_with(&dir, None).unwrap();
        assert_eq!(std::fs::metadata(trace_path(&dir)).unwrap().len(), 0);
    }

    #[test]
    fn old_counts_fade() {
        let t = setup(1, 4);
        let dir = t.path().join("learn");
        let tokens = HALF_LIFE_TOKENS as usize;
        let mut trace = Vec::new();
        for _ in 0..tokens {
            trace.extend(record(0, &[1]));
        }
        std::fs::write(trace_path(&dir), &trace).unwrap();
        harvest_with(&dir, None).unwrap();
        let mut trace = Vec::new();
        for _ in 0..tokens {
            trace.extend(record(0, &[2]));
        }
        std::fs::write(trace_path(&dir), &trace).unwrap();
        harvest_with(&dir, Some(7)).unwrap();
        let c = load_counts(&dir, 4);
        // One half-life later the old expert weighs half the new one.
        assert!((c[1] / c[2] - 0.5).abs() < 0.01, "{c:?}");
        assert_eq!(read_profile(&profile_path(&dir)).unwrap().ranked[0], (0, 2));
    }

    #[test]
    fn a_damaged_trace_is_skipped_and_another_model_starts_over() {
        let t = setup(2, 4);
        let dir = t.path().join("learn");
        let mut trace = record(0, &[1]);
        trace.extend((-1i32).to_le_bytes());
        trace.extend([0u8; 20]);
        std::fs::write(trace_path(&dir), &trace).unwrap();
        harvest_with(&dir, Some(1)).unwrap();
        let st: State = serde_json::from_slice(&std::fs::read(dir.join(STATE)).unwrap()).unwrap();
        assert_eq!(st.offset as usize, trace.len());
        assert_eq!(load_counts(&dir, 8)[1], 1.0);
        let other = t.path().join("other.bin");
        std::fs::write(&other, profile_bytes(&neutral(3, 4))).unwrap();
        prepare(&dir, &other).unwrap();
        assert!(!dir.join(COUNTS).exists());
        assert_eq!(read_profile(&profile_path(&dir)).unwrap().layers, 3);
    }

    /// `LEARN_TRACE=t.trace LEARN_BASE=base.bin LEARN_EXPECT=make_profile_out.bin
    /// cargo test --lib expert_learning -- --ignored`: the same bytes as
    /// `make_profile.py --reorder` on one trace.
    #[test]
    #[ignore]
    fn matches_make_profile() {
        let env = |k: &str| PathBuf::from(std::env::var(k).unwrap());
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("learn");
        prepare(&dir, &env("LEARN_BASE")).unwrap();
        std::fs::copy(env("LEARN_TRACE"), trace_path(&dir)).unwrap();
        assert!(harvest_with(&dir, None).unwrap());
        assert!(
            std::fs::read(profile_path(&dir)).unwrap()
                == std::fs::read(env("LEARN_EXPECT")).unwrap()
        );
    }

    /// `LEARN_DIR=~/.local/share/liteaura/strata/learn cargo test --lib
    /// expert_learning -- --ignored harvest_live`: one look at a real folder.
    #[test]
    #[ignore]
    fn harvest_live() {
        let dir = PathBuf::from(std::env::var("LEARN_DIR").unwrap());
        let changed = harvest(&dir).unwrap();
        let st: State = serde_json::from_slice(&std::fs::read(dir.join(STATE)).unwrap()).unwrap();
        println!(
            "changed {changed}, {st:?}, trace {} bytes",
            std::fs::metadata(trace_path(&dir))
                .map(|m| m.len())
                .unwrap_or(0)
        );
    }
}
