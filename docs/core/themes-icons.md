# Themes & icons

Two systems keep plugin output visually consistent with the user's theme and
accent: the **theme layer** (`web/themes/`), the **selectable icon sets**
(`web/ui/iconsets/`) and the **base icon catalog** (`web/ui/icons/`).

---

## Themes

A theme is a folder under `web/themes/<name>/`. Installed themes are listed in
[`web/themes/themes.json`](../../web/themes/themes.json).

| File | Role |
|---|---|
| `theme.json` | Manifest: display name, mode (dark/light), etc. |
| `tokens.css` | Design tokens (`--accent`, surfaces, text, spacing, radii). |
| `components.css` | Component styling (`web/ui/ui.css` overrides). |
| `app.css` | Theme-specific overrides (declared via `"app"` in `theme.json`). |
| `icons/` | Optional per-theme **icon overrides** (SVG, `currentColor`). |

Bundled themes: **Dusk** (light windows on a photographic desktop, the
default) and **Ink** (near-black). Both are built on one shared skin,
`web/themes/editorial/` (not a theme itself — each theme's `components.css` and
`app.css` import it, and its `tokens.css` colours it). A stored choice of a
retired theme (pitch, noir, neumorphic → Ink; light, neumorphic-light → Dusk) is
carried over by `theme-loader.js` / `early-theme.js`.

`theme.json` may also declare:

| Key | Meaning |
|---|---|
| `defaultBackground` | The built-in wallpaper (`background.js` preset id) used while the user has not picked one. |
| `icons` | `false`, `true`, or the list of icon names the theme ships under `icons/` (only those are looked up there). |

### Centralized scrollbar

The single scrollbar for the whole app lives in
[`web/ui/ui.css`](../../web/ui/ui.css): one `::-webkit-scrollbar` recipe plus
the standard `scrollbar-width`/`scrollbar-color`, driven by the
`--scrollbar-size`, `--scrollbar-thumb`, `--scrollbar-thumb-hover` and
`--scrollbar-track` tokens. Windows and plugins never ship their own scrollbar
styling — they inherit this one. A theme retunes the tokens; a surface that
intentionally hides its bar opts out with `scrollbar-width: none` and a matching
`::-webkit-scrollbar { display: none }`.

### Live switching

[`web/ui/theme-loader.js`](../../web/ui/theme-loader.js) loads a theme by
swapping the `#theme-tokens` and `#theme-components` `<link>` elements and then
the app-level `#theme-app` link. The inline bootstrap in `index.html` applies the
stored theme before first paint. A change dispatches a **`theme:change`** window
event so live surfaces (maps, canvases, glow) can repaint.

Interactive changes (the top bar's theme button, Settings → Appearance → Theme)
go through [`web/ui/themeTransition.js`](../../web/ui/themeTransition.js):
`switchTheme(name, { origin })` wraps `setTheme()` in a view transition and only
lets the new state be captured once the three theme `<link>`s have loaded (1 s
cap each), so the page never shows half-styled. The transition follows the
motion language — a rising curtain (kinetic), a circle opening from `origin`
(fluid), the old desk receding (depth); see `web/ui/motion.css`. Without the
View Transitions API, or with reduced motion, it is a plain `setTheme()`.

### Accent & gradient

[`web/ui/appearance.js`](../../web/ui/appearance.js) owns the per-user accent
colour and gradient. It writes the CSS custom properties and dispatches
**`appearance:change`**, which repaints everything including the map's route
colours and the voice bar glow. Settings → Appearance exposes them.

It also derives the **focus-mode palette** — `--focus-ring` (a conic wheel, the
frame of a focused window) and `--focus-bar` (the tray underline) — from the
theme's *whole* `accents` list rather than the one accent the user picked, so a
focused window wears every colour the theme offers. Themes declare them in
`theme.json`; see [`web/themes/README.md`](../../web/themes/README.md) for the
contract and [desktop.md § Focus mode](desktop.md#focus-mode) for where it shows.

---

## The icon library

There is **one** icon library at [`web/ui/icons/`](../../web/ui/icons): the
base catalog every name resolves to. On top of it sit **selectable icon
sets** (`web/ui/iconsets/<set>/`), and a theme may still override individual
glyphs. The HUD, the core windows, the desktop, Files and every plugin's
identity glyph come from this chain. Browse the catalog in
[`web/ui/icons/INDEX.md`](../../web/ui/icons/INDEX.md) and the prose guide in
[`web/ui/icons/README.md`](../../web/ui/icons/README.md).

### Icon sets

The user picks the set in *Settings → Appearance → Icon set* (stored globally,
like the theme):

- **Infinity** (coloured) — curated from the GPL-3.0
  [Infinity icon theme](https://github.com/rogts/infinity-icon-theme), a
  Breeze-derived KDE theme. Light/dark artwork follows the active theme's mode
  automatically.
- **FrostedGlass** (glass) — curated from the GPL-3.0
  [FrostedGlass icon theme](https://store.kde.org/p/2383782) by slawomir, a
  GNOME theme of frosted-glass app tiles. It ships the plugin identity icons,
  the folders, the file types and the trash; one artwork serves light and dark
  themes, and every other name falls back to the base set. Its blur, shadow
  and grain filters are the look, so they are kept.
- **Slot-Beauty** (monochrome, the default) — the KDE
  [Slot-Beauty](https://github.com/L4ki/Slot-Plasma-Themes) line set the app
  was originally built on; this is the base `/ui/icons/` catalog.

Each set ships an `index.json` listing the names it provides plus a **tint
palette** for every coloured glyph. *Settings → Appearance → Accent-tinted
icons* (off by default, so sets show their native colours) remaps those
palettes onto an accent-derived ramp, so folders and coloured icons follow the
accent live.

### Resolution

[`web/ui/icon.js`](../../web/ui/icon.js) resolves an icon **by name**:

1. the active icon set at `/ui/iconsets/<set>/<name>.svg`, when it ships one,
2. the active theme's override at `/themes/<theme>/icons/<name>.svg`, else
3. the shared base icon at `/ui/icons/<name>.svg`.

Sets and themes therefore only carry the glyphs they draw differently; the
base catalog guarantees every name always resolves.

An icon is inlined as SVG markup, so the ids it defines (gradients, masks,
clip paths) live in the page's one id space. Many glyphs of a set reuse the
same ids (every Infinity folder names its gradients alike), and a page with
several of them painted each one with the first one's colours. `icon.js`
therefore suffixes every id an icon defines, and the `url(#…)`/`href="#…"`
references to it, per element (`scopeSvgIds`); the cached markup stays
unscoped. Plugin icons (`pluginIcon.js`) inline through the same
`setScopedSvg`, and a cloned subtree (the window menu's row icon, the
launcher's window preview) gets fresh ids with `rescopeIcons`: a copy that
kept the original's ids would paint through the original's defs, which draw
nothing while the original is hidden.

Use it in JS:

```js
import { icon, setIcon } from '/ui/index.js';

el.appendChild(icon('ui/folder-open', { size: 16 }));
await setIcon(el, 'ui/save', { size: 16 });
```

…or in static HTML: `<span data-icon="ui/search" data-icon-size="16">` (hydrated
at boot).

**Always reuse a name from the catalog** instead of drawing new SVG: symbolic
icons are `currentColor` and follow the theme for free; coloured artwork only
needs the tint option.

### Namespaces

- `ui/*` — core UI and the Files plugin (`ui/settings`, `ui/puzzle`,
  `ui/close`, `ui/chevron-*`, `ui/search`, `ui/list`, `ui/grid`, `ui/power`,
  `ui/folder`, `ui/folder-music`, `ui/folder-documents`, `ui/file`, `ui/doc`,
  `ui/image`, `ui/video`, `ui/music`, `ui/archive`, `ui/download`,
  `ui/home`, `ui/trash`, `ui/monitor`, …).
- `hud/*` — top-bar chips (`hud/wifi-0…4`, `hud/ethernet`, `hud/bluetooth`,
  `hud/volume-*`, `hud/battery-0…4`, `hud/battery-charging`, `hud/clock`).
- `apps/<plugin>` — plugin identity glyphs (coloured in the Infinity set).
- `artifacts/*` — artifact dock icons resolved through `THEME_ICONS`.
- `insights/*` — traveler insight cards.

### Special folders

The Files plugin gives well-known folders their own coloured glyph:
`ui/folder-documents`, `folder-downloads`, `folder-desktop`, `folder-music`,
`folder-pictures`, `folder-public`, `folder-templates`, `folder-videos`.
Unknown folders use the generic `ui/folder`.

### Curation

The base catalog and the Infinity set are curated by
[`scripts/kde-icons/`](../../scripts/kde-icons):

- `convert.py` — sanitize + normalize SVGs
  (`--set base|infinity|infinity-dark|frostedglass`) and emit each set's
  `index.json` / `INDEX.md`.
- `mapping.json` / `mapping-infinity.json` / `mapping-frostedglass.json` —
  source name → Shiny name.
- `build_infinity_mapping.py` + `fetch-infinity.py` — derive and download the
  Infinity sources into `assets/iconsets/` (git-ignored).
- `fetch-frostedglass.py` — download the FrostedGlass release from the KDE
  store, check its pinned SHA-256 and extract it into `assets/iconsets/`. For
  this set the converter also drops definitions nothing draws and writes an
  outline drawn several times once (`<use>`): 28% fewer bytes, the same
  pixels.

To pull in one more icon, follow `web/ui/icons/README.md`.

---

## Plugin icons

A plugin's identity icon is resolved by
[`web/js/pluginIcon.js`](../../web/js/pluginIcon.js) in this order:

1. the shared library icon mapped to it (`PLUGIN_ICONS` → an `apps/<name>`
   glyph **of the active set**, coloured in the Infinity set),
2. the plugin's own `web/icon.svg` (served at `/plugins/<name>/icon.svg`),
3. the plugin's own `web/icon.png` — a web-app plugin installed from the Craft
   store carries its vendor's app icon this way; the coloured sets show it as
   published, while the monochrome set converts it to grayscale so it matches
   the line glyphs,
4. the core-window icon (Settings → `ui/settings`, Plugins → `apps/plugins`,
   four tiles with a plus; the live Installer has `apps/installer`, a drive
   with a down arrow),
5. the fallback `ui/puzzle`.

Bundled plugins all have a curated `apps/<name>` icon. A third-party plugin can
ship `web/icon.svg`. The style for those is deliberately bolder than the thin
theme icons (which paint at 16–20px): `stroke-width="2"` on a 24×24 grid, round
caps/joins, soft corners, one filled accent, tight framing. Keep it
single-colour and script-free — core inlines the file and rejects `<script>`,
`on*=` handlers and `javascript:` URLs.

The resolved icon appears in the **top-bar plugin tray** (grouped by manifest
`category`), the **launcher**, the window/tile dot, and the **Plugins window**.
It repaints live when the icon set or accent-tint option changes.

---

## The ambient window glow

Every plugin window carries a soft ambient glow behind its content, installed by
core ([`web/ui/components/glow.js`](../../web/ui/components/glow.js) + the
`.tile-glow` block in `web/css/tiles.css`). Two tiers:

- **Tier 0** — a seeded two-blob radial gradient from the user's accent plus a
  per-window partner hue. Free for every window.
- **Tier 1** — the plugin's real subject (artwork, PDF page, photo, map view)
  via `setTileGlow`, `setTileGlowFromUrl`, `glowGradient` or `glowFromDrawable`
  from the UI library.

The blur is **baked once at thumbnail size** (no per-frame CSS `blur()`), which
is why it is cheap. Light themes brighten instead of darken. The map uses the
**rim** variant (drawn on top, masked to the edges). Settings → Appearance →
*Blurred window background* removes it globally by hiding `.tile-glow`; plugins
never check the flag. A theme tunes it with the `.tile` tokens
`--glow-brightness`, `--glow-opacity`, `--glow-permeability`, `--glow-veil`.

See [plugin UI conventions](../plugins/authoring.md#window-surface) and
[PLUGINS.md §19](../../PLUGINS.md).
