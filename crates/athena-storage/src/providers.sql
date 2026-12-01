CREATE TABLE IF NOT EXISTS desktop_provider_profiles (
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision > 0),
    adapter_id TEXT NOT NULL,
    display_name TEXT NOT NULL,
    endpoint TEXT,
    api_key_origin TEXT,
    auth_mode TEXT NOT NULL CHECK (auth_mode IN ('none','api_key','env_var','oauth_official_unavailable')),
    api_key_env TEXT,
    default_model TEXT,
    reasoning_level TEXT,
    is_active INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0,1)),
    updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
    credential_file TEXT UNIQUE,
    credential_origin TEXT,
    credential_expires_at INTEGER,
    credential_revoked INTEGER NOT NULL DEFAULT 0 CHECK (credential_revoked IN (0,1)),
    CHECK ((auth_mode IN ('api_key','env_var')) = (api_key_origin IS NOT NULL)),
    CHECK ((auth_mode='env_var') = (api_key_env IS NOT NULL)),
    CHECK ((credential_file IS NULL) = (credential_origin IS NULL)),
    CHECK (credential_file IS NOT NULL OR credential_expires_at IS NULL),
    CHECK (credential_file IS NULL OR (auth_mode='api_key' AND credential_revoked=0))
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS desktop_one_active_provider ON desktop_provider_profiles (is_active) WHERE is_active=1;
