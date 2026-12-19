# Screenshot plugin: agent tools

The Screenshot app captures the user's screen (the whole screen, a region, or one window), keeps a history of recent shots, and lets them annotate a shot (crop, arrows, boxes, highlighter, pen, text, pixelate), copy it, save it or open it in Image. Every shot belongs to the current user. It needs the machine's own screen: it does not work from a remote client.

## When to use Screenshot

Use these tools when the user asks to **take a screenshot / screen capture / picture of the screen** ("fai uno screenshot", "cattura lo schermo", "screenshot di questa finestra"), to **mark up a screenshot** ("put an arrow on the button", "blur my email address", "aggiungi una freccia", "evidenzia"), or to save, copy, open or delete one. For a video recording of the screen use Capture instead.

## You cannot see screenshots

The assistant does not receive images: the picture never reaches you. Do not describe or guess what is on a screenshot. When the user wants you to point at something, ask where it is (or use coordinates they give), and remember that `screenshot_list` gives each shot's pixel size so you can place annotations by proportion ("top right corner" = near `x = width - 100, y = 60`).

## Taking a screenshot needs the user's confirmation

`screenshot_take` only **asks**: a confirmation appears on screen and nothing is captured until the user accepts. Tell the user so in one short sentence. The new shot appears in `screenshot_list` after they confirm; do not claim it was taken before that. Never take screenshots on your own initiative.

## The JSON contract

- `screenshot_take`: `{"action":"screenshot_take","params":{"mode":"full"}}`. `mode`: `full` (default), `window` (with `window`: the window's title or app name, default the focused window), `region` (the user drags the area). Optional `delay`: 3, 5 or 10 seconds.
- `screenshot_list`: `{"action":"screenshot_list","params":{"limit":10}}`. Newest first. Each shot: `shot_id`, `mode`, `window`, `width`, `height` (original pixels: the coordinate space of annotations), `output_size` (after the crop), `annotations`, `saved_path`, `created_at`.
- `screenshot_annotate`: `{"action":"screenshot_annotate","params":{"shot_id":"…","add":[{"kind":"arrow","x1":200,"y1":300,"x2":420,"y2":180},{"kind":"text","x":120,"y":310,"text":"Click here"}]}}`. Items:
  - `{"kind":"arrow","x1","y1","x2","y2"}`: the tip is at `x2,y2`.
  - `{"kind":"rect","x","y","w","h"}`: an outlined box.
  - `{"kind":"highlight","x","y","w","h"}`: a yellow marker over text.
  - `{"kind":"text","x","y","text","size"}`: `x,y` is the top-left corner, `size` the height in pixels (default 28).
  - `{"kind":"blur","x","y","w","h"}`: pixelates the area; use it to hide personal data (emails, names, numbers).
  - `{"kind":"pen","points":[[x,y],…]}`: a freehand line.
  Each item takes `color` (`#rrggbb` or red, orange, yellow, green, blue, purple, pink, black, white; default red, yellow for highlight) and `size` (line width in pixels). Also: `crop` `{"x","y","w","h"}` to cut the picture (`null` removes the crop), `undo` N to remove the last N items, `clear: true` to start over. The original is never changed, so everything stays editable in the window.
- `screenshot_save`: `{"action":"screenshot_save","params":{"shot_id":"…","name":"login bug"}}`. Saves the annotated PNG, by default in `~/Pictures/Screenshots` as "Screenshot <date> <time>.png"; `folder` must be inside the home. Never overwrites. Returns `path`.
- `screenshot_copy`: `{"action":"screenshot_copy","params":{"shot_id":"…"}}`. Puts the annotated picture on the clipboard, ready to paste.
- `screenshot_open`: `{"action":"screenshot_open","params":{"shot_id":"…","in":"image"}}`. `in`: `editor` (default, the Screenshot window) or `image` (the Image app; the shot is saved first if needed).
- `screenshot_delete`: `{"action":"screenshot_delete","params":{"shot_id":"…"}}`. Removes it from the history; the saved file stays unless `"delete_file":true`.

`shot_id` defaults to the newest screenshot for every tool except `screenshot_delete`, which needs it explicitly.

## Rules

- Confirm briefly what you did ("Added an arrow and a label, saved as Pictures/Screenshots/login bug.png").
- Only delete a screenshot, or its saved file, when the user asks for it.
- Keep text annotations short; write them in the user's language.
