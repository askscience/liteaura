# Local model (Strata on an RDNA1 Radeon)

LiteAura can run its assistant on the machine itself: Qwen4-35B-A3B through
the [Strata](https://github.com/Niko1221/Strata) engine on an AMD RDNA1
graphics card with 8 GB (gfx1010-gfx1012; the reference machine is the 16"
MacBook Pro with the Radeon Pro 5500M and 32 GB of RAM). Strata keeps the
experts in RAM and the hot ones in VRAM, so a 35B model answers at 17-23
tokens/s and reads prompts at about 105 tokens/s on that card.

Code: [`src/services/local_ai.rs`](../../src/services/local_ai.rs) (everything
the server does), [`web/js/settings/localModel.js`](../../web/js/settings/localModel.js)
(the card in Settings › Assistant), [`packaging/strata/`](../../packaging/strata/)
and [`scripts/build-strata-deb.sh`](../../scripts/build-strata-deb.sh) (the
engine package).

## Pieces

- **The engine package** `liteaura-strata-rdna1`, in LiteAura's apt
  repository (`build-apt-repo.sh` publishes the newest one it finds; a
  release tag builds it in GitHub Actions next to the LiteAura package). Built
  from a pinned Strata commit (`packaging/strata/STRATA_COMMIT`) with the
  patches HIP 5.7 and RDNA1 need (`packaging/strata/patches/`), against
  Debian's ROCm packages, for gfx1010 with an AVX2 baseline. It installs
  `/usr/lib/liteaura-strata/{bin/strata,terminal/,engine/third_party/strata-gguf-py}`:
  the engine, Strata's API server and the conversion tools. Python packages
  come from Debian. About 12 MB; no model inside.
- **The model**, per user in `~/.local/share/liteaura/strata/qwen4/`:
  Unsloth's UD-Q4_K_M GGUF from Hugging Face (Apache-2.0, two files, 23.7 and
  11.5 GB, a pinned revision, SHA-256 checked, downloads resume), converted
  with Strata's tools as in its `docs/QWEN4_35B.md`: `qwen4_split_gguf.py`
  writes the 40-block trunk view of shard 1 (byte slices, nothing
  re-quantized), `iq_pack.py --compat-bf16` the pack, `make_profile.py` the
  uniform expert profile. Shard 2 stays as it is (the engine reads its
  per-layer embedding table with `--ple-gguf`); shard 1 is deleted once
  converted. About 59 GB free are needed while converting, 35 GB stay.
- **Files the user already has** are reused, never downloaded again: a shard
  with the right name and size in `~/strata/models/qwen4`,
  `~/bitty-engine/models/qwen4`, `~/Downloads` or `~/models` (or a folder in
  `LITEAURA_STRATA_IMPORT`) is checked against its SHA-256 and hard-linked;
  a finished conversion beside it (trunk view, pack, profile) is adopted.
- **The engine config** (`strata-qwen4.json`), written from the hardware:
  `--prefill 512` (auto picks 1536, 2.4x slower on gfx1012; **768 faults the
  GPU and ROCm stays dead until a reboot**), `--kv int8`, `--spec 2`, 32K
  context (measured on the 5500M against 16K: prompt read 91-96 tok/s
  either way, decode 13.7 against 14.2 tok/s, 100 fewer experts in VRAM;
  64K read 83 tok/s and decoded 11.9), `--ram-keep-gib` a third of the RAM between 6 and 16 GiB (10 on a
  32 GB Mac), `ROCR_VISIBLE_DEVICES` the card's number in the KFD topology,
  `HSA_OVERRIDE_GFX_VERSION=10.1.0` on gfx1011/1012 (Debian's rocBLAS has
  gfx1010 kernels only).

## Running on demand

The API server runs as the user service `liteaura-strata` (`systemd-run
--user`, Nice 10, best-effort I/O priority 7, `MemoryMax` all RAM but
3 GiB) on `127.0.0.1:8092`, so a Strata started by hand on 8090 does not
collide. It is started **unloaded** (`--lazy`): nothing is in memory until
the first request. `OpenAiClient::chat_opts` calls
`local_ai::before_request` before every request; for this endpoint it
starts the server when it does not answer. The model loads with the request
(a minute or two from disk; requests to a loopback endpoint wait up to
15 minutes instead of 2) and **unloads after the idle time** set in the card
(`--idle-unload`, default 10 minutes, "Never" keeps it), giving back RAM and
VRAM; the next request loads it again. Stop in the card ends the service.

### Making room for a render

A local image or song render needs the GPU and RAM that a loaded chat model
holds. Before each render `services::memory_arbiter::make_room` checks the
free video memory on the AMD GPU (1 GB) and the available RAM (6 GB for an
image, 4 GB for a song). When either is short it stops every local model
server LiteAura can start again (`local_launch::stop_all_running`: this
engine and any saved setup with start and stop commands, once their requests
in flight end) and asks Ollama to unload its models (`keep_alive: 0`), then
waits up to 30 s for the memory. Each model comes back with its next
request. A chat that was answering on a local model reads its conversation
again after the render, since its prompt cache went with the model. The
speech engines (CPU), Qwen3-TTS (the renders share the card with it) and
servers started outside LiteAura stay; if the card is still full, the
render's `gpu-busy:` message names who holds it.

When the model is ready, a saved AI setup "Qwen4 · local (Strata)"
(`ai_profiles`, OpenAI-compatible, `http://127.0.0.1:8092/v1`, model
`qwen4-35b-a3b`) is made for the user who installed it and applied; "Use
it" applies it again later.

## Learning which experts the user needs

Qwen4 routes every token through 8 of 256 experts per layer. Strata keeps
about 2,000 in VRAM on an 8 GB card and the CPU computes the rest. Its
adaptive cache follows a conversation, but every start (often, with the idle
stop) begins from `--expert-profile`. `services::expert_learning` makes that
profile the user's own:

- `write_config` prepares `<data>/learn/` (`base.bin`, the conversion's
  neutral ranking, and `expert-profile.bin`, the base until something is
  learned) and the engine runs with `--expert-profile
  <data>/learn/expert-profile.bin --dump-routing <data>/learn/routing.trace`.
  If the folder cannot be prepared the engine runs as before, without either.
- Every 30 s (the idle reaper in `local_launch`) `harvest` reads the trace
  records written since the last look: per token and layer `i32 layer, i32 k,
  k ids, k weights`, about 3 KB per generated token. A partial record waits;
  a damaged one ends the read. The engine writing the file is found by its
  command line in `/proc`; a different start time means it truncated the
  file, so the read starts over. With no engine left and everything counted
  the file is emptied.
- The counts (`counts.bin`, one `f64` per layer and expert) fade with a
  half-life of 50,000 generated tokens, so the profile follows a change of
  use. From 1,000 learned tokens on, `expert-profile.bin` is rewritten
  (atomically): the used pairs most used first, then the base, then the rest.
  This is exactly `make_profile.py --reorder` (the ignored
  `matches_make_profile` test compares the bytes). The engine reads it at its
  next start.
- Only expert numbers are stored, never text. A base of another shape (another
  model) starts the learning over.

Measured on the 5500M with a profile from ten of the user's chats and six
other chats asked: the first answer after a start found 84.5% of its experts
in VRAM instead of 76% and generated about 5% faster; the later answers were
even, the adaptive cache having caught up. The ceiling with 2,011 slots was
about 86%.

A Strata started by hand can share it: point its `--expert-profile` at
`~/.local/share/liteaura/strata/learn/expert-profile.bin` and add
`--dump-routing ~/.local/share/liteaura/strata/learn/routing.trace`; shiny
harvests the folder either way.

## Settings › Assistant › Local model

Shown only where it can matter: an RDNA1 card is present, or the package or
model is already there, or the installer marked the machine. It lists the
card, its memory and the RAM; any reason it cannot run (no such card, less
than 8 GB of VRAM, less than 24 GB of RAM, not enough disk); then Install
(with the administrator password when the package is missing: piped to
`sudo -S`, never stored), the progress of each file and of the conversion
with Cancel (a download resumes next time), and once ready the server state
(stopped, waiting, loaded), the idle time, Use it, Stop/Start and Delete.

Routes (signed in): `GET /api/ai/local` (status), `POST
/api/ai/local/install {password?}`, `POST /api/ai/local/cancel`, `POST
/api/ai/local/start`, `POST /api/ai/local/stop`, `PUT
/api/ai/local/settings {idle_minutes}`, `DELETE /api/ai/local` (the model's
files; the package stays).

## Installer

The Profile step shows "Offer the local assistant model" (ticked) when the
probe finds an RDNA1 card (`GpuInfo::local_ai`, by PCI device id) and the AI
tier has the assistant. The plan's `local_ai` writes
`LITEAURA_LOCAL_AI=strata` into `/etc/default/liteaura`; the card then opens
the Assistant settings with the model offered. Nothing is downloaded during
the install: the live system may have no network, and 35 GB belong on the
installed disk.

## Environment (tests and development)

`LITEAURA_STRATA_DIR` (package folder), `LITEAURA_STRATA_PYTHON`,
`LITEAURA_STRATA_DATA` (model folder), `LITEAURA_STRATA_HF` (download base),
`LITEAURA_STRATA_IMPORT` (extra folders with existing files),
`LITEAURA_SYS_ROOT` (a fake `/sys` and `/proc`).

## Tests

`cargo test --lib local_ai`: the 5500M found in a fake KFD topology with its
override, small cards and little RAM refused, the RAM split, the local
endpoint, a download that breaks off and resumes with its checksum, a reused
shard, the conversion steps with stand-in tools, a damaged download refused.
`real_conversion_matches_a_hand_made_one` (ignored; reads 35 GB) converts the
real shards and compares the trunk view, pack index and profile with a
hand-made Strata setup.

`cargo test --lib expert_learning`: a profile round trip (the 81,944 bytes of
Strata's Qwen4 profiles), the ranking order, a partial record and a restarted
engine, fading counts, a damaged trace and a change of model.
`matches_make_profile` and `harvest_live` (ignored) compare with
`make_profile.py` on a real trace and look at a real folder.
