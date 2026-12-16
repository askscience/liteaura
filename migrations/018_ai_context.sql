-- How long a model's window is, local servers started on demand, the model a
-- chat talks to, and the summary that keeps a long chat inside the window.
--
-- ai_profiles.context_tokens: the window fixed by hand (0 = ask the server).
-- ai_profiles.start_command / stop_command: shell commands that start and
--   stop a local server on this machine (empty = it is not started by us).
-- chat_conversations.ai_profile_id / ai_model: the setup and model the chat
--   picked in its own selector (empty = the one in Settings).
-- chat_conversations.summary / summary_upto: the earlier part of the chat in
--   short, and the rowid of the last chat_messages row it covers.
-- chat_conversations.context_tokens / context_limit: what the last request
--   used and could use, for the chat's gauge.
ALTER TABLE ai_profiles ADD COLUMN context_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ai_profiles ADD COLUMN start_command TEXT NOT NULL DEFAULT '';
ALTER TABLE ai_profiles ADD COLUMN stop_command TEXT NOT NULL DEFAULT '';
ALTER TABLE chat_conversations ADD COLUMN ai_profile_id TEXT NOT NULL DEFAULT '';
ALTER TABLE chat_conversations ADD COLUMN ai_model TEXT NOT NULL DEFAULT '';
ALTER TABLE chat_conversations ADD COLUMN summary TEXT NOT NULL DEFAULT '';
ALTER TABLE chat_conversations ADD COLUMN summary_upto INTEGER NOT NULL DEFAULT 0;
ALTER TABLE chat_conversations ADD COLUMN context_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE chat_conversations ADD COLUMN context_limit INTEGER NOT NULL DEFAULT 0;
