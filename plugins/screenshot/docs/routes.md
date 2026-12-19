# Screenshot routes

All routes need a signed-in user and answer `{ success, data, error }`
(pictures answer the bytes). Capturing and the clipboard copy are refused
for remote clients.

| Method | Path | Body / query | Returns |
|---|---|---|---|
| GET | `/api/screenshot/status` | | `supported`, `session`, `display`, `screen {width, height}`, `clipboard` (wl-copy, or xclip on X11, present), `save_dir`, `save_dir_home`, `remote`, `message` |
| GET | `/api/screenshot/shots` | `?limit=` (max 100) | `shots` (newest first), `count` |
| POST | `/api/screenshot/capture` | `{ mode: "full"\|"region"\|"window", rect?: {x, y, w, h}, title?, by_assistant? }` | the new shot. `rect` is in screen pixels and required for `window`; a `region` without `rect` stores the whole screen, to be cut with `/region`. |
| GET | `/api/screenshot/shots/:id` | | the shot |
| PUT | `/api/screenshot/shots/:id` | `{ items: [...], crop: {x, y, w, h} \| null }` | the shot; replaces the whole edit (items are validated and normalised) |
| DELETE | `/api/screenshot/shots/:id` | `?with_saved=1` also removes the saved file | `{ deleted, id }` |
| POST | `/api/screenshot/shots/:id/region` | `{ x, y, w, h }` (shot pixels) | the shot, its original cut to the region (`mode` becomes `region`, the edit is cleared) |
| GET | `/api/screenshot/shots/:id/original` | | PNG, untouched |
| GET | `/api/screenshot/shots/:id/image` | `?download=1` | PNG with annotations and crop |
| GET | `/api/screenshot/shots/:id/thumb` | | JPEG thumbnail of the edited picture (360 px max) |
| POST | `/api/screenshot/shots/:id/save` | `{ folder?, name? }` | `{ shot, path, home_path, name, skipped_text }` |
| POST | `/api/screenshot/shots/:id/copy` | | `{ copied }` (wl-copy, or xclip on X11) |

## The shot

```json
{
  "id": "3f0c…", "mode": "window", "source": "Files",
  "width": 1280, "height": 800, "output_width": 900, "output_height": 600,
  "items": [{ "kind": "arrow", "x1": 10, "y1": 10, "x2": 200, "y2": 120, "color": "#e5484d", "size": 6 }],
  "crop": { "x": 0, "y": 0, "w": 900, "h": 600 },
  "saved": true, "saved_path": "/home/u/Pictures/Screenshots/Screenshot 2026-12-05 10-04-12.png",
  "home_path": "Pictures/Screenshots/Screenshot 2026-12-05 10-04-12.png",
  "by_assistant": false, "created_at": "…", "updated_at": "…",
  "image_url": "…/original", "thumb_url": "…/thumb?v=…", "render_url": "…/image?v=…"
}
```

## Annotation items

Coordinates are pixels of the original shot. See `src/render.rs`.

| kind | fields |
|---|---|
| `arrow` | `x1, y1` (tail), `x2, y2` (tip), `color`, `size` |
| `rect` | `x, y, w, h`, `color`, `size` |
| `highlight` | `points` (freehand) or `x, y, w, h`; `color` (multiplied), `size` for a stroke |
| `pen` | `points: [[x, y], ...]`, `color`, `size` |
| `text` | `x, y` (top-left), `text`, `color`, `size` (px height) |
| `blur` | `x, y, w, h`, `block` (pixelate square, px) |

Aliases accepted on input: `box`/`rectangle` for `rect`, `marker` for
`highlight`, `line`/`freehand` for `pen`, `pixelate`/`redact` for `blur`.
