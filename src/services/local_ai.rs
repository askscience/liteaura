//! The local assistant: Qwen4-35B-A3B on an AMD RDNA1 GPU through Strata.
//!
//! The engine comes in the `liteaura-strata-rdna1` package (built by
//! `scripts/build-strata-deb.sh`, installed under `/usr/lib/liteaura-strata`).
//! The model does not: this module downloads Unsloth's UD-Q4_K_M GGUF from
//! Hugging Face (two files, pinned revision, SHA-256 checked, resumable),
//! converts it with Strata's own tools (byte slices, nothing re-quantized)
//! and writes the engine config with the settings that work on an 8 GB
//! RDNA1 card. Files the user already has (a hand-made Strata setup, a
//! downloaded GGUF) are reused instead of downloaded again.
//!
//! The API server runs as a user service (`liteaura-strata`, low CPU and
//! I/O priority, a memory cap from the machine's RAM). It starts on demand,
//! when an AI request goes to its endpoint, and starts *unloaded*: the model
//! loads with the first request and unloads after the idle time the user
//! sets, giving back RAM and VRAM; the next request loads it again.
//!
//! Everything runs as the session user: the model lives in the user's data
//! folder, and only installing the package asks for the administrator
//! password (piped to `sudo -S`, never stored).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Where the API listens. Not 8090/8095, Strata's own defaults, so a
/// Strata the user starts by hand does not collide with this one.
pub const PORT: u16 = 8092;
pub const MODEL_NAME: &str = "qwen4-35b-a3b";
pub const PROFILE_NAME: &str = "Qwen4 · local (Strata)";
pub const PACKAGE: &str = "liteaura-strata-rdna1";
const UNIT: &str = "liteaura-strata";
/// The installer writes `LITEAURA_LOCAL_AI=strata` into `/etc/default/liteaura`
/// when the user ticked the local assistant: Settings then offers it first.
const INSTALLER_ENV: &str = "LITEAURA_LOCAL_AI";

/// Hugging Face: Unsloth's GGUF of Qwen4-35B-A3B (Apache-2.0), at a fixed
/// revision so the checksums below hold.
const HF_BASE: &str =
    "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-Q4_K_M";

/// One file to fetch.
#[derive(Debug, Clone)]
pub struct Shard {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

fn shards() -> Vec<Shard> {
    vec![
        Shard {
            name: "Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf".into(),
            size: 23_664_328_800,
            sha256: "d37d19099ff3c2eebc58c0bea9e0919fb4a1a4697d61e6081660762489b5f433".into(),
        },
        Shard {
            name: "Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf".into(),
            size: 11_520_258_240,
            sha256: "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4".into(),
        },
    ]
}

/// The converted model: the 40-block trunk view of shard 1 (a byte slice of
/// it, so its size is fixed), the pack and the expert profile.
const TRUNK: &str = "qwen4-35b-a3b-trunk40.gguf";
const TRUNK_SIZE: u64 = 23_070_448_768;
const PACK: &str = "pack-trunk40";
const PROFILE: &str = "expert-profile.bin";
const CONFIG: &str = "strata-qwen4.json";

/// Room the download and conversion need at most (both shards and the trunk
/// view at once), and what stays once shard 1 is deleted.
const PEAK_BYTES: u64 = 59_000_000_000;
const FINAL_BYTES: u64 = 35_500_000_000;
const MIN_VRAM: u64 = 7_500_000_000;
const MIN_RAM: u64 = 23 * (1 << 30);

/// Paths and sources, from the environment (tests build their own).
#[derive(Debug, Clone)]
pub struct Ctx {
    /// The package's folder (`bin/strata`, `terminal/`).
    pub install: PathBuf,
    pub python: PathBuf,
    /// The user's model folder.
    pub data: PathBuf,
    /// Where the shards are downloaded from (`<base>/<name>`).
    pub hf_base: String,
    pub shards: Vec<Shard>,
    /// Folders searched for files the user already has.
    pub import_dirs: Vec<PathBuf>,
    pub sys_root: PathBuf,
}

impl Ctx {
    pub fn from_env() -> Self {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let home = env("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        let data = env("LITEAURA_STRATA_DATA").map(PathBuf::from).unwrap_or_else(|| {
            env("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share"))
                .join("liteaura/strata")
        });
        let mut import_dirs: Vec<PathBuf> = env("LITEAURA_STRATA_IMPORT")
            .map(|v| v.split(':').map(PathBuf::from).collect())
            .unwrap_or_default();
        import_dirs.extend([
            home.join("strata/models/qwen4"),
            home.join("bitty-engine/models/qwen4"),
            home.join("Downloads"),
            home.join("models"),
        ]);
        Ctx {
            install: env("LITEAURA_STRATA_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/usr/lib/liteaura-strata")),
            python: env("LITEAURA_STRATA_PYTHON").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/usr/bin/python3")),
            data,
            hf_base: env("LITEAURA_STRATA_HF").unwrap_or_else(|| HF_BASE.to_string()),
            shards: shards(),
            import_dirs,
            sys_root: env("LITEAURA_SYS_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")),
        }
    }

    fn engine(&self) -> PathBuf {
        self.install.join("bin/strata")
    }
    fn terminal(&self) -> PathBuf {
        self.install.join("terminal")
    }
    fn model_dir(&self) -> PathBuf {
        self.data.join("qwen4")
    }
    fn config(&self) -> PathBuf {
        self.data.join(CONFIG)
    }
    fn settings_file(&self) -> PathBuf {
        self.data.join("settings.json")
    }
    /// Where the engine's routing is learned (`services::expert_learning`).
    pub fn learn_dir(&self) -> PathBuf {
        self.data.join("learn")
    }
    pub fn package_installed(&self) -> bool {
        self.engine().is_file() && self.terminal().join("serve/server.py").is_file()
    }
    /// Shard 2 stays as it is (the engine reads its PLE table); the trunk
    /// view, pack and profile come from shard 1.
    pub fn model_ready(&self) -> bool {
        let m = self.model_dir();
        let ple = self.shards.last().map(|s| m.join(&s.name));
        file_len(&m.join(TRUNK)) == Some(self.trunk_size())
            && m.join(PACK).join("index.txt").is_file()
            && m.join(PROFILE).is_file()
            && ple.is_some_and(|p| file_len(&p) == self.shards.last().map(|s| s.size))
    }
    fn trunk_size(&self) -> u64 {
        // Tests use tiny shards: their trunk is whatever the tool wrote.
        if self.shards.first().is_some_and(|s| s.size == 23_664_328_800) {
            TRUNK_SIZE
        } else {
            file_len(&self.model_dir().join(TRUNK)).unwrap_or(u64::MAX)
        }
    }
}

fn file_len(p: &Path) -> Option<u64> {
    std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len())
}

/* ── hardware ─────────────────────────────────────────────────── */

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Gpu {
    pub name: String,
    /// `gfx1012` and the like.
    pub gfx: String,
    pub vram: u64,
    /// The GPU's number among ROCm's devices (`ROCR_VISIBLE_DEVICES`).
    pub index: usize,
    /// The override ROCm needs to run gfx1010 code on it.
    pub hsa_override: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hardware {
    pub gpu: Option<Gpu>,
    pub ram: u64,
    pub disk_free: u64,
    /// Every reason it cannot run here (empty: it can).
    pub problems: Vec<String>,
    /// Things that work but slower than on the reference machine.
    pub warnings: Vec<String>,
}

fn prop(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        (it.next() == Some(key)).then(|| it.next()?.parse().ok()).flatten()
    })
}

fn gpu_name(device: u64) -> &'static str {
    match device {
        0x7340 | 0x7341 | 0x7343 | 0x7347 | 0x734f => "Radeon RX 5500 / Pro 5500M (Navi 14)",
        0x7310 | 0x7312 | 0x731f => "Radeon RX 5700 / Pro 5700 (Navi 10)",
        0x7360 | 0x7362 => "Radeon Pro 5600M (Navi 12)",
        _ => "AMD Radeon (RDNA1)",
    }
}

/// The AMD RDNA1 GPUs ROCm sees, from the KFD topology (the order ROCm
/// numbers them in), with their VRAM.
pub fn rdna1_gpus(sys_root: &Path) -> Vec<Gpu> {
    let nodes = sys_root.join("sys/class/kfd/kfd/topology/nodes");
    let mut list: Vec<(u32, String)> = std::fs::read_dir(&nodes)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n: u32 = e.file_name().to_str()?.parse().ok()?;
            Some((n, std::fs::read_to_string(e.path().join("properties")).ok()?))
        })
        .collect();
    list.sort_by_key(|(n, _)| *n);
    let mut out = Vec::new();
    let mut index = 0;
    for (_, props) in list {
        let gfx = prop(&props, "gfx_target_version").unwrap_or(0);
        if gfx == 0 {
            continue; // a CPU node
        }
        let this = index;
        index += 1;
        if prop(&props, "vendor_id") != Some(0x1002) || !(100100..100200).contains(&gfx) {
            continue;
        }
        let minor = prop(&props, "drm_render_minor").unwrap_or(0);
        let vram = std::fs::read_to_string(sys_root.join(format!("sys/class/drm/renderD{minor}/device/mem_info_vram_total")))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        let step = gfx % 100;
        out.push(Gpu {
            name: gpu_name(prop(&props, "device_id").unwrap_or(0)).into(),
            gfx: format!("gfx101{step}"),
            vram,
            index: this,
            // Debian's rocBLAS has gfx1010 kernels only.
            hsa_override: (step != 0).then(|| "10.1.0".to_string()),
        });
    }
    out
}

fn mem_total(sys_root: &Path) -> u64 {
    std::fs::read_to_string(sys_root.join("proc/meminfo"))
        .ok()
        .and_then(|t| prop(&t.replace(':', ""), "MemTotal"))
        .map(|kib| kib * 1024)
        .unwrap_or(0)
}

/// Free bytes on the file system that holds `p` (or its nearest parent).
pub fn disk_free(p: &Path) -> u64 {
    let mut at = p.to_path_buf();
    while !at.exists() {
        if !at.pop() {
            return 0;
        }
    }
    let Ok(c) = std::ffi::CString::new(at.as_os_str().as_encoded_bytes()) else {
        return 0;
    };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return 0;
    }
    s.f_bavail as u64 * s.f_frsize as u64
}

pub fn hardware(ctx: &Ctx) -> Hardware {
    let gpus = rdna1_gpus(&ctx.sys_root);
    let gpu = gpus.into_iter().max_by_key(|g| g.vram);
    let ram = mem_total(&ctx.sys_root);
    let disk_free = disk_free(&ctx.data);
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    match &gpu {
        None => problems.push("no AMD RDNA1 graphics card (Radeon RX 5000 / Pro 5000M series) found".into()),
        Some(g) if g.vram < MIN_VRAM => {
            problems.push(format!("the graphics card has {:.1} GB of memory; 8 GB are needed", g.vram as f64 / 1e9))
        }
        _ => {}
    }
    if ram < MIN_RAM {
        problems.push(format!("{:.0} GB of RAM; 24 GB are needed (32 GB recommended)", ram as f64 / (1u64 << 30) as f64));
    } else if ram < 30 * (1 << 30) {
        warnings.push("with less than 32 GB of RAM the model reads more from the disk and answers more slowly".into());
    }
    if !ctx.model_ready() && disk_free < FINAL_BYTES {
        problems.push(format!("{:.0} GB free on disk; the model needs about 36 GB", disk_free as f64 / 1e9));
    }
    Hardware { gpu, ram, disk_free, problems, warnings }
}

/* ── engine config ────────────────────────────────────────────── */

/// RAM left to the desktop and the other programs: a third of it, between
/// 6 and 16 GiB (10 on a 32 GB Mac). The rest holds experts.
pub fn ram_keep_gib(ram: u64) -> u64 {
    ((ram as f64 / (1u64 << 30) as f64) * 0.32).round().clamp(6.0, 16.0) as u64
}

/// The memory cap of the service: all but 3 GiB.
pub fn memory_max(ram: u64) -> u64 {
    ram.saturating_sub(3 << 30).max(8 << 30)
}

/// The engine config: what runs well on an 8 GB RDNA1 card. `--prefill 512`
/// is on purpose (auto picks 1536, 2.4x slower there; **768 faults the GPU**
/// and ROCm stays dead until a reboot).
///
/// With `learn` the engine reads the profile learned from this user's chats
/// and writes its routing for the next one (`services::expert_learning`).
pub fn engine_config(ctx: &Ctx, gpu: &Gpu, ram: u64, idle_minutes: u32, learn: bool) -> serde_json::Value {
    let m = ctx.model_dir();
    let ple = m.join(&ctx.shards.last().expect("shards").name);
    let mut env = serde_json::json!({
        "ROCR_VISIBLE_DEVICES": gpu.index.to_string(),
        "STRATA_NO_ARENA_THP": "1",
    });
    if let Some(o) = &gpu.hsa_override {
        env["HSA_OVERRIDE_GFX_VERSION"] = o.clone().into();
    }
    let s = |p: PathBuf| p.to_string_lossy().to_string();
    let profile = if learn { crate::services::expert_learning::profile_path(&ctx.learn_dir()) } else { m.join(PROFILE) };
    let mut cfg = serde_json::json!({
        "exe": s(ctx.engine()),
        "model_name": MODEL_NAME,
        "args": [
            "--pack", s(m.join(PACK)),
            "--native", s(m.join(TRUNK)),
            "--native-dense-gguf", s(m.join(TRUNK)),
            "--ple-gguf", s(ple),
            "--expert-profile", s(profile),
            "--expert-cache", "auto",
            "--prefill", "512",
            "--max-context", "32768",
            "--kv", "int8",
            "--spec", "2",
            "--vram-reserve-mib", "512",
            "--prompt-cache-root", "512",
            "--ram-keep-gib", ram_keep_gib(ram).to_string(),
        ],
        "gpu": [0],
        "tokenizer": s(m.join(PACK).join("tokenizer")),
        "env": env,
        "idle_unload_s": idle_minutes as u64 * 60,
        "log": s(ctx.data.join("engine.log")),
    });
    if learn {
        let trace = crate::services::expert_learning::trace_path(&ctx.learn_dir());
        let args = cfg["args"].as_array_mut().expect("args");
        args.push("--dump-routing".into());
        args.push(s(trace).into());
    }
    cfg
}

/* ── settings ─────────────────────────────────────────────────── */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Minutes without requests before the model unloads (0: never).
    pub idle_minutes: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { idle_minutes: 10 }
    }
}

pub fn load_settings(ctx: &Ctx) -> Settings {
    std::fs::read(ctx.settings_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_settings(ctx: &Ctx, s: &Settings) -> Result<(), String> {
    std::fs::create_dir_all(&ctx.data).map_err(|e| e.to_string())?;
    std::fs::write(ctx.settings_file(), serde_json::to_vec_pretty(s).unwrap()).map_err(|e| e.to_string())
}

/* ── the job: package, download, conversion ───────────────────── */

#[derive(Debug, Clone, Default, Serialize)]
pub struct Job {
    /// `idle`, `package`, `checking`, `download`, `convert`, `done`,
    /// `failed` or `cancelled`.
    pub phase: String,
    /// The file being fetched or the conversion step.
    pub item: String,
    pub done: u64,
    pub total: u64,
    pub error: Option<String>,
    /// Bytes per second over the last seconds of a download.
    pub rate: u64,
}

static JOB: LazyLock<Mutex<Job>> = LazyLock::new(|| Mutex::new(Job { phase: "idle".into(), ..Job::default() }));
static CANCEL: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn job() -> Job {
    JOB.lock().map(|j| j.clone()).unwrap_or_default()
}

fn set_job(f: impl FnOnce(&mut Job)) {
    if let Ok(mut j) = JOB.lock() {
        f(&mut j);
    }
}

fn cancelled() -> Result<(), String> {
    if CANCEL.load(Ordering::Relaxed) {
        Err("cancelled".into())
    } else {
        Ok(())
    }
}

pub fn cancel() {
    CANCEL.store(true, Ordering::Relaxed);
}

/// Run `work` as the one job, in the background. False when one runs.
fn spawn_job<F, Fut>(work: F) -> bool
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
{
    if RUNNING.swap(true, Ordering::SeqCst) {
        return false;
    }
    CANCEL.store(false, Ordering::Relaxed);
    set_job(|j| *j = Job { phase: "checking".into(), ..Job::default() });
    tokio::spawn(async move {
        let r = work().await;
        set_job(|j| match r {
            Ok(()) => {
                j.phase = "done".into();
                j.error = None;
            }
            Err(e) if e == "cancelled" => j.phase = "cancelled".into(),
            Err(e) => {
                tracing::warn!("local model: {e}");
                j.phase = "failed".into();
                j.error = Some(e);
            }
        });
        RUNNING.store(false, Ordering::SeqCst);
    });
    true
}

/// SHA-256 of a file, reporting progress.
async fn hash_file(p: &Path, hasher: &mut Sha256, report: bool) -> Result<u64, String> {
    let mut f = tokio::fs::File::open(p).await.map_err(|e| format!("{}: {e}", p.display()))?;
    let mut buf = vec![0u8; 4 << 20];
    let mut n = 0u64;
    loop {
        cancelled()?;
        let r = f.read(&mut buf).await.map_err(|e| e.to_string())?;
        if r == 0 {
            return Ok(n);
        }
        hasher.update(&buf[..r]);
        n += r as u64;
        if report {
            set_job(|j| j.done = n);
        }
    }
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// A file the user already has, by name and size, in the search folders.
fn find_existing(ctx: &Ctx, name: &str, size: u64) -> Option<PathBuf> {
    ctx.import_dirs
        .iter()
        .map(|d| d.join(name))
        .find(|p| file_len(p) == Some(size) && !p.starts_with(ctx.model_dir()))
}

/// Link (same file system) or copy `from` to `to`.
async fn adopt(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    let part = to.with_extension("part");
    tokio::fs::copy(from, &part).await.map_err(|e| format!("copying {}: {e}", from.display()))?;
    tokio::fs::rename(&part, to).await.map_err(|e| e.to_string())
}

/// Fetch one shard into the model folder: reuse a copy the user has, else
/// download it (resuming a `.part`), and check its SHA-256 either way.
async fn fetch(ctx: &Ctx, shard: &Shard) -> Result<(), String> {
    let dest = ctx.model_dir().join(&shard.name);
    if file_len(&dest) == Some(shard.size) {
        return Ok(());
    }
    set_job(|j| {
        j.item = shard.name.clone();
        j.done = 0;
        j.total = shard.size;
    });
    if let Some(src) = find_existing(ctx, &shard.name, shard.size) {
        set_job(|j| j.phase = "checking".into());
        let mut h = Sha256::new();
        hash_file(&src, &mut h, true).await?;
        if hex(&h.finalize()) == shard.sha256 {
            return adopt(&src, &dest).await;
        }
        tracing::warn!("{} has another checksum: downloading it instead", src.display());
    }
    set_job(|j| j.phase = "download".into());
    let part = ctx.model_dir().join(format!("{}.part", shard.name));
    let mut hasher = Sha256::new();
    let mut have = match file_len(&part) {
        Some(n) if n <= shard.size => hash_file(&part, &mut hasher, true).await?,
        _ => 0,
    };
    let url = format!("{}/{}", ctx.hf_base.trim_end_matches('/'), shard.name);
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .user_agent("LiteAura")
        .build()
        .map_err(|e| e.to_string())?;
    let mut tries = 0;
    while have < shard.size {
        cancelled()?;
        let resp = client
            .get(&url)
            .header(reqwest::header::RANGE, format!("bytes={have}-"))
            .send()
            .await;
        let resp = match resp {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => return Err(format!("Hugging Face answered {} for {}", r.status(), shard.name)),
            Err(e) => {
                tries += 1;
                if tries > 6 {
                    return Err(format!("download of {} failed: {e}", shard.name));
                }
                tokio::time::sleep(Duration::from_secs(2 * tries)).await;
                continue;
            }
        };
        let mut file = if resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
            tokio::fs::OpenOptions::new().append(true).create(true).open(&part).await
        } else {
            // The server sent the whole file: start over.
            have = 0;
            hasher = Sha256::new();
            tokio::fs::File::create(&part).await
        }
        .map_err(|e| format!("{}: {e}", part.display()))?;
        let mut stream = resp.bytes_stream();
        let mut window = (std::time::Instant::now(), have);
        use futures::StreamExt;
        let mut broke = false;
        while let Some(chunk) = stream.next().await {
            if CANCEL.load(Ordering::Relaxed) {
                let _ = file.flush().await;
                return Err("cancelled".into());
            }
            let Ok(chunk) = chunk else {
                broke = true;
                break;
            };
            file.write_all(&chunk).await.map_err(|e| format!("writing {}: {e}", part.display()))?;
            hasher.update(&chunk);
            have += chunk.len() as u64;
            let el = window.0.elapsed().as_secs_f64();
            if el >= 2.0 {
                let rate = ((have - window.1) as f64 / el) as u64;
                window = (std::time::Instant::now(), have);
                set_job(|j| j.rate = rate);
            }
            set_job(|j| j.done = have);
        }
        file.flush().await.map_err(|e| e.to_string())?;
        if broke || have < shard.size {
            tries += 1;
            if tries > 6 {
                return Err(format!("the download of {} keeps breaking off", shard.name));
            }
            tokio::time::sleep(Duration::from_secs(2 * tries)).await;
        }
    }
    if have != shard.size || hex(&hasher.finalize()) != shard.sha256 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(format!("{} arrived damaged (checksum): download it again", shard.name));
    }
    tokio::fs::rename(&part, &dest).await.map_err(|e| e.to_string())
}

/// Run one of Strata's tools at low priority, its output into `convert.log`.
async fn tool(ctx: &Ctx, step: &str, args: &[String]) -> Result<(), String> {
    cancelled()?;
    set_job(|j| {
        j.phase = "convert".into();
        j.item = step.into();
        j.done = 0;
        j.total = 0;
    });
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ctx.data.join("convert.log"))
        .map_err(|e| e.to_string())?;
    let mut cmd = tokio::process::Command::new(&ctx.python);
    cmd.args(args)
        .current_dir(ctx.terminal())
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .kill_on_drop(true);
    unsafe {
        cmd.pre_exec(|| {
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", ctx.python.display()))?;
    loop {
        tokio::select! {
            st = child.wait() => {
                let st = st.map_err(|e| e.to_string())?;
                return if st.success() { Ok(()) } else {
                    Err(format!("converting the model failed at \"{step}\" (see {})", ctx.data.join("convert.log").display()))
                };
            }
            _ = tokio::time::sleep(Duration::from_millis(500)) => {
                if CANCEL.load(Ordering::Relaxed) {
                    let _ = child.kill().await;
                    return Err("cancelled".into());
                }
            }
        }
    }
}

/// Adopt a conversion the user already made (a hand-made Strata setup):
/// the trunk view by size, the pack and profile beside it.
async fn adopt_converted(ctx: &Ctx) -> Result<bool, String> {
    let m = ctx.model_dir();
    let Some(src) = find_existing(ctx, TRUNK, ctx.trunk_size()) else {
        return Ok(false);
    };
    let dir = src.parent().unwrap_or(Path::new("/"));
    if !dir.join(PACK).join("index.txt").is_file() || !dir.join(PROFILE).is_file() {
        return Ok(false);
    }
    set_job(|j| {
        j.phase = "checking".into();
        j.item = TRUNK.into();
    });
    adopt(&src, &m.join(TRUNK)).await?;
    let pack = m.join(PACK);
    let _ = std::fs::remove_dir_all(&pack);
    copy_dir(&dir.join(PACK), &pack).map_err(|e| format!("copying the pack: {e}"))?;
    std::fs::copy(dir.join(PROFILE), m.join(PROFILE)).map_err(|e| e.to_string())?;
    Ok(true)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let t = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &t)?;
        } else if std::fs::hard_link(e.path(), &t).is_err() {
            std::fs::copy(e.path(), &t)?;
        }
    }
    Ok(())
}

/// Download (or reuse) and convert the model, then write the config.
pub async fn prepare_model(ctx: &Ctx) -> Result<(), String> {
    let m = ctx.model_dir();
    std::fs::create_dir_all(&m).map_err(|e| format!("{}: {e}", m.display()))?;
    let ple = ctx.shards.last().cloned().ok_or("no shards")?;
    let first = ctx.shards.first().cloned().ok_or("no shards")?;
    let converted = file_len(&m.join(TRUNK)) == Some(ctx.trunk_size())
        && m.join(PACK).join("index.txt").is_file()
        && m.join(PROFILE).is_file();
    let converted = converted || adopt_converted(ctx).await?;
    if !converted && disk_free(&m) + present_bytes(ctx) < PEAK_BYTES.min(ctx.shards.iter().map(|s| s.size).sum::<u64>() * 2) {
        return Err(format!("not enough free disk: about {} GB are needed while converting", PEAK_BYTES / 1_000_000_000));
    }
    fetch(ctx, &ple).await?;
    if !converted {
        fetch(ctx, &first).await?;
        let s = |p: PathBuf| p.to_string_lossy().to_string();
        let trunk_part = m.join(format!("{TRUNK}.part"));
        tool(ctx, "trunk", &["tools/qwen4_split_gguf.py".into(), "--gguf".into(), s(m.join(&first.name)), "--out".into(), s(trunk_part.clone())]).await?;
        std::fs::rename(&trunk_part, m.join(TRUNK)).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(m.join(PACK));
        tool(ctx, "pack", &["tools/iq_pack.py".into(), "--gguf".into(), s(m.join(TRUNK)), "--out".into(), s(m.join(PACK)), "--compat-bf16".into()]).await?;
        tool(ctx, "profile", &["tools/make_profile.py".into(), "--no-base".into(), "--n-layer".into(), "40".into(), "--n-expert".into(), "256".into(), "--out".into(), s(m.join(PROFILE))]).await?;
    }
    // Shard 1 is in the trunk view now.
    let _ = std::fs::remove_file(m.join(&first.name));
    let _ = std::fs::remove_file(m.join(format!("{}.part", first.name)));
    if !ctx.model_ready() {
        return Err("the converted model is incomplete".into());
    }
    write_config(ctx)
}

fn present_bytes(ctx: &Ctx) -> u64 {
    ctx.shards
        .iter()
        .map(|s| {
            let m = ctx.model_dir();
            file_len(&m.join(&s.name)).or_else(|| file_len(&m.join(format!("{}.part", s.name)))).unwrap_or(0)
        })
        .sum()
}

pub fn write_config(ctx: &Ctx) -> Result<(), String> {
    let hw = hardware(ctx);
    let gpu = hw.gpu.ok_or("no RDNA1 graphics card")?;
    let learn = match crate::services::expert_learning::prepare(&ctx.learn_dir(), &ctx.model_dir().join(PROFILE)) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("local model: expert learning is off: {e}");
            false
        }
    };
    let cfg = engine_config(ctx, &gpu, hw.ram, load_settings(ctx).idle_minutes, learn);
    std::fs::write(ctx.config(), serde_json::to_vec_pretty(&cfg).unwrap()).map_err(|e| e.to_string())
}

/// Install the package with apt through `sudo`. The password goes to
/// `sudo -S` on stdin and is dropped.
async fn install_package(password: Option<String>) -> Result<(), String> {
    set_job(|j| {
        j.phase = "package".into();
        j.item = PACKAGE.into();
    });
    let root = unsafe { libc::geteuid() } == 0;
    let script = format!("apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends {PACKAGE}");
    let mut cmd = if root {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", &script]);
        c
    } else {
        let mut c = tokio::process::Command::new("sudo");
        c.args(["-S", "-k", "-p", "", "--", "sh", "-c", &script]);
        c
    };
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("could not start the installation: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        if let Some(p) = password {
            let _ = stdin.write_all(p.as_bytes()).await;
            let _ = stdin.write_all(b"\n").await;
        }
    }
    let out = tokio::time::timeout(Duration::from_secs(30 * 60), child.wait_with_output())
        .await
        .map_err(|_| "the installation took too long".to_string())?
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("incorrect password") || err.contains("Sorry, try again") || err.contains("no password") {
        return Err("the administrator password was not accepted. Nothing was installed.".into());
    }
    Err(err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("the installation failed").to_string())
}

/// Install what is missing: the package (with the password), then the
/// model. `on_ready` runs once the model is ready (the profile is made).
pub fn start_install<F, Fut>(password: Option<String>, on_ready: F) -> bool
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    spawn_job(move || async move {
        let ctx = Ctx::from_env();
        if !ctx.package_installed() {
            install_package(password).await?;
            if !ctx.package_installed() {
                return Err(format!("{PACKAGE} is installed but its files are missing"));
            }
        }
        let hw = hardware(&ctx);
        if let Some(p) = hw.problems.first() {
            return Err(p.clone());
        }
        prepare_model(&ctx).await?;
        on_ready().await;
        Ok(())
    })
}

/// Delete the model (the package stays).
pub async fn remove(ctx: &Ctx) -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("wait for the download to end or cancel it".into());
    }
    stop().await;
    let _ = std::fs::remove_dir_all(ctx.model_dir());
    let _ = std::fs::remove_file(ctx.config());
    set_job(|j| *j = Job { phase: "idle".into(), ..Job::default() });
    Ok(())
}

pub async fn set_settings(ctx: &Ctx, s: Settings) -> Result<(), String> {
    let s = Settings { idle_minutes: s.idle_minutes.min(24 * 60) };
    save_settings(ctx, &s)?;
    if ctx.model_ready() {
        write_config(ctx)?;
        // A running server picks the new idle time up on its next start.
        if health().await.is_some() {
            stop().await;
        }
    }
    Ok(())
}

/* ── the service ──────────────────────────────────────────────── */

pub fn base_url() -> String {
    format!("http://127.0.0.1:{PORT}/v1")
}

/// True for an endpoint URL that is this service.
pub fn is_local_endpoint(url: &str) -> bool {
    reqwest::Url::parse(url.trim()).is_ok_and(|u| {
        matches!(u.host_str(), Some("127.0.0.1") | Some("localhost")) && u.port() == Some(PORT)
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Health {
    #[serde(default)]
    pub loaded: bool,
}

pub async fn health() -> Option<Health> {
    let c = reqwest::Client::builder().timeout(Duration::from_secs(2)).build().ok()?;
    let r = c.get(format!("http://127.0.0.1:{PORT}/health")).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json().await.ok()
}

static STARTING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Start the API server (unloaded) as a user service, unless it answers.
pub async fn start(ctx: &Ctx) -> Result<(), String> {
    let _g = STARTING.lock().await;
    if health().await.is_some() {
        return Ok(());
    }
    if !ctx.package_installed() {
        return Err(format!("the local model's engine ({PACKAGE}) is not installed"));
    }
    if !ctx.model_ready() {
        return Err("the local model is not downloaded yet (Settings › Assistant)".into());
    }
    write_config(ctx)?;
    let hw = hardware(ctx);
    let idle = load_settings(ctx).idle_minutes;
    let _ = tokio::process::Command::new("systemctl").args(["--user", "reset-failed", UNIT]).output().await;
    let mut cmd = tokio::process::Command::new("systemd-run");
    cmd.args(["--user", "--collect", "--quiet", &format!("--unit={UNIT}")])
        .arg(format!("-pMemoryMax={}", memory_max(hw.ram)))
        .args(["-pNice=10", "-pIOSchedulingClass=best-effort", "-pIOSchedulingPriority=7"])
        .arg(format!("-pWorkingDirectory={}", ctx.terminal().display()))
        .arg("--setenv=PYTHONDONTWRITEBYTECODE=1")
        .arg(&ctx.python)
        .args(["-m", "serve.server", "--engine", "strata", "--config"])
        .arg(ctx.config())
        .args(["--host", "127.0.0.1", "--port", &PORT.to_string(), "--no-api-key", "--lazy"]);
    if idle > 0 {
        cmd.args(["--idle-unload", &(idle as u64 * 60).to_string()]);
    }
    let out = cmd.output().await.map_err(|e| format!("could not start the local model: {e}"))?;
    if !out.status.success() {
        return Err(format!("could not start the local model: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    for _ in 0..120 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if health().await.is_some() {
            tracing::info!("local model: the API is up on port {PORT}");
            return Ok(());
        }
    }
    Err("the local model's server did not come up (journalctl --user -u liteaura-strata)".into())
}

pub async fn stop() {
    let _ = tokio::process::Command::new("systemctl").args(["--user", "stop", UNIT]).output().await;
}

/// Called before every request to an OpenAI-compatible endpoint: when it is
/// this service, make sure its server runs (the model itself loads with
/// the request).
pub async fn before_request(base_url: &str) -> Result<(), String> {
    if !is_local_endpoint(base_url) || health().await.is_some() {
        return Ok(());
    }
    start(&Ctx::from_env()).await
}

/* ── status ───────────────────────────────────────────────────── */

#[derive(Debug, Serialize)]
pub struct Status {
    pub hardware: Hardware,
    pub package: bool,
    /// The installer marked this machine for the local assistant.
    pub suggested: bool,
    pub model_ready: bool,
    pub job: Job,
    /// `stopped`, `unloaded` (API up, model not in memory) or `loaded`.
    pub server: &'static str,
    pub settings: Settings,
    pub base_url: String,
    pub model: &'static str,
    pub download_bytes: u64,
}

pub async fn status(ctx: &Ctx) -> Status {
    let server = match health().await {
        None => "stopped",
        Some(h) if h.loaded => "loaded",
        Some(_) => "unloaded",
    };
    let ctx2 = ctx.clone();
    let hardware = tokio::task::spawn_blocking(move || hardware(&ctx2)).await.unwrap_or(Hardware {
        gpu: None,
        ram: 0,
        disk_free: 0,
        problems: vec!["could not read the hardware".into()],
        warnings: vec![],
    });
    Status {
        hardware,
        package: ctx.package_installed(),
        suggested: std::env::var(INSTALLER_ENV).is_ok_and(|v| v.trim() == "strata"),
        model_ready: ctx.model_ready(),
        job: job(),
        server,
        settings: load_settings(ctx),
        base_url: base_url(),
        model: MODEL_NAME,
        download_bytes: ctx.shards.iter().map(|s| s.size).sum(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    fn fake_sys(root: &Path, vram: u64, ram_kib: u64) {
        let n = root.join("sys/class/kfd/kfd/topology/nodes");
        write(&n.join("0/properties"), "simd_count 0\ngfx_target_version 0\nvendor_id 0\n");
        write(&n.join("1/properties"), "simd_count 48\ngfx_target_version 100102\nvendor_id 4098\ndevice_id 29504\ndrm_render_minor 129\n");
        write(&root.join("sys/class/drm/renderD129/device/mem_info_vram_total"), &vram.to_string());
        write(&root.join("proc/meminfo"), &format!("MemTotal:       {ram_kib} kB\nMemFree: 1 kB\n"));
    }

    fn ctx(root: &Path) -> Ctx {
        Ctx {
            install: root.join("pkg"),
            python: PathBuf::from("python3"),
            data: root.join("data"),
            hf_base: String::new(),
            shards: vec![],
            import_dirs: vec![root.join("have")],
            sys_root: root.join("sysroot"),
        }
    }

    #[test]
    fn the_5500m_is_found_with_the_gfx1010_override() {
        let t = tempfile::tempdir().unwrap();
        fake_sys(&t.path().join("sysroot"), 8_573_157_376, 32_000_000);
        let g = rdna1_gpus(&t.path().join("sysroot"));
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].gfx, "gfx1012");
        assert_eq!(g[0].index, 0);
        assert_eq!(g[0].hsa_override.as_deref(), Some("10.1.0"));
        assert!(g[0].name.contains("5500M"));
        let mut c = ctx(t.path());
        c.shards = shards();
        let hw = hardware(&c);
        assert!(hw.problems.iter().all(|p| p.contains("disk")), "{:?}", hw.problems);
        let cfg = engine_config(&c, &g[0], 32_000_000 * 1024, 10, true);
        let args: Vec<String> = serde_json::from_value(cfg["args"].clone()).unwrap();
        let at = |k: &str| args[args.iter().position(|a| a == k).unwrap() + 1].clone();
        assert!(at("--expert-profile").ends_with("learn/expert-profile.bin"));
        assert!(at("--dump-routing").ends_with("learn/routing.trace"));
        let plain = engine_config(&c, &g[0], 32_000_000 * 1024, 10, false);
        assert!(!plain["args"].as_array().unwrap().iter().any(|a| a == "--dump-routing"));
        assert_eq!(at("--prefill"), "512");
        assert_eq!(at("--ram-keep-gib"), "10");
        assert_eq!(cfg["env"]["HSA_OVERRIDE_GFX_VERSION"], "10.1.0");
        assert_eq!(cfg["idle_unload_s"], 600);
    }

    #[test]
    fn a_small_card_or_little_ram_is_refused() {
        let t = tempfile::tempdir().unwrap();
        fake_sys(&t.path().join("sysroot"), 4_000_000_000, 16_000_000);
        let hw = hardware(&ctx(t.path()));
        assert!(hw.problems.iter().any(|p| p.contains("8 GB")));
        assert!(hw.problems.iter().any(|p| p.contains("RAM")));
        assert!(rdna1_gpus(Path::new("/nonexistent")).is_empty());
    }

    #[test]
    fn ram_left_to_the_desktop() {
        assert_eq!(ram_keep_gib(31 << 30), 10);
        assert_eq!(ram_keep_gib(16 << 30), 6);
        assert_eq!(ram_keep_gib(64 << 30), 16);
        assert_eq!(memory_max(32 << 30), 29 << 30);
    }

    #[test]
    fn only_this_endpoint_counts_as_local() {
        assert!(is_local_endpoint(&base_url()));
        assert!(is_local_endpoint("http://localhost:8092/v1"));
        assert!(!is_local_endpoint("http://127.0.0.1:8090/v1"));
        assert!(!is_local_endpoint("https://api.deepseek.com"));
    }

    /// A tiny HTTP server with Range support that breaks off the first answer.
    async fn serve(body: Vec<u8>) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let mut first = true;
            loop {
                let Ok((mut s, _)) = l.accept().await else { return };
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let from: usize = req
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(|r| r.trim_end_matches('-').parse().unwrap_or(0)))
                    .unwrap_or(0);
                let part = &body[from..];
                let send = if first { &part[..part.len() / 2] } else { part };
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                    part.len(), from, body.len() - 1, body.len()
                );
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(send).await;
                let _ = s.shutdown().await;
                first = false;
            }
        });
        format!("http://{addr}")
    }

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    #[tokio::test]
    async fn the_model_is_downloaded_resumed_checked_and_converted() {
        let t = tempfile::tempdir().unwrap();
        let a: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let b: Vec<u8> = (0..200_000u32).map(|i| (i % 13) as u8).collect();
        let mut c = ctx(t.path());
        c.shards = vec![
            Shard { name: "one.gguf".into(), size: a.len() as u64, sha256: sha(&a) },
            Shard { name: "two.gguf".into(), size: b.len() as u64, sha256: sha(&b) },
        ];
        // Shard 2 is already on disk elsewhere: it is reused, not downloaded.
        write(&t.path().join("have/two.gguf"), "");
        std::fs::write(t.path().join("have/two.gguf"), &b).unwrap();
        c.hf_base = serve(a.clone()).await;
        // Strata's tools, as small scripts that write what the real ones do.
        let tools = c.terminal().join("tools");
        write(&tools.join("qwen4_split_gguf.py"), "import sys\na=sys.argv\nopen(a[a.index('--out')+1],'wb').write(open(a[a.index('--gguf')+1],'rb').read()[:1000])\n");
        write(&tools.join("iq_pack.py"), "import sys,os\na=sys.argv\no=a[a.index('--out')+1]\nos.makedirs(o+'/tokenizer',exist_ok=True)\nopen(o+'/index.txt','w').write('x')\n");
        write(&tools.join("make_profile.py"), "import sys\na=sys.argv\nopen(a[a.index('--out')+1],'wb').write(b'p')\n");
        prepare_model(&c).await.unwrap_err(); // no GPU in this sysroot: the config cannot be written
        let m = c.model_dir();
        assert_eq!(std::fs::metadata(m.join(TRUNK)).unwrap().len(), 1000);
        assert!(m.join(PACK).join("index.txt").is_file() && m.join(PROFILE).is_file());
        assert!(!m.join("one.gguf").exists(), "shard 1 is deleted once converted");
        assert_eq!(std::fs::read(m.join("two.gguf")).unwrap(), b);
        assert!(c.model_ready());
        fake_sys(&c.sys_root, 8_573_157_376, 32_000_000);
        write_config(&c).unwrap();
        let cfg: serde_json::Value = serde_json::from_slice(&std::fs::read(c.config()).unwrap()).unwrap();
        assert!(cfg["args"].to_string().contains("two.gguf"));
    }

    /// The real conversion of the real shards, against a hand-made Strata
    /// setup. Ignored: it reads 35 GB and writes 23 GB. Run with
    /// `LITEAURA_STRATA_REAL_TEST=<pkg dir>:<python>:<work dir>:<shard dir>:<reference dir>`.
    #[tokio::test]
    #[ignore]
    async fn real_conversion_matches_a_hand_made_one() {
        let v = std::env::var("LITEAURA_STRATA_REAL_TEST").expect("LITEAURA_STRATA_REAL_TEST");
        let p: Vec<&str> = v.split(':').collect();
        let c = Ctx {
            install: p[0].into(),
            python: p[1].into(),
            data: p[2].into(),
            hf_base: "http://127.0.0.1:9/none".into(),
            shards: shards(),
            import_dirs: vec![p[3].into()],
            sys_root: "/".into(),
        };
        prepare_model(&c).await.unwrap();
        let reference = Path::new(p[4]);
        let digest = |f: &Path| {
            let out = std::process::Command::new("sha256sum").arg(f).output().unwrap();
            String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap().to_string()
        };
        assert_eq!(digest(&c.model_dir().join(TRUNK)), digest(&reference.join(TRUNK)));
        assert_eq!(
            std::fs::read(c.model_dir().join(PACK).join("index.txt")).unwrap(),
            std::fs::read(reference.join(PACK).join("index.txt")).unwrap()
        );
        assert_eq!(digest(&c.model_dir().join(PROFILE)), digest(&reference.join(PROFILE)));
        let cfg: serde_json::Value = serde_json::from_slice(&std::fs::read(c.config()).unwrap()).unwrap();
        println!("{}", serde_json::to_string_pretty(&cfg).unwrap());
    }

    /// The real service, started unloaded (`--lazy`: the model stays on
    /// disk), then stopped. Ignored: it needs the package and a converted
    /// model, given as for the test above.
    #[tokio::test]
    #[ignore]
    async fn real_service_starts_unloaded_and_stops() {
        let v = std::env::var("LITEAURA_STRATA_REAL_TEST").expect("LITEAURA_STRATA_REAL_TEST");
        let p: Vec<&str> = v.split(':').collect();
        let c = Ctx {
            install: p[0].into(),
            python: p[1].into(),
            data: p[2].into(),
            hf_base: String::new(),
            shards: shards(),
            import_dirs: vec![],
            sys_root: "/".into(),
        };
        assert!(c.model_ready());
        start(&c).await.unwrap();
        let h = health().await.expect("the API answers");
        assert!(!h.loaded, "lazy: the model is not loaded");
        let st = status(&c).await;
        assert_eq!(st.server, "unloaded");
        stop().await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(health().await.is_none());
    }

    #[tokio::test]
    async fn a_damaged_download_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let a = vec![7u8; 50_000];
        let mut c = ctx(t.path());
        c.shards = vec![Shard { name: "one.gguf".into(), size: a.len() as u64, sha256: "00".repeat(32) }];
        c.hf_base = serve(a).await;
        std::fs::create_dir_all(c.model_dir()).unwrap();
        let e = fetch(&c, &c.shards[0].clone()).await.unwrap_err();
        assert!(e.contains("damaged"), "{e}");
        assert!(!c.model_dir().join("one.gguf.part").exists());
    }
}
