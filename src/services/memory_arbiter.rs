//! Room for a local image or song render.
//!
//! A local chat model holds most of the GPU, and often a lot of RAM, until it
//! sits idle long enough to stop (Strata, a `llama-server`, any setup with a
//! start command) or to unload (Ollama). An image or song render started
//! meanwhile would fail on a full card. Before a render, [`make_room`] checks
//! the free video memory on the AMD GPU and the available RAM; when either is
//! short it stops every local model server LiteAura can start again
//! ([`local_launch::stop_all_running`]) and asks Ollama to unload its models
//! (`keep_alive: 0`), then waits for the memory to come back.
//!
//! Every model comes back by itself with its next request. A chat that was
//! answering on a local model reads its conversation again when it resumes
//! after the render (its prompt cache went with the model); that is the cost
//! of the render.
//!
//! Left running: the speech engines (whisper and Supertonic use the CPU and
//! little memory), Qwen3-TTS (the renders are sized to share the card with
//! it), and servers started outside LiteAura (LM Studio, a server opened in a
//! terminal), which only their owner may stop. When the card is still full,
//! the render's own check says who holds it.

use std::time::Duration;

use crate::services::{local_launch, media};

/// Make room for a render that needs `vram_mb` free on the AMD GPU and
/// `ram_mb` of available RAM. It never fails: the render checks again and
/// explains what still holds the memory.
pub async fn make_room(ollama_url: &str, vram_mb: u64, ram_mb: u64) {
    if enough(vram_mb, ram_mb) {
        return;
    }
    let mut freed = local_launch::stop_all_running().await;
    freed.extend(unload_ollama(ollama_url).await);
    if freed.is_empty() {
        return;
    }
    tracing::info!("memory for a local render: freed {}", freed.join(", "));
    // A stopped server takes a moment to give the memory back.
    for _ in 0..60 {
        if enough(vram_mb, ram_mb) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn enough(vram_mb: u64, ram_mb: u64) -> bool {
    media::check_amd_vram(vram_mb).is_ok()
        && available_ram_mb().is_none_or(|available| available >= ram_mb)
}

fn available_ram_mb() -> Option<u64> {
    parse_mem_available(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

/// `MemAvailable` from `/proc/meminfo`, in MB.
fn parse_mem_available(meminfo: &str) -> Option<u64> {
    meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))
        .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kb| kb / 1024)
}

/// Unload the models Ollama holds; returns their names.
async fn unload_ollama(ollama_url: &str) -> Vec<String> {
    let base = ollama_url.trim_end_matches('/');
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(30)).build() else {
        return Vec::new();
    };
    let Ok(resp) = client.get(format!("{base}/api/ps")).timeout(Duration::from_secs(3)).send().await else {
        return Vec::new();
    };
    let loaded: serde_json::Value = resp.json().await.unwrap_or_default();
    let names: Vec<String> = loaded["models"]
        .as_array()
        .map(|a| a.iter().filter_map(|m| m["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let mut unloaded = Vec::new();
    for name in names {
        let body = serde_json::json!({ "model": name, "keep_alive": 0 });
        if client.post(format!("{base}/api/generate")).json(&body).send().await.is_ok() {
            unloaded.push(format!("ollama {name}"));
        }
    }
    unloaded
}

#[cfg(test)]
mod tests {
    use super::parse_mem_available;

    #[test]
    fn reads_available_memory() {
        let meminfo = "MemTotal:       16303104 kB\nMemFree:          812340 kB\nMemAvailable:    6291456 kB\n";
        assert_eq!(parse_mem_available(meminfo), Some(6144));
        assert_eq!(parse_mem_available("MemTotal: 1 kB\n"), None);
    }
}
