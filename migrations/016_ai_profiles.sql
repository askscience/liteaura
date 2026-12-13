-- AI setups a user saved by name in Settings › Assistant, to switch between
-- them without typing the endpoint, key and model again.
--
-- provider: 'ollama' or 'openai'. For 'ollama' only `model` is used (empty
--   means the server default); for 'openai' base_url, api_key and model.
-- The key stays here: the profile list the browser reads never carries it.
CREATE TABLE IF NOT EXISTS ai_profiles (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES travelers(id),
    name TEXT NOT NULL,
    provider TEXT NOT NULL,
    base_url TEXT NOT NULL DEFAULT '',
    api_key TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (user_id, name)
);
