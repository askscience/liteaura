#!/usr/bin/env bash
# Build liteaura-strata-rdna1: the Strata engine for AMD RDNA1 GPUs
# (gfx1010/1011/1012, e.g. the Radeon Pro 5500M of the 16" MacBook Pro),
# built against Debian's ROCm packages, plus Strata's API server and the
# tools that convert the model. LiteAura downloads the model itself
# (Settings › Assistant › Local model); the package holds no weights.
#
#   scripts/build-strata-deb.sh                 # clone the pinned commit
#   STRATA_SRC=~/strata scripts/build-strata-deb.sh   # or a local clone
#
# Needs: git, cmake, ninja, clang++-17, hipcc and the ROCm -dev packages
# (libamdhip64-dev, libhipblas-dev, librocblas-dev). Rootless.
set -euo pipefail

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
BUILD=${LITEAURA_STRATA_BUILD:-$HOME/liteaura-iso/strata}
OUT=${LITEAURA_DEB_OUT:-$HOME/liteaura-iso/deb/out}
COMMIT=$(cat "$REPO/packaging/strata/STRATA_COMMIT")
SRC_URL=${STRATA_SRC:-https://github.com/Niko1221/Strata.git}
# The package version: Strata's commit date and our patch level.
PKG_REV=${STRATA_PKG_REV:-1}
NAME=liteaura-strata-rdna1
JOBS=${JOBS:-$(nproc)}

die() { echo "error: $*" >&2; exit 1; }
for tool in git cmake ninja clang++-17 hipcc dpkg-deb; do
    command -v "$tool" >/dev/null || die "$tool missing"
done
mkdir -p "$BUILD" "$OUT"

# 1. Source: the pinned commit, clean, with the RDNA1 patches.
SRC=$BUILD/src
if [ ! -d "$SRC/.git" ]; then
    git clone --no-checkout "$SRC_URL" "$SRC"
fi
git -C "$SRC" fetch --quiet origin "$COMMIT" 2>/dev/null || git -C "$SRC" fetch --quiet origin
git -C "$SRC" checkout --quiet --force "$COMMIT"
git -C "$SRC" reset --quiet --hard "$COMMIT"
git -C "$SRC" clean --quiet -fdx -e build-hip
for p in "$REPO"/packaging/strata/patches/*.patch; do
    git -C "$SRC" apply "$p" || die "patch $(basename "$p") does not apply to $COMMIT"
done

# 2. Engine: HIP for gfx1010 (Debian's rocBLAS has no gfx1012 kernels; the
# 5500M runs gfx1010 code with HSA_OVERRIDE_GFX_VERSION=10.1.0), q4_lite
# geometry (Qwen4-35B-A3B), AVX2 baseline so it runs on any such Mac.
cmake -S "$SRC/engine" -B "$SRC/build-hip" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DSTRATA_ENABLE_HIP=ON -DSTRATA_ENABLE_CUDA=OFF -DSTRATA_ENABLE_SYCL=OFF \
    -DSTRATA_NATIVE_EXPERTS=ON -DSTRATA_BUILD_TESTS=OFF \
    -DSTRATA_GEOMETRY=q4_lite -DSTRATA_AMD_COMMUNITY_TUNING=ON \
    -DSTRATA_PORTABLE=ON \
    -DCMAKE_HIP_COMPILER=clang++-17 -DCMAKE_HIP_ARCHITECTURES=gfx1010 >/dev/null
cmake --build "$SRC/build-hip" --target strata -j "$JOBS"

# 3. Stage.
PKG=$BUILD/pkg
LIB=$PKG/usr/lib/liteaura-strata
rm -rf "$PKG"
mkdir -p "$PKG/DEBIAN" "$LIB/bin" "$LIB/engine/third_party" "$PKG/usr/share/doc/$NAME"
install -m 0755 "$SRC/build-hip/strata" "$LIB/bin/strata"
strip --strip-unneeded "$LIB/bin/strata" 2>/dev/null || true
# The API server, the control library it imports and the conversion tools.
# Tests, benchmarks and the Windows/Mac launchers stay out.
rsync -a --exclude '__pycache__' --exclude 'tests/' --exclude 'test_*.py' \
    --exclude 'bench/' --exclude '*.bat' --exclude 'setup.py' \
    "$SRC/terminal/" "$LIB/terminal/"
cp -a "$SRC/engine/third_party/strata-gguf-py" "$LIB/engine/third_party/"
find "$LIB" -name '__pycache__' -prune -exec rm -rf {} +
echo "$COMMIT" > "$LIB/STRATA_COMMIT"
install -m 0644 "$SRC/LICENSE" "$PKG/usr/share/doc/$NAME/copyright"
cp "$REPO/packaging/strata/patches/"*.patch "$PKG/usr/share/doc/$NAME/"
install -m 0644 "$REPO/packaging/strata/README.md" "$PKG/usr/share/doc/$NAME/README.md"

DATE=$(git -C "$SRC" show -s --format=%cd --date=format:%Y%m%d "$COMMIT")
VERSION="0.0~git${DATE}.${COMMIT:0:7}-${PKG_REV}"
SIZE=$(du -sk "$PKG/usr" | cut -f1)
cat > "$PKG/DEBIAN/control" <<EOF
Package: $NAME
Version: $VERSION
Architecture: amd64
Maintainer: LiteAura <noreply@localhost>
Installed-Size: $SIZE
Section: misc
Priority: optional
Depends: libc6, libstdc++6, libgcc-s1, libamdhip64-5, libhipblas0, librocblas0, librocsolver0, libhsa-runtime64-1, libamd-comgr2, libnuma1, libfmt10, zlib1g, libzstd1, python3 (>= 3.11), python3-numpy, python3-jinja2, python3-regex, python3-yaml, python3-tqdm, python3-requests, python3-pil, python3-psutil, python3-zstandard, systemd
Homepage: https://github.com/Niko1221/Strata
Description: Strata engine for AMD RDNA1 GPUs (local assistant for LiteAura)
 Strata runs Qwen4-35B-A3B on an 8 GB Radeon (gfx1010-gfx1012) by keeping
 the experts in RAM. LiteAura downloads and converts the model and starts
 the engine when the assistant needs it. Built from Strata $COMMIT with
 patches for HIP 5.7 and RDNA1.
EOF
dpkg-deb --root-owner-group --build "$PKG" "$OUT/${NAME}_${VERSION}_amd64.deb" >/dev/null
echo "$OUT/${NAME}_${VERSION}_amd64.deb"
