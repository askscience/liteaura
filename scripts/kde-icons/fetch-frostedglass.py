#!/usr/bin/env python3
"""fetch-frostedglass.py — download the FrostedGlass icon theme sources.

FrostedGlass (store.kde.org/p/2383782, by slawomir, GPL-3.0) is published on
the KDE store as one tarball. The store hands out a short-lived download link,
so this script first asks the public OCS API for it, then checks the archive
against the pinned SHA-256 of the release the mapping was written for, and
extracts it with tarfile's `data` filter (no absolute paths, no links out of
the tree) into ``assets/iconsets/FrostedGlass/`` (git-ignored). Only the
generated icons under ``web/ui/iconsets/frostedglass/`` are committed.

Run:  python3 scripts/kde-icons/fetch-frostedglass.py
      python3 scripts/kde-icons/fetch-frostedglass.py --tarball path/to.tar.gz
"""

from __future__ import annotations

import argparse
import hashlib
import io
import re
import shutil
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "assets" / "iconsets" / "FrostedGlass"
OCS = "https://api.kde-look.org/ocs/v1/content/data/2383782"
# The release `mapping-frostedglass.json` was curated against.
VERSION = "6.0.53"
SHA256 = "a6099804738f682d8b328daa46354f45c5901be59a26ac432b4f3f348f447487"
UA = {"User-Agent": "liteaura-icon-curator"}


def _get(url: str) -> bytes:
    req = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(req, timeout=180) as res:
        return res.read()


def _download() -> bytes:
    xml = _get(OCS).decode("utf-8", "replace")
    link = re.search(r"<downloadlink1>([^<]+)</downloadlink1>", xml)
    name = re.search(r"<downloadname1>([^<]+)</downloadname1>", xml)
    if not link:
        raise SystemExit("the store answered without a download link")
    if name and VERSION not in name.group(1):
        print(f"  note: the store now offers {name.group(1)}, the mapping is for {VERSION}")
    return _get(link.group(1).replace("&amp;", "&"))


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--tarball", type=Path, help="use an already downloaded archive")
    args = ap.parse_args(argv)

    data = args.tarball.read_bytes() if args.tarball else _download()
    digest = hashlib.sha256(data).hexdigest()
    if digest != SHA256:
        print(f"SHA-256 mismatch: got {digest}, expected {SHA256} ({VERSION}).\n"
              "Upstream published another release: review it, then update VERSION, "
              "SHA256 and the mapping.", file=sys.stderr)
        return 1

    with tempfile.TemporaryDirectory() as tmp:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
            tar.extractall(tmp, filter="data")
        theme = next(Path(tmp).glob("*/FrostedGlass"), None)
        if theme is None:
            print("no FrostedGlass/ directory in the archive", file=sys.stderr)
            return 1
        if OUT.exists():
            shutil.rmtree(OUT)
        OUT.parent.mkdir(parents=True, exist_ok=True)
        shutil.copytree(theme, OUT, symlinks=True)
        for extra in ("LICENSE", "README.md"):
            src = theme.parent / extra
            if src.exists():
                shutil.copyfile(src, OUT / extra)
    print(f"done — FrostedGlass {VERSION} under {OUT}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
