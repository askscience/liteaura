# liteaura-strata-rdna1

The [Strata](https://github.com/Niko1221/Strata) engine (MIT) built for AMD
RDNA1 GPUs (gfx1010-gfx1012, such as the Radeon Pro 5500M of the 16"
MacBook Pro) against Debian's ROCm packages, with its API server and the
tools that convert the model. LiteAura's Settings › Assistant › Local model
installs it, downloads Qwen4-35B-A3B (Unsloth UD-Q4_K_M GGUF, Apache-2.0)
from Hugging Face, converts it and starts the engine on demand.

- `STRATA_COMMIT`: the Strata commit the package is built from.
- `patches/`: what HIP 5.7 and RDNA1 need on top of it (a gfx1010 dp4a
  path in `rdna_gr.cu` and `rdna_mmvq.cu`, the cuBLAS calls mapped to
  rocBLAS in `hip_compat/cublas_v2.h`, the RDNA2 GEMM path through
  `cublasSgemm`, plain reads for four `__ldg` in `q36_engine.cu`, and the
  SDWA dp4a body in `hip_compat/dp4a_rdna1.hpp` that makes prompt reading
  about six times faster).
- Build: `scripts/build-strata-deb.sh` (clone, patch, build, package).
  A release tag builds it in GitHub Actions too (`build-strata` in
  `.github/workflows/publish.yml`, Debian 13 with its ROCm packages), next
  to the LiteAura package; the .deb is cached on the hash of this folder
  and the script, so it is rebuilt only when one of them changes. It lands
  in the same apt repository and on the GitHub Release.

Settings that matter on this hardware and that LiteAura writes into the
engine config: `--prefill 512` (auto picks 1536, 2.4x slower on gfx1012;
**768 faults the GPU** and ROCm stays dead until a reboot), `--kv int8`,
`--spec 2`, 16K context, `HSA_OVERRIDE_GFX_VERSION=10.1.0`.
