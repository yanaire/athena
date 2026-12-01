//! Versioned provider profiles and origin-bound, host-only credentials.
use super::{desktop::write_bound_model, files, sql_error, DesktopStore, Result, Selection, Store};
pub use athena_core::desktop::providers::{ProviderAuthMode, ProviderCredentialStatus};
use athena_core::EngineError;
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use url::Url;

const PROFILE_QUERY: &str = "SELECT id,revision,adapter_id,display_name,endpoint,api_key_origin,auth_mode,
    api_key_env,default_model,reasoning_level,is_active,updated_at,credential_file,credential_origin,
    credential_expires_at,credential_revoked,unixepoch() FROM desktop_provider_profiles";

pub struct ProviderProfileDraft {
    pub adapter_id: String,
    pub display_name: String,
    pub endpoint: Option<String>,
    pub api_key_origin: Option<String>,
    pub auth_mode: ProviderAuthMode,
    pub api_key_env: Option<String>,
    pub default_model: Option<String>,
    pub reasoning_level: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProfile {
    pub id: String,
    pub revision: i64,
    pub adapter_id: String,
    pub display_name: String,
    pub endpoint: Option<String>,
    pub api_key_origin: Option<String>,
    pub auth_mode: ProviderAuthMode,
    pub api_key_env: Option<String>,
    pub default_model: Option<String>,
    pub reasoning_level: Option<String>,
    pub is_active: bool,
    pub updated_at: i64,
}

struct StoredProfile {
    profile: ProviderProfile,
    key_file: Option<String>,
    key_origin: Option<String>,
    expires_at: Option<i64>,
    revoked: bool,
    now: i64,
}

fn invalid_profile() -> EngineError {
    EngineError::new(
        "invalid_provider_profile",
        "Invalid provider profile fields.",
    )
}

fn invalid_credential() -> EngineError {
    EngineError::new(
        "invalid_provider_credential",
        "Expected a valid API key and an expiry in the future.",
    )
}

fn origin_mismatch() -> EngineError {
    EngineError::new(
        "provider_credential_origin_mismatch",
        "The credential must be bound to the exact authorized HTTPS origin.",
    )
}

fn credential_unavailable() -> EngineError {
    EngineError::new(
        "provider_credential_unavailable",
        "The provider credential is unavailable.",
    )
}

fn auth_name(mode: ProviderAuthMode) -> &'static str {
    match mode {
        ProviderAuthMode::None => "none",
        ProviderAuthMode::ApiKey => "api_key",
        ProviderAuthMode::EnvVar => "env_var",
        ProviderAuthMode::OAuthOfficialUnavailable => "oauth_official_unavailable",
    }
}

fn row_profile(row: &Row<'_>) -> rusqlite::Result<StoredProfile> {
    let mode = match row.get_ref(6)?.as_str()? {
        "none" => ProviderAuthMode::None,
        "api_key" => ProviderAuthMode::ApiKey,
        "env_var" => ProviderAuthMode::EnvVar,
        "oauth_official_unavailable" => ProviderAuthMode::OAuthOfficialUnavailable,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(StoredProfile {
        profile: ProviderProfile {
            id: row.get(0)?,
            revision: row.get(1)?,
            adapter_id: row.get(2)?,
            display_name: row.get(3)?,
            endpoint: row.get(4)?,
            api_key_origin: row.get(5)?,
            auth_mode: mode,
            api_key_env: row.get(7)?,
            default_model: row.get(8)?,
            reasoning_level: row.get(9)?,
            is_active: row.get(10)?,
            updated_at: row.get(11)?,
        },
        key_file: row.get(12)?,
        key_origin: row.get(13)?,
        expires_at: row.get(14)?,
        revoked: row.get(15)?,
        now: row.get(16)?,
    })
}

fn get_profile(db: &Connection, id: &str) -> Result<StoredProfile> {
    db.query_row(&format!("{PROFILE_QUERY} WHERE id=?1"), [id], row_profile)
        .optional()
        .map_err(sql_error)?
        .ok_or_else(|| {
            EngineError::new(
                "provider_profile_not_found",
                "The provider profile is unavailable.",
            )
        })
}

fn require_revision(db: &Connection, id: &str, revision: i64) -> Result<StoredProfile> {
    let row = get_profile(db, id)?;
    if row.profile.revision != revision {
        return Err(EngineError::new(
            "provider_profile_changed",
            "The provider profile changed. Reload it before continuing.",
        ));
    }
    Ok(row)
}

fn valid_field(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn provider_url(value: &str) -> Option<Url> {
    if !valid_field(value, 2048) || value.contains('\\') {
        return None;
    }
    let (scheme, rest) = value.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if !matches!(scheme, "http" | "https") || authority.is_empty() || authority.contains('@') {
        return None;
    }
    let parsed = Url::parse(value).ok()?;
    if parsed.host().is_none() || parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    Some(parsed)
}

fn https_origin(value: &str) -> Result<String> {
    let url = provider_url(value).ok_or_else(origin_mismatch)?;
    if url.scheme() != "https"
        || value
            .strip_prefix("https://")
            .and_then(|raw| raw.split_once('/'))
            .is_some_and(|(_, path)| !path.is_empty())
    {
        return Err(origin_mismatch());
    }
    Ok(url.origin().ascii_serialization())
}

fn check_origin(profile: &ProviderProfile, origin: &str) -> Result<()> {
    if profile.api_key_origin.as_deref() != Some(origin)
        || profile.endpoint.as_deref().is_some_and(|endpoint| {
            provider_url(endpoint).is_none_or(|url| url.origin().ascii_serialization() != origin)
        })
    {
        return Err(origin_mismatch());
    }
    Ok(())
}

impl ProviderProfileDraft {
    fn validated(mut self) -> Result<Self> {
        self.display_name = self.display_name.trim().to_owned();
        if !valid_field(&self.adapter_id, 64)
            || !self
                .adapter_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !valid_field(&self.display_name, 128)
            || self
                .default_model
                .as_deref()
                .is_some_and(|v| !valid_field(v, 512))
            || self
                .reasoning_level
                .as_deref()
                .is_some_and(|v| !valid_field(v, 32))
        {
            return Err(invalid_profile());
        }
        if let Some(endpoint) = &self.endpoint {
            self.endpoint = Some(provider_url(endpoint).ok_or_else(invalid_profile)?.into());
        }
        let authenticated = matches!(
            self.auth_mode,
            ProviderAuthMode::ApiKey | ProviderAuthMode::EnvVar
        );
        if authenticated != self.api_key_origin.is_some() {
            return Err(invalid_profile());
        }
        if let Some(origin) = &self.api_key_origin {
            let origin = https_origin(origin)?;
            if self
                .endpoint
                .as_deref()
                .and_then(provider_url)
                .is_some_and(|url| url.origin().ascii_serialization() != origin)
            {
                return Err(origin_mismatch());
            }
            self.api_key_origin = Some(origin);
        }
        match (self.auth_mode, self.api_key_env.as_deref()) {
            (ProviderAuthMode::EnvVar, Some(name))
                if valid_field(name, 128)
                    && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => {}
            (ProviderAuthMode::EnvVar, _) | (_, Some(_)) => return Err(invalid_profile()),
            (_, None) => {}
        }
        Ok(self)
    }

    fn matches(&self, profile: &ProviderProfile) -> bool {
        self.same_credential_route(profile)
            && self.display_name == profile.display_name
            && self.api_key_env == profile.api_key_env
            && self.default_model == profile.default_model
            && self.reasoning_level == profile.reasoning_level
    }

    fn same_credential_route(&self, profile: &ProviderProfile) -> bool {
        self.adapter_id == profile.adapter_id
            && self.endpoint == profile.endpoint
            && self.api_key_origin == profile.api_key_origin
            && self.auth_mode == profile.auth_mode
    }
}

fn credential_status(row: &StoredProfile) -> ProviderCredentialStatus {
    match row.profile.auth_mode {
        ProviderAuthMode::None => ProviderCredentialStatus::NotRequired,
        ProviderAuthMode::EnvVar | ProviderAuthMode::OAuthOfficialUnavailable => {
            ProviderCredentialStatus::Unavailable
        }
        ProviderAuthMode::ApiKey if row.revoked => ProviderCredentialStatus::Revoked,
        ProviderAuthMode::ApiKey if row.expires_at.is_some_and(|expiry| expiry <= row.now) => {
            ProviderCredentialStatus::Expired
        }
        ProviderAuthMode::ApiKey if row.key_file.is_some() => ProviderCredentialStatus::Configured,
        ProviderAuthMode::ApiKey => ProviderCredentialStatus::Missing,
    }
}

fn read_key(store: &Store, row: &StoredProfile, origin: Option<&str>) -> Result<String> {
    let bound_origin = row
        .key_origin
        .as_deref()
        .ok_or_else(credential_unavailable)?;
    let file = row.key_file.as_deref().ok_or_else(credential_unavailable)?;
    if origin.is_some_and(|requested| requested != bound_origin) {
        return Err(origin_mismatch());
    }
    check_origin(&row.profile, bound_origin)?;
    let helper = store.windows_acl_helper.as_deref();
    let dir = files::provider_key_directory(&store.path, false, helper)?;
    files::read_provider_key(&dir, file, helper)
}

fn credential_cleanup_error() -> EngineError {
    EngineError::new(
        "provider_credential_cleanup",
        "The provider change was saved, but cleanup of the old credential is incomplete. Athena retries cleanup when the workspace reopens.",
    )
}

fn remove_key(store: &Store, name: Option<&str>) -> Result<()> {
    let Some(name) = name else { return Ok(()) };
    if !files::is_provider_key_file(name) {
        return Err(credential_cleanup_error());
    }
    let dir =
        files::provider_key_directory(&store.path, false, store.windows_acl_helper.as_deref())
            .map_err(|_| credential_cleanup_error())?;
    match fs::remove_file(dir.join(name)) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(credential_cleanup_error()),
    }
    #[cfg(unix)]
    fs::File::open(dir)
        .and_then(|file| file.sync_all())
        .map_err(|_| credential_cleanup_error())?;
    Ok(())
}

pub(super) fn collect_provider_keys(store: &Store, tx: &Transaction<'_>) -> Result<()> {
    let Ok(dir) =
        files::provider_key_directory(&store.path, false, store.windows_acl_helper.as_deref())
    else {
        return Ok(());
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(());
    };
    let mut query = tx
        .prepare("SELECT credential_file FROM desktop_provider_profiles WHERE credential_file IS NOT NULL")
        .map_err(sql_error)?;
    let referenced = query
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(sql_error)?
        .collect::<rusqlite::Result<HashSet<_>>>()
        .map_err(sql_error)?;
    // A writer can stage a key file only while holding the same SQLite write lock.
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            if files::is_provider_key_file(name) && !referenced.contains(name) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

impl DesktopStore {
    pub fn list_provider_profiles(&self) -> Result<Vec<ProviderProfile>> {
        let state = self.journal().state()?;
        let mut query = state
            .db
            .prepare(&format!(
                "{PROFILE_QUERY} ORDER BY display_name COLLATE NOCASE,id"
            ))
            .map_err(sql_error)?;
        let rows = query.query_map([], row_profile).map_err(sql_error)?;
        rows.map(|row| row.map(|row| row.profile).map_err(sql_error))
            .collect()
    }

    pub fn provider_profile(&self, id: &str) -> Result<ProviderProfile> {
        Ok(get_profile(&self.journal().state()?.db, id)?.profile)
    }

    pub fn active_provider_profile(&self) -> Result<Option<ProviderProfile>> {
        self.journal()
            .state()?
            .db
            .query_row(
                &format!("{PROFILE_QUERY} WHERE is_active=1"),
                [],
                row_profile,
            )
            .optional()
            .map(|row| row.map(|row| row.profile))
            .map_err(sql_error)
    }

    pub fn save_provider_profile(
        &self,
        previous: Option<(&str, i64)>,
        draft: ProviderProfileDraft,
    ) -> Result<ProviderProfile> {
        let draft = draft.validated()?;
        let store = self.journal();
        let mut state = store.state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let (id, obsolete) = if let Some((id, revision)) = previous {
            let current = require_revision(&tx, id, revision)?;
            if draft.matches(&current.profile) {
                return Ok(current.profile);
            }
            let clear = !draft.same_credential_route(&current.profile);
            tx.execute(
                "UPDATE desktop_provider_profiles SET adapter_id=?2,display_name=?3,endpoint=?4,
                 api_key_origin=?5,auth_mode=?6,api_key_env=?7,default_model=?8,reasoning_level=?9,
                 credential_file=CASE WHEN ?10 THEN NULL ELSE credential_file END,
                 credential_origin=CASE WHEN ?10 THEN NULL ELSE credential_origin END,
                 credential_expires_at=CASE WHEN ?10 THEN NULL ELSE credential_expires_at END,
                 credential_revoked=CASE WHEN ?10 THEN 0 ELSE credential_revoked END,
                 revision=revision+1,updated_at=unixepoch() WHERE id=?1",
                params![
                    id,
                    draft.adapter_id,
                    draft.display_name,
                    draft.endpoint,
                    draft.api_key_origin,
                    auth_name(draft.auth_mode),
                    draft.api_key_env,
                    draft.default_model,
                    draft.reasoning_level,
                    clear
                ],
            )
            .map_err(sql_error)?;
            (id.to_owned(), current.key_file.filter(|_| clear))
        } else {
            let id = tx.query_row(
                "INSERT INTO desktop_provider_profiles(id,adapter_id,display_name,endpoint,api_key_origin,
                 auth_mode,api_key_env,default_model,reasoning_level)
                 VALUES(lower(hex(randomblob(16))),?1,?2,?3,?4,?5,?6,?7,?8) RETURNING id",
                params![draft.adapter_id,draft.display_name,draft.endpoint,draft.api_key_origin,
                    auth_name(draft.auth_mode),draft.api_key_env,draft.default_model,draft.reasoning_level],
                |row| row.get(0),
            ).map_err(sql_error)?;
            (id, None)
        };
        let profile = get_profile(&tx, &id)?.profile;
        tx.commit().map_err(sql_error)?;
        remove_key(store, obsolete.as_deref())?;
        Ok(profile)
    }

    pub fn activate_provider_profile(&self, id: &str, revision: i64) -> Result<ProviderProfile> {
        let mut state = self.journal().state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let current = require_revision(&tx, id, revision)?;
        if current.profile.is_active {
            return Ok(current.profile);
        }
        tx.execute(
            "UPDATE desktop_provider_profiles SET is_active=0,revision=revision+1,updated_at=unixepoch()
             WHERE is_active=1",
            [],
        ).map_err(sql_error)?;
        tx.execute(
            "UPDATE desktop_provider_profiles SET is_active=1,revision=revision+1,updated_at=unixepoch()
             WHERE id=?1",
            [id],
        ).map_err(sql_error)?;
        let profile = get_profile(&tx, id)?.profile;
        tx.commit().map_err(sql_error)?;
        Ok(profile)
    }

    pub fn remove_provider_profile(&self, id: &str, revision: i64) -> Result<()> {
        let store = self.journal();
        let mut state = store.state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let current = require_revision(&tx, id, revision)?;
        tx.execute("DELETE FROM desktop_provider_profiles WHERE id=?1", [id])
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        remove_key(store, current.key_file.as_deref())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn select_provider_model(
        &self,
        id: &str,
        revision: i64,
        project: &str,
        model: &str,
        tools: bool,
        binding: &str,
        reasoning: Option<&str>,
    ) -> Result<Selection> {
        if !valid_field(model, 512) || reasoning.is_some_and(|v| !valid_field(v, 32)) {
            return Err(invalid_profile());
        }
        self.change(|tx| {
            let current = require_revision(tx, id, revision)?;
            if !current.profile.is_active {
                return Err(EngineError::new(
                    "provider_profile_changed",
                    "The active provider profile changed.",
                ));
            }
            write_bound_model(tx, project, model, tools, Some(binding), reasoning)?;
            tx.execute(
                "UPDATE desktop_provider_profiles SET default_model=?2,reasoning_level=?3,
                 revision=revision+1,updated_at=unixepoch() WHERE id=?1 AND
                 (default_model IS NOT ?2 OR reasoning_level IS NOT ?3)",
                params![id, model, reasoning],
            )
            .map_err(sql_error)?;
            Ok(())
        })
    }

    pub fn rotate_provider_key(
        &self,
        id: &str,
        revision: i64,
        origin: &str,
        key: &str,
        expires_at: Option<i64>,
    ) -> Result<ProviderProfile> {
        if !files::valid_provider_key(key) {
            return Err(invalid_credential());
        }
        let origin = https_origin(origin)?;
        let store = self.journal();
        let mut state = store.state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let current = require_revision(&tx, id, revision)?;
        if current.profile.auth_mode != ProviderAuthMode::ApiKey
            || expires_at.is_some_and(|expiry| expiry <= current.now)
        {
            return Err(invalid_credential());
        }
        check_origin(&current.profile, &origin)?;
        let helper = store.windows_acl_helper.as_deref();
        let dir = files::provider_key_directory(&store.path, true, helper)?;
        let candidate = files::stage_provider_key(&dir, key, helper)?;
        let name = candidate
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(credential_unavailable)?;
        tx.execute(
            "UPDATE desktop_provider_profiles SET credential_file=?2,credential_origin=?3,
             credential_expires_at=?4,credential_revoked=0,revision=revision+1,updated_at=unixepoch() WHERE id=?1",
            params![id,name,origin,expires_at],
        ).map_err(sql_error)?;
        let profile = get_profile(&tx, id)?.profile;
        // Commit outcomes may be ambiguous on I/O failure. Startup reaps only unreferenced files.
        candidate.keep().map_err(|_| credential_unavailable())?;
        tx.commit().map_err(sql_error)?;
        remove_key(store, current.key_file.as_deref())?;
        Ok(profile)
    }

    pub fn revoke_provider_key(&self, id: &str, revision: i64) -> Result<ProviderProfile> {
        let store = self.journal();
        let mut state = store.state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let current = require_revision(&tx, id, revision)?;
        if current.profile.auth_mode != ProviderAuthMode::ApiKey {
            return Err(invalid_credential());
        }
        if current.revoked {
            return Ok(current.profile);
        }
        tx.execute(
            "UPDATE desktop_provider_profiles SET credential_file=NULL,credential_origin=NULL,
             credential_expires_at=NULL,credential_revoked=1,revision=revision+1,updated_at=unixepoch() WHERE id=?1",
            [id],
        ).map_err(sql_error)?;
        let profile = get_profile(&tx, id)?.profile;
        tx.commit().map_err(sql_error)?;
        remove_key(store, current.key_file.as_deref())?;
        Ok(profile)
    }

    pub fn provider_credential_status(
        &self,
        id: &str,
        revision: i64,
    ) -> Result<ProviderCredentialStatus> {
        let store = self.journal();
        let mut state = store.state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let current = require_revision(&tx, id, revision)?;
        let status = credential_status(&current);
        if status == ProviderCredentialStatus::Configured
            && read_key(store, &current, None).is_err()
        {
            return Ok(ProviderCredentialStatus::Unavailable);
        }
        Ok(status)
    }

    /// Host use only. The returned credential is valid for the requested revision and HTTPS origin.
    pub fn resolve_provider_key(&self, id: &str, revision: i64, origin: &str) -> Result<String> {
        let origin = https_origin(origin)?;
        let store = self.journal();
        let mut state = store.state()?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let current = require_revision(&tx, id, revision)?;
        if credential_status(&current) != ProviderCredentialStatus::Configured {
            return Err(credential_unavailable());
        }
        read_key(store, &current, Some(&origin))
    }
}
