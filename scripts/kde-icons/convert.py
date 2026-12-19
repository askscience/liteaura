#!/usr/bin/env python3
"""kde-icons/convert.py — curate the app's KDE-derived icon sets.

Reads a mapping and, for each entry, sanitizes and normalizes a source SVG
from the (GPL-3.0) upstream icon themes into a clean, inline-safe icon.

Sets:
  base (default)   mapping.json → web/ui/icons/   (Slot-Beauty + in-house)
  infinity         mapping-infinity.json → web/ui/iconsets/infinity/
  infinity-dark    mapping-infinity.json → web/ui/iconsets/infinity-dark/
  frostedglass     mapping-frostedglass.json → web/ui/iconsets/frostedglass/

Why sanitize:
  * Symbolic KDE SVGs embed ``<defs><style>.ColorScheme-Text{color:#..}</style>``.
    Inlined into the page that <style> is global — it recolours the icon to a
    fixed grey and leaks onto every other icon. We strip all styling and force
    ``fill/stroke="currentColor"`` so the glyph follows the host theme.
  * Most files carry no ``viewBox`` (only width/height), so they cannot scale.
  * Inkscape/sodipodi namespaces, metadata, comments and cdata are noise.
  * Some upstream artwork (Infinity folders) embeds ~10 MB of base64 rasters and
    blur filters; stripping those leaves a few KB of vector.

Coloured entries (``"color": true``) keep their original fills — only the
<style> block is removed. Each set also gets an ``index.json`` listing the
names it ships plus a tint palette per coloured icon; ``--index`` refreshes the
catalog (INDEX.md) and that metadata.

Usage:
  python3 scripts/kde-icons/convert.py                       # base set
  python3 scripts/kde-icons/convert.py --index               # catalog + index.json
  python3 scripts/kde-icons/convert.py --set infinity        # generate a set
  python3 scripts/kde-icons/convert.py --set infinity --check
  python3 scripts/kde-icons/convert.py --set frostedglass
  python3 scripts/kde-icons/convert.py --variant light --out web/themes/light/icons
  python3 scripts/kde-icons/convert.py --export-sources      # copy curated sources
                                                             # into source/{dark,light}
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts" / "kde-icons"
SETS = ROOT / "assets" / "iconsets"
DARK_SRC = SETS / "Slot-Beauty-Dark-Icons-V-3"
# The repository copy of the light set is places-only; its folder artwork is
# also copied into the curated source tree so generation never needs the 180 MB
# raw sets. `LIGHT_SRC` is the raw root, `CURATED_LIGHT` the committed copy.
LIGHT_SRC = SETS / "Slot-Beauty-Light-Icons"
CURATED = SCRIPTS / "source"
CURATED_DARK = CURATED / "dark"
CURATED_LIGHT = CURATED / "light"
DEFAULT_OUT = ROOT / "web" / "ui" / "icons"
MAPPING = SCRIPTS / "mapping.json"

# --- additional icon sets -------------------------------------------------
# Infinity (github.com/rogts/infinity-icon-theme, GPL-3.0) is curated by
# `mapping-infinity.json`; `fetch-infinity.py` materialises the raw sources
# under assets/iconsets/Infinity/ (git-ignored). Both variants share the
# monochrome actions/status/devices art; they differ in coloured artwork.
INFINITY = SETS / "Infinity"
INFINITY_MAPPING = SCRIPTS / "mapping-infinity.json"
INFINITY_SETS = {
    "infinity": {"out": ROOT / "web" / "ui" / "iconsets" / "infinity", "variant": "light"},
    "infinity-dark": {"out": ROOT / "web" / "ui" / "iconsets" / "infinity-dark", "variant": "dark"},
}
# FrostedGlass (store.kde.org/p/2383782, GPL-3.0) is curated by hand in
# `mapping-frostedglass.json`; `fetch-frostedglass.py` extracts the release
# under assets/iconsets/FrostedGlass/ (git-ignored). One variant for both theme
# modes. Its glass look *is* the blur/drop-shadow/grain filters, so they are
# kept, and the many defs each file carries but never uses are pruned.
FROSTEDGLASS = SETS / "FrostedGlass"
FROSTEDGLASS_MAPPING = SCRIPTS / "mapping-frostedglass.json"
FROSTEDGLASS_OUT = ROOT / "web" / "ui" / "iconsets" / "frostedglass"

# Base palette for the coloured folder (kept as a fallback when a set ships no
# palette metadata).
FOLDER_BLUES = ["#3a435f", "#2c5ba0", "#4077cb", "#4b7fcd", "#5294e2", "#739bd9"]

SVG_NS = "http://www.w3.org/2000/svg"
XLINK_NS = "http://www.w3.org/1999/xlink"
ET.register_namespace("", SVG_NS)
ET.register_namespace("xlink", XLINK_NS)

# Elements that are pure noise once inlined.
_DROP_TAGS = {"metadata", "style", "namedview", "defs"}

# Namespaced (sodipodi/inkscape) attributes are export noise; keep xlink.
_DROP_ATTR_NS = (
    "{http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd}",
    "{http://www.inkscape.org/namespaces/inkscape}",
)


def _localname(tag: str) -> str:
    return tag.rsplit("}", 1)[-1]


def _defs_has_paint(el: ET.Element) -> bool:
    """True if a <defs> carries real paint (gradient/pattern) worth keeping."""
    return any(_localname(c.tag) in ("linearGradient", "radialGradient", "pattern", "filter")
               for c in el.iter())


def _strip_style_and_color(root: ET.Element, keep_color: bool,
                           keep_filters: bool = False) -> None:
    """Remove <style>, class attrs and hard-coded colors.

    For symbolic icons we rewrite fill/stroke to currentColor. For coloured
    artwork we keep the fills but still drop the (global, leaking) <style>.
    """
    # Drop pure-noise subtrees. <defs> goes too: in these symbolic icons it only
    # ever held the ColorScheme <style>. If a source carries a real gradient/
    # pattern/filter def it is kept (future-proofing; no effect today).
    for parent in list(root.iter()):
        for child in list(parent):
            if _localname(child.tag) in _DROP_TAGS and not _defs_has_paint(child):
                parent.remove(child)

    # Coloured artwork (folders) embeds a redundant base64 raster plus blur
    # filters behind the real vector paths. Drop those: they are tens of KB of
    # dead weight inline, and the vectors alone reproduce the folder.
    for parent in list(root.iter()):
        for child in list(parent):
            if _localname(child.tag) == "image":
                parent.remove(child)
    for parent in list(root.iter()):
        for child in list(parent):
            if _localname(child.tag) == "filter" and not keep_filters:
                parent.remove(child)
    for el in root.iter():
        style = el.attrib.get("style", "")
        if style and "url(#filter" in style and not keep_filters:
            # Strip filter-image references, keep the rest of the declaration.
            decls = [d for d in style.split(";") if "url(#filter" not in d]
            if decls:
                el.set("style", "; ".join(d.strip() for d in decls if d.strip()))
            else:
                el.attrib.pop("style", None)

    for el in root.iter():
        # Inkscape/presentation class hooks are meaningless without the style.
        el.attrib.pop("class", None)
        for pre in _DROP_ATTR_NS:
            for attr in [a for a in el.attrib if a.startswith(pre)]:
                el.attrib.pop(attr, None)
        style = el.attrib.get("style", "")
        # Remove color/fill declarations from inline style; keep geometry ones.
        kept = []
        for decl in style.split(";"):
            prop = decl.split(":", 1)[0].strip().lower()
            if prop in ("color", "fill", "stroke", "stroke-width"):
                if keep_color and prop in ("fill", "stroke"):
                    kept.append(decl.strip())
                continue
            if decl.strip():
                kept.append(decl.strip())
        if kept:
            el.set("style", "; ".join(kept))
        else:
            el.attrib.pop("style", None)

        if keep_color:
            continue

        fill = el.attrib.get("fill")
        stroke = el.attrib.get("stroke")
        if fill and fill not in ("none", "currentColor") and not fill.startswith("url("):
            el.set("fill", "currentColor")
        if stroke and stroke not in ("none", "currentColor") and not stroke.startswith("url("):
            el.set("stroke", "currentColor")


def _source_box(root: ET.Element) -> str | None:
    """The source's own coordinate box, preferring an explicit viewBox.

    KDE symbolic icons are drawn on a 16×16 grid, but the app's `.ui-icon`
    does not care about the absolute size — only that the art fills its
    viewBox. Copying the source box verbatim (rather than forcing 24×24) is
    what keeps the glyph centred and correctly scaled.
    """
    vb = root.attrib.get("viewBox", "").strip()
    if vb:
        return vb
    w = root.attrib.get("width")
    h = root.attrib.get("height")
    if w and h:
        try:
            return f"0 0 {float(w):g} {float(h):g}"
        except ValueError:
            return None
    return None


def _normalize_root(root: ET.Element, keep_color: bool) -> None:
    box = _source_box(root) or "0 0 24 24"
    # Inkscape sometimes leaves a non-zero-origin viewBox; nothing else needs it.
    root.set("viewBox", box)
    root.attrib.pop("width", None)
    root.attrib.pop("height", None)
    root.set("aria-hidden", "true")
    if not keep_color:
        # A gentle default; individual shapes may override with their own fill.
        root.set("fill", "currentColor")
    # xmlns is emitted by ElementTree; drop export-only attributes.
    for attr in ("version", "id", "sodipodi:docname", "inkscape:version"):
        root.attrib.pop(attr, None)


_URL_REF = re.compile(r"url\(\s*['\"]?#([^'\")\s]+)")


def _referenced_ids(el: ET.Element) -> set[str]:
    """Ids an element points at through url(#…) or href="#…"."""
    refs = set()
    for key, value in el.attrib.items():
        refs.update(_URL_REF.findall(value))
        if _localname(key) == "href" and value.startswith("#"):
            refs.add(value[1:])
    return refs


def _prune_unused_defs(root: ET.Element) -> int:
    """Drop definitions nothing renders through, and empty <defs>.

    A def counts as used when the drawn tree (outside <defs>) references it,
    directly or through another used def (a gradient's href, a filter in a
    mask). Returns how many elements were removed.
    """
    defs = [d for d in root.iter() if _localname(d.tag) == "defs"]
    defined = {}
    for d in defs:
        for child in d:
            if child.get("id"):
                defined[child.get("id")] = child
    in_defs = {id(el) for d in defs for el in d.iter()}
    used: set[str] = set()
    for el in root.iter():
        if id(el) not in in_defs:
            used |= _referenced_ids(el)
    queue = list(used)
    while queue:
        node = defined.get(queue.pop())
        if node is None:
            continue
        for el in node.iter():
            for ref in _referenced_ids(el) - used:
                used.add(ref)
                queue.append(ref)
    removed = 0
    for d in defs:
        for child in list(d):
            if child.get("id") not in used:
                d.remove(child)
                removed += 1
    for parent in list(root.iter()):
        for child in list(parent):
            if _localname(child.tag) == "defs" and len(child) == 0:
                parent.remove(child)
    return removed


_NUMBER = re.compile(r"-?\d+\.\d+")


def _round_paths(root: ET.Element, places: int = 3) -> None:
    """Write path coordinates without padding zeros ("35.200" → "35.2").

    Three decimals is what the sources carry: the output renders pixel for
    pixel like them (two decimals moved a few edge pixels), only shorter.
    """
    def short(m: re.Match) -> str:
        text = f"{round(float(m.group(0)), places):.{places}f}".rstrip("0").rstrip(".")
        return "0" if text in ("-0", "") else text
    for el in root.iter():
        for key in ("d", "points"):
            value = el.attrib.get(key)
            if value:
                el.set(key, _NUMBER.sub(short, value))


def _dedupe_paths(root: ET.Element) -> int:
    """Write an outline drawn more than once a single time, as a def + <use>.

    FrostedGlass draws its squircle tile five to eight times per icon (shadow,
    face, rim, gloss…), a third of the set's bytes. Every attribute but `d`
    moves to the <use>: fill/stroke inherit into the copy, while filter,
    opacity, transform and clip-path apply to the <use> exactly as they did
    to the path (same bounding box). Paths inside a clipPath stay as they are.
    """
    parent_of = {c: p for p in root.iter() for c in p}
    def inside_clip(el: ET.Element) -> bool:
        while el in parent_of:
            el = parent_of[el]
            if _localname(el.tag) == "clipPath":
                return True
        return False
    groups: dict[str, list[ET.Element]] = {}
    for el in root.iter():
        if _localname(el.tag) == "path" and el.get("d") and not inside_clip(el):
            groups.setdefault(el.get("d"), []).append(el)
    shared = [(d, els) for d, els in groups.items() if len(els) > 1 and len(d) > 80]
    if not shared:
        return 0
    defs = next((c for c in root if _localname(c.tag) == "defs"), None)
    if defs is None:
        defs = ET.Element(f"{{{SVG_NS}}}defs")
        root.insert(0, defs)
    taken = {el.get("id") for el in root.iter() if el.get("id")}
    replaced = 0
    for n, (d, els) in enumerate(shared):
        pid = f"o{n}"
        while pid in taken:
            pid += "_"
        taken.add(pid)
        ET.SubElement(defs, f"{{{SVG_NS}}}path", {"id": pid, "d": d})
        for el in els:
            parent = parent_of[el]
            use = ET.Element(f"{{{SVG_NS}}}use",
                             {k: v for k, v in el.attrib.items() if k != "d"})
            use.set("href", f"#{pid}")
            use.tail = el.tail
            parent.insert(list(parent).index(el), use)
            parent.remove(el)
            replaced += 1
    return replaced


def convert(src: Path, dst: Path, keep_color: bool, keep_filters: bool = False,
            prune_defs: bool = False) -> None:
    tree = ET.parse(src)
    root = tree.getroot()
    _strip_style_and_color(root, keep_color, keep_filters)
    if prune_defs:
        _prune_unused_defs(root)
        _round_paths(root)
        _dedupe_paths(root)
    _normalize_root(root, keep_color)
    dst.parent.mkdir(parents=True, exist_ok=True)
    # Write a compact single-line SVG.
    xml = ET.tostring(root, encoding="unicode")
    xml = re.sub(r">\s+<", "><", xml).strip() + "\n"
    dst.write_text(xml, encoding="utf-8")


def _themes_for(entry: dict) -> list[str] | None:
    """Return the theme list an entry targets, or None for 'all themes'."""
    themes = entry.get("themes")
    if themes is True or themes == "*":
        return None
    if isinstance(themes, list):
        return themes
    return None


def resolve_sources(entry: dict) -> tuple[Path, Path | None]:
    """(dark source, light source) for an entry, preferring curated copies."""
    dark = CURATED_DARK / entry["src"]
    if not dark.exists():
        dark = DARK_SRC / entry["src"]
    light = None
    light_rel = entry.get("light_src")
    if light_rel:
        light = CURATED_LIGHT / Path(light_rel).name
        if not light.exists():
            light = SETS / light_rel
    return dark, light


def generate(out_root: Path, variant: str, only_themes: list[str] | None) -> int:
    """Generate icons. ``variant`` is 'dark' (shared) or 'light' (per-theme)."""
    entries = json.loads(MAPPING.read_text(encoding="utf-8"))
    n = 0
    for group in ("hud", "ui", "apps"):
        for entry in entries[group]:
            keep_color = bool(entry.get("color"))
            themes = _themes_for(entry)
            if variant == "dark":
                # Coloured entries restricted to a theme list live only there.
                if keep_color and themes:
                    continue
            else:  # light variant: only coloured, theme-scoped entries
                if not (keep_color and themes and only_themes and set(only_themes) & set(themes)):
                    continue
            dark, light = resolve_sources(entry)
            src = light if (variant == "light" and light and light.exists()) else dark
            if not src or not src.exists():
                print(f"  ! missing source for {entry['dst']}: {src}", file=sys.stderr)
                continue
            convert(src, out_root / entry["dst"], keep_color)
            n += 1
    return n


def export_sources() -> int:
    """Copy the curated SVG sources into scripts/kde-icons/source/{dark,light}."""
    entries = json.loads(MAPPING.read_text(encoding="utf-8"))
    n = 0
    for group in ("hud", "ui", "apps"):
        for entry in entries[group]:
            dark, light = resolve_sources(entry)
            for src, dest_root in ((dark, CURATED_DARK), (light, CURATED_LIGHT)):
                if not src or not src.exists():
                    continue
                # Keep the source's own filename under the curated tree.
                dest = dest_root / Path(entry["src"]).name
                dest.parent.mkdir(parents=True, exist_ok=True)
                if src.resolve() == dest.resolve():
                    continue  # already the curated copy
                shutil.copyfile(src, dest)
                n += 1
    return n


def check(out_root: Path) -> int:
    """Validate generated icons: no <style>, no ColorScheme, has a viewBox."""
    entries = json.loads(MAPPING.read_text(encoding="utf-8"))
    problems = 0
    checked = 0
    for group in ("hud", "ui", "apps"):
        for entry in entries[group]:
            keep_color = bool(entry.get("color"))
            path = out_root / entry["dst"]
            if not path.exists():
                print(f"  ! missing generated icon: {path}", file=sys.stderr)
                problems += 1
                continue
            checked += 1
            problems += _check_one(path, keep_color)
    print(f"checked {checked} icons, {problems} problem(s)")
    return problems


def _check_one(path: Path, keep_color: bool) -> int:
    problems = 0
    text = path.read_text(encoding="utf-8")
    if "<style" in text:
        print(f"  ! <style> leaked into {path}", file=sys.stderr)
        problems += 1
    if "ColorScheme" in text:
        print(f"  ! ColorScheme class leaked into {path}", file=sys.stderr)
        problems += 1
    if "viewBox" not in text:
        print(f"  ! no viewBox in {path}", file=sys.stderr)
        problems += 1
    if not keep_color and "currentColor" not in text:
        print(f"  ! symbolic icon without currentColor: {path}", file=sys.stderr)
        problems += 1
    return problems


GROUPS = ("hud", "ui", "apps", "artifacts", "insights")
TITLES = {
    "hud": "HUD (top bar status)",
    "ui": "UI / Files",
    "apps": "Plugin / app icons",
    "artifacts": "Artifact icons",
    "insights": "Insight icons",
}
USAGE = {
    "hud": "Status chips in the top bar and their menus (Wi-Fi, Ethernet, "
           "Bluetooth, sound, battery). Symbolic, follow the theme accent.",
    "ui": "Core UI and the Files plugin: windows, folders, file types, "
          "navigation. Folder and lock-file-type glyphs are coloured artwork.",
    "apps": "Default icon for each bundled plugin (`pluginIconEl`), shown in "
            "the top-bar tray, the launcher, the Plugins window and the "
            "window/tile dot.",
    "artifacts": "Traveler artifact dock glyphs (in-house line art).",
    "insights": "Traveler insight card glyphs (weather, places; in-house line art).",
}


def _hex_luminance(hexstr: str) -> float:
    h = hexstr.lstrip("#")
    r, g, b = (int(h[i:i + 2], 16) for i in (0, 2, 4))
    return (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255


def palette_for(text: str) -> list[list]:
    """A tint palette for coloured artwork: [[hex, luminance position], …].

    Positions run 0.12 (darkest paint) → 0.95 (lightest), the range the runtime
    remaps onto an accent-derived ramp (see ``FOLDER_BLUES`` for the hand-tuned
    original this generalises).
    """
    seen: list[str] = []
    for m in re.findall(r"#[0-9a-fA-F]{6}\b", text):
        c = m.lower()
        if c not in seen:
            seen.append(c)
    if not seen:
        return []
    ranked = sorted(seen, key=_hex_luminance)
    n = len(ranked)
    return [[c, round(0.12 + 0.83 * (i / (n - 1) if n > 1 else 0.5), 3)]
            for i, c in enumerate(ranked)]


def _names_in(out_root: Path, group: str) -> list[str]:
    d = out_root / group
    if not d.exists():
        return []
    return sorted(p.relative_to(out_root).with_suffix("").as_posix()
                  for p in d.rglob("*.svg"))


def _looks_colored(text: str) -> bool:
    return bool(re.search(r"#[0-9a-fA-F]{6}\b", text))


def write_set_index(out_root: Path, names: dict[str, list[str]],
                    tint: dict[str, list], set_name: str, variant: str) -> None:
    """Runtime membership + tint metadata for one set (/ui/iconsets/<set>)."""
    data = {"set": set_name, "variant": variant, "names": names, "tint": tint}
    (out_root / "index.json").write_text(
        json.dumps(data, separators=(",", ":")) + "\n", encoding="utf-8")


def write_index(out_root: Path) -> int:
    """Write ``INDEX.md`` + ``index.json`` — the browsable icon catalog and the
    runtime membership/tint metadata for a generated set."""
    entries = json.loads(MAPPING.read_text(encoding="utf-8"))
    src_by_dst = {e["dst"]: e.get("src")
                  for g in ("hud", "ui", "apps") for e in entries[g]}
    lines: list[str] = []
    lines.append("<!-- GENERATED by scripts/kde-icons/convert.py --index — do not edit. -->")
    lines.append("")
    lines.append("# Shared icon catalog (`/ui/icons/`)")
    lines.append("")
    lines.append("Every name below resolves through the active icon set "
                 "(`/ui/iconsets/<set>/`), a theme override "
                 "(`/themes/<theme>/icons/`), then `/ui/icons/`. Use it from JS "
                 "with `icon('group/name')` or `setIcon(el, 'group/name')`, or "
                 "from HTML with `<span data-icon=\"group/name\">`.")
    lines.append("")
    lines.append("Curation: the KDE **Slot-Beauty** set "
                 "([L4ki/Slot-Plasma-Themes](https://github.com/L4ki/Slot-Plasma-Themes), "
                 "GPL-3.0) and the **Infinity** set "
                 "([rogts/infinity-icon-theme](https://github.com/rogts/infinity-icon-theme), "
                 "GPL-3.0), regenerated with `scripts/kde-icons/convert.py`. "
                 "Symbolic icons are `currentColor`; coloured artwork follows the "
                 "user's accent when *Accent-tinted icons* is on.")
    lines.append("")
    for group in GROUPS:
        names = _names_in(out_root, group)
        if not names:
            continue
        lines.append(f"## {TITLES[group]}")
        lines.append("")
        lines.append(USAGE[group])
        lines.append("")
        lines.append("| Icon | Name | Source |")
        lines.append("|---|---|---|")
        for name in names:
            dst = f"{name}.svg"
            src = src_by_dst.get(dst)
            text = (out_root / dst).read_text(encoding="utf-8")
            note = " *(coloured)*" if _looks_colored(text) else ""
            lines.append(f"| ![]({dst}) | `{name}` | `{src or '— in-house'}`{note} |")
        lines.append("")
    lines.append("## Using an icon in a plugin")
    lines.append("")
    lines.append("A plugin should *not* ship its own icon unless it is a bundled "
                 "app: the shared `apps/<name>` icon is the plugin's identity, and "
                 "`pluginIconEl` falls back to the plugin's `web/icon.svg` and then "
                 "`ui/puzzle`. Inside a plugin window, reuse the names above "
                 "(e.g. `ui/save`, `ui/trash`, `ui/folder-open`) instead of drawing "
                 "new SVG.")
    lines.append("")
    (out_root / "INDEX.md").write_text("\n".join(lines) + "\n", encoding="utf-8")

    names: dict[str, list[str]] = {}
    tint: dict[str, list] = {}
    for group in GROUPS:
        gnames = _names_in(out_root, group)
        if not gnames:
            continue
        names[group] = gnames
        for name in gnames:
            text = (out_root / f"{name}.svg").read_text(encoding="utf-8")
            if _looks_colored(text):
                pal = palette_for(text)
                if pal:
                    tint[name] = pal
    write_set_index(out_root, names, tint, out_root.name, "base")
    print(f"wrote {out_root / 'INDEX.md'} and {out_root / 'index.json'} "
          f"({sum(len(v) for v in names.values())} names)")
    return 0


# --- Infinity set ---------------------------------------------------------

def infinity_source(entry: dict, variant: str) -> tuple[Path | None, str | None]:
    """Resolve a mapping entry to a source file, falling back across variants."""
    light = INFINITY / "infinity"
    dark = INFINITY / "infinity-dark"
    src = entry.get("src")
    src_dark = entry.get("src_dark")
    if variant == "dark":
        cands = [(dark, src_dark), (dark, src), (light, src_dark), (light, src)]
    elif entry.get("src_is_dark"):
        cands = [(dark, src), (light, src), (dark, src_dark)]
    else:
        cands = [(light, src), (dark, src), (light, src_dark), (dark, src_dark)]
    for base, rel in cands:
        if rel and (base / rel).exists():
            return base / rel, rel
    return None, None


def frostedglass_source(entry: dict, variant: str) -> tuple[Path | None, str | None]:
    """Resolve a FrostedGlass entry, refusing links that leave the tree."""
    rel = entry.get("src")
    if not rel:
        return None, None
    path = FROSTEDGLASS / rel
    real = path.resolve()
    if not path.exists() or FROSTEDGLASS.resolve() not in real.parents:
        return None, None
    return real, rel


# Every set beyond the base catalog: mapping, output, variant and how a
# mapping entry finds its source.
EXTRA_SETS = {
    **{name: {**cfg, "mapping": INFINITY_MAPPING, "source": infinity_source}
       for name, cfg in INFINITY_SETS.items()},
    "frostedglass": {"out": FROSTEDGLASS_OUT, "variant": "light",
                     "mapping": FROSTEDGLASS_MAPPING, "source": frostedglass_source,
                     "keep_filters": True, "prune_defs": True},
}


def generate_infinity(set_name: str) -> int:
    cfg = EXTRA_SETS[set_name]
    variant = cfg["variant"]
    out_root = cfg["out"]
    entries = json.loads(cfg["mapping"].read_text(encoding="utf-8"))
    names: dict[str, list[str]] = {"hud": [], "ui": [], "apps": []}
    tint: dict[str, list] = {}
    n = 0
    for group in ("hud", "ui", "apps"):
        for entry in entries[group]:
            src, rel = cfg["source"](entry, variant)
            if not src:
                print(f"  ! no source for {entry['dst']} ({set_name})", file=sys.stderr)
                continue
            dst = out_root / entry["dst"]
            keep_color = bool(entry.get("color"))
            convert(src, dst, keep_color, cfg.get("keep_filters", False),
                    cfg.get("prune_defs", False))
            n += 1
            name = entry["dst"][:-4]
            names[group].append(name)
            if keep_color:
                pal = palette_for(dst.read_text(encoding="utf-8"))
                if pal:
                    tint[name] = pal
    for group in names:
        names[group].sort()
    write_set_index(out_root, names, tint, set_name, variant)
    print(f"generated {n} icon(s) -> {out_root}")
    return n


def check_infinity(set_name: str) -> int:
    cfg = EXTRA_SETS[set_name]
    out_root = cfg["out"]
    entries = json.loads(cfg["mapping"].read_text(encoding="utf-8"))
    index_path = out_root / "index.json"
    problems = 0
    checked = 0
    if not index_path.exists():
        print(f"  ! missing {index_path}", file=sys.stderr)
        problems += 1
        index = {"names": {}}
    else:
        index = json.loads(index_path.read_text(encoding="utf-8"))
    for group in ("hud", "ui", "apps"):
        for entry in entries[group]:
            path = out_root / entry["dst"]
            if not path.exists():
                print(f"  ! missing generated icon: {path}", file=sys.stderr)
                problems += 1
                continue
            checked += 1
            problems += _check_one(path, bool(entry.get("color")))
    listed = {n for g in index.get("names", {}).values() for n in g}
    for group in ("hud", "ui", "apps"):
        for entry in entries[group]:
            name = entry["dst"][:-4]
            if (out_root / entry["dst"]).exists() and name not in listed:
                print(f"  ! {name} missing from index.json", file=sys.stderr)
                problems += 1
    print(f"checked {checked} icons, {problems} problem(s)")
    return problems


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--set", dest="set_name",
                    choices=("base", "infinity", "infinity-dark", "frostedglass"),
                    default="base",
                    help="which set to generate (default: base /ui/icons)")
    ap.add_argument("--variant", choices=("dark", "light"), default="dark")
    ap.add_argument("--out", type=Path, default=None,
                    help="output root (default: web/ui/icons)")
    ap.add_argument("--themes", default=None,
                    help="comma-separated theme names for the light variant")
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--export-sources", action="store_true")
    ap.add_argument("--index", action="store_true",
                    help="write the catalog INDEX.md + index.json")
    args = ap.parse_args(argv)

    if args.set_name != "base":
        if args.export_sources:
            print("--export-sources only applies to --set base", file=sys.stderr)
            return 2
        if args.check:
            return 1 if check_infinity(args.set_name) else 0
        if args.index:
            return write_index(EXTRA_SETS[args.set_name]["out"])
        generate_infinity(args.set_name)
        return 0

    if args.export_sources:
        n = export_sources()
        print(f"exported {n} curated source SVG(s) into {CURATED}")
        return 0

    if args.index:
        return write_index(args.out or DEFAULT_OUT)

    out_root = args.out or DEFAULT_OUT
    themes = args.themes.split(",") if args.themes else None
    if args.check:
        return 1 if check(out_root) else 0

    n = generate(out_root, args.variant, themes)
    print(f"generated {n} icon(s) -> {out_root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
