# Files — agent tools

All paths are **home-relative** (`""` or `"."` = home root, `"Downloads"` a
folder, `"Documents/notes.txt"` a file). Absolute paths and `..` are rejected.
Reads are capped at 256 KB.

| Tool | Aliases | Params | Returns |
|---|---|---|---|
| `file_list` | `list_files`, `ls_home`, `browse_files` | `{ path?: string }` | `{ path, entries: [{ name, path, kind, ext, size, modified, hidden, is_* flags, count? }], count }` |
| `file_read` | `read_file`, `open_file`, `cat_file` | `{ path: string }` | `{ path, content, size, truncated }`; rejects binary (NUL within the first 8 KB) |
| `file_write` | `write_file`, `save_file`, `create_file` | `{ path: string, content: string, append?: boolean }` | `{ path, bytes }`; creates parent dirs |
| `file_mkdir` | `create_folder`, `make_directory` | `{ path: string }` | `{ path }` |
| `file_move` | `move_file`, `rename_file` | `{ from, to }` | `{ from, to }` |
| `file_copy` | `copy_file`, `duplicate_file` | `{ from, to }` | `{ from, to }` |
| `file_delete` | `delete_file`, `remove_file`, `trash_file` | `{ path: string }` | `{ trashed }` (or `{ deleted }` when already in `.Trash`); moves to Trash |
| `file_restore` | `restore_file`, `undelete_file` | `{ name: string }` (or `path`) | `{ restored }` — `name` is the entry name inside `.Trash` or the `.Trash/<name>` path `file_delete` returned; restores to the home root |
| `file_search` | `search_files`, `find_file` | `{ query: string, path?: string }` | `{ query, results, count }` — case-insensitive name contains, min 2 chars, max 100; results are entries as in `file_list`; breadth first (shallow hits first), skips `.Trash` and `.cache`, matches but does not walk hidden folders, `node_modules`, `target` and `__pycache__` |
| `file_info` | `stat_file`, `file_details` | `{ path: string }` | `{ path, kind, size, modified, mime, is_image, is_text, is_pdf, is_office }` |
| `file_compress` | `zip_files`, `compress_files`, `make_archive` | `{ paths: string[] (or path), name?, format?: zip\|tar\|tar.gz, to? }` | `{ path, format, files, dirs, bytes, size, skipped }`; never overwrites |
| `file_extract` | `unzip_file`, `extract_archive`, `decompress_file` | `{ path: string, to?: string }` | `{ path, files, dirs, bytes, skipped }` (`path` = the new folder) |
| `file_archive_contents` | `list_archive`, `zip_contents`, `archive_contents` | `{ path: string }` | `{ path, format, entries (first 200), total_entries, total_size, truncated }` |
| `file_bookmarks` | `bookmark_folder`, `file_favorites`, `favorite_folders` | `{ action?: list\|add\|remove, path?, name? }` | `{ action, bookmarks: [{ path, name, exists }], path? }`; the window's sidebar follows |

`kind` is `dir` | `file` | `symlink`. `modified` is a Unix timestamp (seconds).

## Rules

- Prefer `file_list` to discover names rather than guessing.
- Read before writing when intent depends on current content.
- `file_delete` is recoverable (`file_restore`); permanent delete only happens
  if the path is already inside `.Trash` (checked after normalising, so
  `./.Trash/x` is deleted for good, not trashed again).
- Never invent absolute paths or `..`.

## Step labels & humanize

Each tool has a step label (`Listing files…`, `Reading file…`, `Writing file…`,
…) and a humanize note used in the completed-steps log (e.g. "Listed 12 entries
in Downloads").

## Registration

`plugins/files/src/plugin.rs` registers the fourteen tools with `builder.tools([...])`, which wraps each in
`bridged(...)` so `tokio::fs` work runs on the plugin-owned runtime. Skills markdown comes from
`skills/files.md`.
