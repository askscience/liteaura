-- The exact conversation the agent last sent for a chat, so the next turn can
-- send the same messages again with the new one appended and a server with a
-- prompt cache (Strata, llama.cpp, vLLM, DeepSeek) reads only the new part,
-- also after a restart. One row per chat, removed with the chat.
--
-- system_hash: SHA-256 of the system prompt it was sent under; a different
--   prompt (a plugin switched on or off, a setting changed) means stale.
-- messages: JSON array of [role, content] after the system prompt, the final
--   answer included.
-- message / reply: the user's message and the reply as chat_messages stores
--   them, to check the transcript still ends the chat's history.
CREATE TABLE IF NOT EXISTS agent_transcripts (
    conversation_id TEXT PRIMARY KEY,
    traveler_id TEXT NOT NULL,
    system_hash TEXT NOT NULL,
    messages TEXT NOT NULL,
    message TEXT NOT NULL,
    reply TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
