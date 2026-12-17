# Chat & conversations

Shiny stores only **text** — never audio. A user's chat is organised into
**conversations** (resumable threads) rather than one flat history, so the agent
keeps each thread's context.

Source: [`src/services/chat_memory.rs`](../../src/services/chat_memory.rs),
[`src/api/chat.rs`](../../src/api/chat.rs),
migrations [`007_chat_conversations.sql`](../../migrations/007_chat_conversations.sql)
and [`008_chat_indexes.sql`](../../migrations/008_chat_indexes.sql).

---

## Tables

| Table | Columns (essence) |
|---|---|
| `chat_conversations` | `id`, `traveler_id`, `title`, `created_at`, `updated_at`, `terminal_auto_approve` |
| `chat_agent_state` | `conversation_id`, `traveler_id`, `dev_language`, `dev_plugin`, `plan`, `plan_state`, `plan_remark`, `pending`, `updated_at` |
| `chat_messages` | `id`, `traveler_id`, `conversation_id`, `role`, `content`, `thinking`, `timestamp` |

`role` is `user`, `assistant`, `system`, `approval`, `tool`, `ask` or `media`.
**`system` rows are invisible notes** written for the model; the conversation
list/detail endpoints filter them out, so the user never sees them as bubbles.
`approval`, `tool`, `ask` and `media` are mid-turn UI rows: a terminal command (JSON
`{command, decision}`), a question, plan or choice the assistant put to the
user (the `ask` event's card plus `answer: {option, text}`, or
`abandoned: true` when the turn ended first), one finished tool call (the tool-card record
`{action, result, plugin?, data?, params?, capped?}` — capped and stripped of
credentials by `src/services/tool_cards.rs`, the same object the `tool` SSE
event carries) and a generated image/track (JSON `{kind, url, file, path,
title?}`). They store as `content` JSON, are rendered by the chat, and are
**excluded from the agent's memory window** so the model only reads real turns
(`chat_memory::recent_history` reads `user`/`assistant`/`system` only; the
legacy diary chat reads `user`/`assistant`).
`GET /api/chat/conversations` previews the last `user`/`assistant` row.

`thinking` (on assistant rows) is the reasoning trace a thinking model produced
for that reply, when thinking was on. It is returned by
`GET /api/chat/conversations/:id` and rendered as a collapsed "Thinking"
disclosure above the answer — the same fold the live turn shows.

A turn's rows are inserted in visual order in one transaction: the user message,
any `approval`, `tool` and `ask` rows in the order they happened, the assistant reply,
then any `media` rows. That is what makes a reopened chat show the terminal
commands, tool cards and generated pictures in the same place the live turn
showed them.

---

## The two chat paths

### 1. Legacy one-shot chat (`/api/chat`)

A simple companion endpoint kept for compatibility:

- `POST /api/chat` inserts the user message, loads the 5 most recent diary
  entries as context, builds a "helpful travel companion" system prompt, sends
  the last 20 messages to the resolved AI provider, stores the reply, and
  returns `{ success, reply, diary_context_used }`.
- `GET /api/chat/history?limit=N` returns the flat history (default 50).

This path does **not** use plugins/tools. The full agent is `/api/agent`
(see [agent](agent.md)).

### 2. Agent conversations (`/api/agent` + `/api/chat/conversations`)

The real chat. Each turn is attached to a conversation:

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/api/chat/conversations` | List the caller's conversations (title, preview, updated_at). |
| `POST` | `/api/chat/conversations` | Create an empty conversation (`New chat`). |
| `GET` | `/api/chat/conversations/:id` | Messages of one conversation (system rows hidden). |
| `DELETE` | `/api/chat/conversations/:id` | Delete the conversation and its messages. |

`resolve_conversation` returns the requested id if it exists and belongs to the
user, otherwise creates a new one. `recent_history` loads the most recent
messages oldest-first, tie-breaking on `rowid` because a turn's user and
assistant rows share a second-resolution timestamp.

---

## Titles

On the **first** turn of a conversation whose title is still `New chat` (or
empty), Shiny asks the model for a three-word, lowercase title; if the AI is
unavailable it falls back to the first ~48 characters of the user message. Later
turns only bump `updated_at`.

---

## A lost connection does not stop the turn

Only Stop (`POST /api/agent/stop`) cancels a turn. When the streamed answer's
connection drops (a phone locking, a remote link through Tailscale timing
out), the server keeps running the turn and saves it as usual; events sent
into the closed stream are dropped.

The page notices the lost stream (a read error, or the stream ending without
its `done` event), keeps its working look without any message, and polls `GET /api/agent/turn/:id` every 4 s. The answer is
`{ known, running, conversation_id, approvals, asks }`, for the turn's owner
only. `approvals` and `asks` are the cards the turn is waiting on
(`ApprovalRegistry::pending_for_turn`, `AskRegistry::pending_for_turn`): the
page shows each one once (cards carry `data-request-id`), so a turn parked on
"Allow?" is not stuck behind a lost stream. When the
turn is no longer running (or no longer known), the page opens that
conversation and reloads it from the database.

## The stopped-turn note

When a user stops a reply, the conversation records an **invisible** `system`
note (`INTERRUPTED_NOTE`) so the next request knows the previous answer was cut
short. Two paths:

- The turn was stopped mid-generation → `save_turn_with_note` writes the note
  with the turn.
- The answer had already been saved and the user stopped while reading/hearing
  it (`append_note`) → the note is appended to the last conversation.

The agent reads every role back into its history prompt; the chat endpoints
exclude `system`. This is what prevents the model from being confused by a
truncated thread.

---

## Memory window

The agent sends a bounded window of recent turns (rather than the whole thread)
to the model, so long conversations stay within context. See
[agent](agent.md) for the exact window and prompt assembly. `008_chat_indexes.sql`
adds the indexes that keep conversation lookups fast.

### The model's window (`services/ai_context.rs`)

Every turn knows how many tokens its model reads (`ai_context::limit_for`,
cached 10 minutes):

| Source | Where |
|---|---|
| Fixed by hand | Settings › Assistant, the saved setup's "Context window" (`ai_profiles.context_tokens`) |
| OpenAI-compatible server | `/v1/models`: `context_length`, `max_model_len`, `max_context_length`, … (Strata, vLLM, OpenRouter) |
| llama.cpp | `/props` → `n_ctx` |
| LM Studio | `/api/v0/models/{model}` → `loaded_context_length` |
| Ollama | `/api/ps` for a loaded model, else `/api/show` capped by `OLLAMA_CONTEXT_LENGTH` (8192 by default) |
| Known families | a short table (DeepSeek V4 1M, GPT-5 400K, Claude 200K, …) for APIs that do not say |
| Otherwise | 32,768 |

Tokens are estimated from characters (about 3 per token, punctuation
counted apart). `ai_context::fit` keeps each request within 80% of the
window (the rest is for the answer): long middle messages are cut to their
head and tail, then the oldest go, never the system prompt, the summary
note or the newest message. An over-long request is not retried: a server
that refuses it reports the error as it is.

### Summaries (`services/chat_summary.rs`)

After a turn whose prompt reached `ai_context::summary_threshold` (60% of
the window, at most 256K tokens: models sold with a million-token window
recall less well past that; DeepSeek V4's 8-needle MRCR holds above 0.82 up
to 256K, then falls), or that left more than 40 messages since the last
summary (the history window sends no more), the earlier part is folded into
notes in the background. The newest messages stay word for word: about
15,000 tokens of them (15% of a small window, at most 20 messages, from a
user message on, at least the last exchange; `chat_summary::keep_count`).
The notes are stored on the conversation (`summary`, `summary_upto`,
migration 018) and the next turn's history starts with them ("Notes on the
earlier part of this chat"); the replayed agent transcript is dropped so the
folded messages are not sent again.

The notes follow fixed headings (`chat_summary::HEADINGS`): GOAL, USER
ASKED (open requests in the user's exact words), RULES, DECIDED, DONE,
DOING, BLOCKED, NEXT (numbered), FILES (at most 12 paths, commands or URLs)
and FACTS. A model that picks the chat up needs to know where the work
stands, not only what was said. The lines under each heading are
telegraphic and always in English (names, numbers, paths, error text,
whether work is saved, committed or published; no articles, almost no
verbs). Notes that miss most headings are asked for once more
(`well_formed`).

A second summary updates the first instead of adding to it: the current
notes and the newer messages go in together, newer messages win, finished
work moves from DOING to DONE, solved blockers and answered requests go.
What the summarizer reads is shortened only as far as it must to fit one
part (`chat_summary::parts`): as it is, then long messages cut to their head
and tail, then the assistant's answers cut to a line. Only when even that
does not fit is it read in parts, each updating the notes the part before
left. A part is up to 24,000 tokens (less when the summarizer's window is
small), 1,800 for a model on the local Ollama, where a small model keeps
every topic of a short part and only the last of a long one. The summarizer
gets only its own fixed prompt, the chat's user and assistant messages, and
one short line per tool call (`chat_summary::tool_line`: the action and its
parameters, "failed" when it failed, at most 240 characters, never the
output): no system prompt, no tools. The paths, commands and URLs the work
used are in those calls, not in the messages; without them the model
filled FILES with plausible made-up paths (`/Users/…/Downloads` on this
Linux machine). The prompt also says to write paths only as they appear
and never guess one. The tool lines are the first to go when the text must
be cut to its shortest.

Measured with DeepSeek on three long chats of this machine (5,000 to 7,000
tokens folded at once): 4 to 7 s, notes of 600 to 1,000 tokens with all
headings (with the tool lines, 7,000 to 15,000 tokens in, 2.5 to 4.5 s,
every path real), against 15 to 22 s and 1,700 to 3,800 tokens for the earlier
free-form notes in 1,800-token parts. Updating notes from the first half
with the second half took 9 to 13 s and moved finished work to DONE.

#### Replies that summarize the chat

A model deep in a long piece of work sometimes answers with a hand-over
summary of the whole conversation instead (`<analysis>…</analysis>` then a
`<summary>` with "Primary Request", "Pending Tasks", "Next Step"…; seen with
DeepSeek and Qwen4, 12,000 to 24,000 characters each). Such a reply is not
an answer (`chat_summary::is_self_summary`): the agent loop tells the model
once to go on with the request instead, and a second one ends the turn with
the closing reply. Replies of this kind already stored stay in the chat but
are never sent back to the model, nor summarized: copied forward, each one
invited the next.

#### Long turns

Inside one turn every step sends all the tool results so far. Once ten long
results (over 2,000 characters) have piled up, all but the five newest are
cut to their head and tail with a note that the tool can be run again for
the rest (`agent_steps::clip_old_results`). Cuts come five at a time, not at
every step: each one changes the conversation from that point on, and a
server's prompt cache reads it again from there.

They are written by the model chosen in Settings › Assistant › "Model for
summaries" (`ai.summary_profile` / `ai.summary_model`, any saved setup and
model), or by the chat's own model. A summarizer on the local Ollama runs
on the CPU (`num_gpu` 0) with a window sized to the text, stays loaded a
minute between parts and is unloaded after the last (`keep_alive` 0), so it
never takes the Radeon from a local chat model. A model that always reasons
before it writes (Ollama lists "thinking" in its capabilities, e.g.
`lfm2.5:8b`) is asked with `think` on and 3,000 more tokens, so the
reasoning stays out of the notes; any `<think>…</think>` left in an answer
is dropped (`strip_thinking`).

Measured on this machine (i9-9980HK, CPU only, three Italian chats of 4,000
to 6,700 tokens, in parts): `qwen3.5:2b` took 160 to 290 s and about 3 GB
of RAM and kept every topic in two of three chats, shortening them 4 to 7
times, with a few made-up details and some Italian left; `qwen3.5:0.8b`
(about 1.8 GB) copied the chats instead of summarizing them (one came out
longer than its input), invented events and leaked the prompt. The chat's
own model is the default.

### The chat's model selector and gauge

A small line of text under the composer (`web/js/chatModel.js`, no
background or border) names the model the next turn uses: the chat's own
pick, else the model of the setup active in Settings. It sits in the
thread's flow after the composer, so it shows at the bottom and scrolls away
when the thread is read upwards. Its menu lists every saved
setup with the models its server offers (`GET /api/ai/choices`; a stopped
local server lists its saved model and is not started for that). The pick
is sent with each turn (`ai_profile`, `ai_model`), kept on the conversation
(`chat_conversations.ai_profile_id` / `ai_model`) and restored with it
(`GET /api/ai/context?conversation_id=`). Without a pick the chat follows
the setup chosen in Settings.

The ring by the send button fills with the tokens the last request used
(`context` in the turn's `done` event: `used`, `limit`, `scale`,
`summary_at`). `scale` is the window, or for a huge window the size whose
summary point is 256K. It turns orange once the chat gets summarized and
red at 85%. It has no tooltip.

### Local servers started on demand (`services/local_launch.rs`)

A saved setup on this machine (`127.0.0.1`, `localhost`) can have a start
and a stop command (Settings › Assistant). The first request to it runs the
start command when the server does not answer and waits up to 5 minutes for
`/models`; the window is read once it is up. After the idle time of
"Free the memory after" (one setting for every local model, shown both in
the local model card and in a local setup's details; "Never" keeps it up)
with no request in flight, the stop command runs, whoever started the
server. The packaged Strata uses its own service instead of commands. A
local server that does not answer and has no start command fails the
request with a message that says to start it or to add the commands.

One server can offer several models when its engine loads one at a time,
such as Strata with three quantizations of one model. The start command
names them in a placeholder, replaced by the one a request asks for:

```
~/strata/terminal/start-5500m.sh strata-{model:qwen4-q4,qwen4-q3,qwen4-q2}-5500m.json
```

The chat's selector lists those names whether the server runs or not
(`local_launch::models`). Before a request for one of them that the server
does not list in `/models` (names and aliases; each Strata config carries
its name as an alias), the requests in flight finish, the stop command runs
and the start command runs again with that model, on the same port
(`local_launch::switch`). A name outside the list never restarts a running
server; a server that is off starts with the asked model (the chat's own pick, else the profile's default), never the default
first. The `ollama_model` a page sends with every turn is the Ollama setting
and is not read as a pick for such a server. A streamed turn resolves the model and starts the server inside the
stream (`handle_agent_stream`), so the response begins at once and its
keep-alive holds a remote connection through a start of a minute or more. An idle stop runs only while its endpoint still answers, so a setup
whose server another setup's start command replaced never stops the one in
use.

---

## Frontend

[`web/js/chatHistory.js`](../../web/js/chatHistory.js) renders the conversation
list and message bubbles, and [`web/js/agent.js`](../../web/js/agent.js) drives
the streaming turns. The compose panel itself is
[`web/js/textInput.js`](../../web/js/textInput.js): the pending bubble's spinner
plus live step line, the collapsed "Thinking" fold, generated-image/song blocks,
the terminal **command approval card** (deny / allow once / allow for this chat),
and the close button. [`web/js/thinkToggle.js`](../../web/js/thinkToggle.js) owns
the chat head's brain button (and the voice-bar menu entry) — it shows
`ui/brain` while thinking is on and the slashed `ui/brain-off` when it is off,
and disables itself for a model that cannot think. See [web UI](web-ui.md).

**Closing the chat does not stop the answer.** The close button (and
`closeChat()` from the voice-bar menu) only hides the panel: the turn keeps
streaming into the hidden thread and the voice bar stays in its working state,
so its dots show the steps. Reopening while it runs shows the thread as it
stands (no reload: the server stores the turn only once it ends); a tap on
the voice bar does that too, since the bar stays tappable while a closed
chat works (`body.compose-awaiting` is kept until the turn ends). Stop, or
Escape while the panel is open, is how an answer is abandoned. When a command
approval arrives behind a closed chat, the chat does not jump open: a
notification (`notify`, with an "Open chat" action) says the assistant is
waiting, and the voice bar's accent ring breathes (`<html data-agent-asks>`,
`web/css/sphere.css`) until the question is answered or the turn ends.

**Writing while it works (steering).** The field stays usable during an
answer (send yields to stop; the field shows no placeholder meanwhile). What is typed shows in the thread at that point and goes to
`POST /api/agent/steer {turn_id, message}`; `TurnRegistry::steer` queues it
on the running turn of that user. The runner hands queued messages to the
model before its next step, marked `[The user, while you work]`, and stores
them as user rows among the turn's tool cards, so a reopened chat shows them
where they were said. An answer that arrives while a message waits is kept
and the model goes on. A message too late for the turn (404, or returned in
`steering_left` of the `done` event) is sent as the next question.

**No canned "Done.".** A turn that ends without an answer (the step limit, a
model repeating itself, a tool call that cannot be read twice in a row) gets
one last call with the tools off, asking the model to say what it did, what
it found and what is left (`closing_reply` in `agent_runner.rs`). An
unreadable tool call is asked for again, twice at most. Only if the closing
call fails does a short translated fallback say the work stopped.

**Reading a call** (`parse_actions` in `agent_tools.rs`). A call's braces are
counted outside strings only, so code in a file being written (`'{'`, a dict)
does not cut it short. A call that does not parse is mended once and parsed
again: raw new lines and tabs inside strings are escaped, and backslashes JSON
does not know (`\'`, `\d`) are doubled. A reply with a sentence and then a
call that still cannot be read (`has_call_shape`) counts as unreadable too:
the sentence alone ("Now I'll write the engine…") never ends the turn.

**Hints on a failed tool call** (`services/tool_hints.rs`, `error_hint` in
`agent_runner.rs`). Every failed call gets one line of correct use, each
time it fails, so the model can fix the call and go on:

- a call that errored: `Correct use:` and the tool's example call from its
  docs, or else the first docs line that names it (with its parameters);
- a made-up name: the three closest real names (shared words first, then
  fewest edits) and the first one's use;
- a call that could not be read: the exact JSON format and, when the broken
  text names a known tool, that tool's use.

Nothing is listed by hand: names come from the tool registry and the core
skill, uses from the docs each plugin already ships, so a tool added later
is covered as soon as its plugin documents it.

**Asking from a window.** `askInChat(text)` (exported by `textInput.js`) opens
the chat and sends `text` as the user's own message, so the request, its tool
cards and the answer appear in the thread exactly like a typed one. It returns
`false` when a turn is already running. Plugin windows use it for in-context
AI actions — Word's AI menu sends requests like *In the Word document "…":
improve the selected text …* with the selection quoted; the agent acts on the
open document (the window marks it with `POST /api/documents/:id/opened`, see
the Word plugin's [tools](../../plugins/word/docs/tools.md)).

A question, a plan or a choice (`web/js/askCards.js`) is a tool card the
assistant waits on: the mono header names its kind, a plan lists its steps
with Cancel / Ask for changes / Approve and an optional remark, a choice has
one row per option with what it still needs. Answered, it keeps what was
asked and shows the outcome in its header; it is stored as an `ask` row and
rebuilt the same way on reopen. Behind a closed chat it uses the same quiet
notification and breathing voice bar as a command.

`chat_agent_state` is what a conversation is working on between turns: the
language its plugins are built in, the plan the assistant proposed and where
it stands, and a question whose turn ended before the answer. It is deleted
with the conversation. See
[agent § Questions, plans and choices](agent.md#47-questions-plans-and-choices).

The approval card is a live thread element, not a modal: it appears above the
composer exactly where the command will run, shows the command verbatim, and
becomes an inert green circle-check (allowed) or red circle-cross (denied) once
answered — no status text. Both the command and its outcome are stored as an
`approval` row, so closing and reopening the chat shows the same command block
and icon again. Generated images and songs are stored as `media` rows and
re-rendered below the answer on reopen; the reply's markdown copy is stripped
server-side so nothing appears twice.

### Tool cards

Every finished tool call leaves a small card in the thread
([`web/js/toolCards.js`](../../web/js/toolCards.js), `renderToolCard(record)`).
The anatomy is shared: a header row with the tool's monochrome icon
(`toolIcons.js`), a mono uppercase label ("Radio · Now playing", "Mail · Sent",
"Route · Driving") and an ↗ open arrow that focuses the tool's plugin window
(`plugin:focus`); then a body shaped by the result — big numbers where they
matter (a calculation, a route's minutes, a temperature), rows for lists
(stations, events, messages, files, search results, places, videos), a pre block
for terminal output. Families: radio, calendar, mail, files, calculator,
terminal, browser, web search, YouTube, image, route/trip/places (traveler),
documents (Word, Impress, PDF, Calc, Studio), weather (whenever a payload
carries current weather), and a generic key/value card for any other tool. A
failed call is a compact error card. Housekeeping tools (window, workspace,
desktop, plugin plumbing) and `generate_image`/`generate_song` (already media
blocks) get none.

Live cards arrive as `tool` SSE events and are inserted above the pending
answer, so the spinner stays last while the turn runs; the voice path appends
them too (into the closed panel, which rebuilds from history when it opens).
Reopened chats render the stored `tool` rows in place, and the chat-history
modal shows the same cards. Styles live under `.tool-card` in
`web/css/text-input.css` (layout plus theme tokens only); themes skin the
semantic classes — `.tool-card`, `.tool-card-head`, `.tool-card-label`,
`.tool-card-open`, `.tool-card-big`, `.tool-card-unit`, `.tool-card-cells`,
`.tool-card-row`, `.tool-card-actions`, `.tool-card--<family>`,
`.tool-card--error`. All model/tool text is set with `textContent`.

The plugin builder's cards add two things. An edit (`plugin_dev_write`,
`plugin_dev_patch`) shows how many lines it really added and removed
(`.tool-card-diff`, `+N` in green, `−N` in red); the count is a multiset diff
of the file before and after (`line_change` in
`services/plugin_dev/commands.rs`), so a moved line is not counted twice. A
`plugin_dev_look` card shows a phone frame and a desktop frame
(`.tool-card-device`), each with a check or the number of problems
(`is-wrong`), and the problems as rows; its label says how many, or "Looks
right".

### The status line while the model writes

The answer streams in (`OpenAiClient::chat_live`, Server-Sent Events, when the
endpoint answers with `text/event-stream`; Ollama is not streamed) into a
`LiveText` (`services/live_text.rs`). Twice a second the runner reads it: once
300 characters of a tool call are in, the status line says which file and how
much (`step.writingFile`, "src/store.rs · 2.1k"; the action and path come from
JSON, `<function=…>`, `<parameter=path>` or DSML `<invoke name>`), or
`step.writingAnswer` for plain text. After a tool, the line keeps that step's
ending for 1.5 s and then says "Thinking…" (`step.thinking.1`) until the next
call starts to show, so it never shows a finished step while the model works on
the next one.
