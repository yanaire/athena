use athena_storage::providers::{ProviderAuthMode, ProviderCredentialStatus, ProviderProfileDraft};
use athena_storage::DesktopStore;
use rusqlite::{params, Connection};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Barrier;

const ORIGIN: &str = "https://provider.example.test:8443";
const FIRST_KEY: &str = "provider-test-canary-first-7UN2XQ3P";
const SECOND_KEY: &str = "provider-test-canary-second-9RO2EJ4A";

fn draft(mode: ProviderAuthMode) -> ProviderProfileDraft {
    ProviderProfileDraft {
        adapter_id: "openai-compatible".into(),
        display_name: "Gateway".into(),
        endpoint: Some(format!("{ORIGIN}/v1")),
        api_key_origin: (mode != ProviderAuthMode::None).then(|| ORIGIN.into()),
        auth_mode: mode,
        api_key_env: (mode == ProviderAuthMode::EnvVar).then(|| "ATHENA_PROVIDER_TEST_KEY".into()),
        default_model: None,
        reasoning_level: None,
    }
}

fn key_files(database: &Path) -> Vec<PathBuf> {
    fs::read_dir(database.with_added_extension("provider-credentials"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

#[test]
fn profile_metadata_and_private_key_have_separate_lifecycles() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    let mut input = draft(ProviderAuthMode::ApiKey);
    input.endpoint = Some("https://PROVIDER.example.test:8443/v1".into());
    let profile = store.save_provider_profile(None, input).unwrap();
    assert_eq!(profile.endpoint, Some(format!("{ORIGIN}/v1")));
    assert_eq!(profile.revision, 1);
    assert!(store.active_provider_profile().unwrap().is_none());
    assert_eq!(
        store
            .provider_credential_status(&profile.id, profile.revision)
            .unwrap(),
        ProviderCredentialStatus::Missing
    );
    assert_eq!(
        store
            .rotate_provider_key(&profile.id, profile.revision, ORIGIN, FIRST_KEY, Some(0))
            .unwrap_err()
            .code,
        "invalid_provider_credential"
    );
    assert!(!path.with_added_extension("provider-credentials").exists());

    let profile = store
        .activate_provider_profile(&profile.id, profile.revision)
        .unwrap();
    let profile = store
        .rotate_provider_key(&profile.id, profile.revision, ORIGIN, FIRST_KEY, None)
        .unwrap();
    let first = key_files(&path).pop().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&first).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(first.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    for wrong in [
        "http://provider.example.test:8443",
        "https://provider.example.test",
        "https://different.example.test:8443",
        "https://provider.example.test:8443/v1",
        "https://provider.example.test:8443/v1/..",
        "https://user@provider.example.test:8443",
    ] {
        let error = store
            .resolve_provider_key(&profile.id, profile.revision, wrong)
            .unwrap_err();
        assert_eq!(error.code, "provider_credential_origin_mismatch");
        assert!(!error.to_string().contains(FIRST_KEY));
    }
    assert_eq!(
        store
            .resolve_provider_key(
                &profile.id,
                profile.revision,
                "https://PROVIDER.example.test:8443/"
            )
            .unwrap(),
        FIRST_KEY
    );

    let profile = store
        .rotate_provider_key(
            &profile.id,
            profile.revision,
            ORIGIN,
            SECOND_KEY,
            Some(i64::MAX),
        )
        .unwrap();
    assert!(!first.exists());
    assert_eq!(key_files(&path).len(), 1);
    assert_eq!(
        store
            .resolve_provider_key(&profile.id, profile.revision - 1, ORIGIN)
            .unwrap_err()
            .code,
        "provider_profile_changed"
    );
    drop(store);

    let store = DesktopStore::open(&path, None).unwrap();
    let metadata = store.list_provider_profiles().unwrap();
    let json = serde_json::to_string(&metadata).unwrap();
    assert_eq!(metadata[0].revision, profile.revision);
    for canary in [FIRST_KEY, SECOND_KEY] {
        assert!(!json.contains(canary));
        assert!(!format!("{metadata:?}").contains(canary));
        for entry in fs::read_dir(path.parent().unwrap()).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                assert!(!fs::read(entry.path())
                    .unwrap()
                    .windows(canary.len())
                    .any(|bytes| bytes == canary.as_bytes()));
            }
        }
    }
    assert_eq!(
        store
            .provider_credential_status(&profile.id, profile.revision)
            .unwrap(),
        ProviderCredentialStatus::Configured
    );
    assert_eq!(
        store
            .resolve_provider_key(&profile.id, profile.revision, ORIGIN)
            .unwrap(),
        SECOND_KEY
    );

    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE desktop_provider_profiles SET credential_expires_at=unixepoch()-1 WHERE id=?1",
            [&profile.id],
        )
        .unwrap();
    assert_eq!(
        store
            .provider_credential_status(&profile.id, profile.revision)
            .unwrap(),
        ProviderCredentialStatus::Expired
    );
    assert_eq!(
        store
            .resolve_provider_key(&profile.id, profile.revision, ORIGIN)
            .unwrap_err()
            .code,
        "provider_credential_unavailable"
    );
    let profile = store
        .revoke_provider_key(&profile.id, profile.revision)
        .unwrap();
    assert_eq!(
        store
            .provider_credential_status(&profile.id, profile.revision)
            .unwrap(),
        ProviderCredentialStatus::Revoked
    );
    assert!(key_files(&path).is_empty());

    let profile = store
        .rotate_provider_key(&profile.id, profile.revision, ORIGIN, SECOND_KEY, None)
        .unwrap();
    let mut updated = draft(ProviderAuthMode::ApiKey);
    updated.endpoint = Some(format!("{ORIGIN}/different-base"));
    let profile = store
        .save_provider_profile(Some((&profile.id, profile.revision)), updated)
        .unwrap();
    assert_eq!(
        store
            .provider_credential_status(&profile.id, profile.revision)
            .unwrap(),
        ProviderCredentialStatus::Missing
    );
    assert!(key_files(&path).is_empty());
    let profile = store
        .rotate_provider_key(&profile.id, profile.revision, ORIGIN, SECOND_KEY, None)
        .unwrap();
    store
        .remove_provider_profile(&profile.id, profile.revision)
        .unwrap();
    assert!(key_files(&path).is_empty());
    assert!(store.active_provider_profile().unwrap().is_none());
}

#[test]
fn failed_and_concurrent_rotations_preserve_the_committed_key() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    let profile = store
        .save_provider_profile(None, draft(ProviderAuthMode::ApiKey))
        .unwrap();
    let profile = store
        .rotate_provider_key(&profile.id, profile.revision, ORIGIN, FIRST_KEY, None)
        .unwrap();
    let first = key_files(&path).pop().unwrap();
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER reject_rotation BEFORE UPDATE OF credential_file ON desktop_provider_profiles
         BEGIN SELECT RAISE(ABORT, 'cannot rotate credential'); END;",
    ).unwrap();
    assert_eq!(
        store
            .rotate_provider_key(&profile.id, profile.revision, ORIGIN, SECOND_KEY, None)
            .unwrap_err()
            .code,
        "storage_error"
    );
    assert_eq!(key_files(&path), vec![first.clone()]);
    assert_eq!(
        store
            .resolve_provider_key(&profile.id, profile.revision, ORIGIN)
            .unwrap(),
        FIRST_KEY
    );

    raw.execute_batch("DROP TRIGGER reject_rotation;").unwrap();
    let abandoned = first.with_file_name("key-123456789012345678901234");
    fs::copy(&first, &abandoned).unwrap();
    let contender = DesktopStore::open(&path, None).unwrap();
    assert!(!abandoned.exists());

    let barrier = Barrier::new(2);
    let rotate = |store: &DesktopStore, key| {
        barrier.wait();
        store.rotate_provider_key(&profile.id, profile.revision, ORIGIN, key, None)
    };
    let attempts = std::thread::scope(|scope| {
        let one = scope.spawn(|| rotate(&store, FIRST_KEY));
        let two = scope.spawn(|| rotate(&contender, SECOND_KEY));
        [one.join().unwrap(), two.join().unwrap()]
    });
    assert_eq!(attempts.iter().filter(|attempt| attempt.is_ok()).count(), 1);
    let updated = store.provider_profile(&profile.id).unwrap();
    assert_eq!(updated.revision, profile.revision + 1);
    assert_eq!(key_files(&path).len(), 1);
    assert!(!first.exists());
    let expected = if attempts[0].is_ok() {
        FIRST_KEY
    } else {
        SECOND_KEY
    };
    assert_eq!(
        store
            .resolve_provider_key(&updated.id, updated.revision, ORIGIN)
            .unwrap(),
        expected
    );
    assert_eq!(
        attempts.into_iter().find_map(Result::err).unwrap().code,
        "provider_profile_changed"
    );
}

#[cfg(unix)]
#[test]
fn broker_rejects_credential_files_with_broad_permissions_or_links() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    let profile = store
        .save_provider_profile(None, draft(ProviderAuthMode::ApiKey))
        .unwrap();
    let profile = store
        .rotate_provider_key(&profile.id, profile.revision, ORIGIN, FIRST_KEY, None)
        .unwrap();
    let file = key_files(&path).pop().unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        store
            .provider_credential_status(&profile.id, profile.revision)
            .unwrap(),
        ProviderCredentialStatus::Unavailable
    );
    let relocated = file.with_file_name("other-key");
    fs::rename(&file, &relocated).unwrap();
    fs::set_permissions(&relocated, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&relocated, &file).unwrap();
    assert!(store
        .resolve_provider_key(&profile.id, profile.revision, ORIGIN)
        .is_err());
}

#[test]
fn model_selection_pins_an_active_profile_and_commits_preferences_with_the_project() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    store.create_project("project", "Project").unwrap();
    store
        .create_session("project", "session", "Session")
        .unwrap();
    let first = store
        .save_provider_profile(None, draft(ProviderAuthMode::None))
        .unwrap();
    let second = store
        .save_provider_profile(None, draft(ProviderAuthMode::EnvVar))
        .unwrap();
    assert_eq!(
        store
            .provider_credential_status(&second.id, second.revision)
            .unwrap(),
        ProviderCredentialStatus::Unavailable
    );
    assert!(store
        .revoke_provider_key(&second.id, second.revision)
        .is_err());
    let first = store
        .activate_provider_profile(&first.id, first.revision)
        .unwrap();

    let raw = Connection::open(&path).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER reject_preference BEFORE UPDATE OF default_model ON desktop_provider_profiles
         BEGIN SELECT RAISE(ABORT, 'cannot change model'); END;",
    ).unwrap();
    assert!(store
        .select_provider_model(
            &first.id,
            first.revision,
            "project",
            "model-a",
            true,
            "binding-a",
            Some("high")
        )
        .is_err());
    assert!(store.session_model("project", "session").is_err());
    assert_eq!(
        store.provider_profile(&first.id).unwrap().revision,
        first.revision
    );
    raw.execute_batch("DROP TRIGGER reject_preference;")
        .unwrap();

    store
        .select_provider_model(
            &first.id,
            first.revision,
            "project",
            "model-a",
            true,
            "binding-a",
            Some("high"),
        )
        .unwrap();
    let first = store.provider_profile(&first.id).unwrap();
    assert_eq!(first.default_model.as_deref(), Some("model-a"));
    assert_eq!(first.reasoning_level.as_deref(), Some("high"));
    assert_eq!(
        store
            .bound_session_model("project", "session", "binding-a", false)
            .unwrap(),
        ("model-a".into(), true)
    );
    let second = store
        .activate_provider_profile(&second.id, second.revision)
        .unwrap();
    assert_eq!(
        store.active_provider_profile().unwrap().unwrap().id,
        second.id
    );
    assert_eq!(
        store
            .select_provider_model(
                &first.id,
                first.revision,
                "project",
                "stale",
                false,
                "stale",
                None
            )
            .unwrap_err()
            .code,
        "provider_profile_changed"
    );
    assert_eq!(
        raw.query_row(
            "SELECT count(*) FROM desktop_provider_profiles WHERE id IN (?1, ?2) AND is_active=1",
            params![first.id, second.id],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn project_reasoning_is_scoped_to_its_model_binding_and_survives_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    for (project, session) in [("first", "s1"), ("second", "s2")] {
        store.create_project(project, project).unwrap();
        store.create_session(project, session, session).unwrap();
    }
    store
        .select_bound_model("first", "model", true, Some("binding"))
        .unwrap();
    drop(store);

    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE desktop_project_reasoning;")
        .unwrap();
    let store = DesktopStore::open(&path, None).unwrap();
    let old = store
        .bound_session_selection("first", "s1", "binding", false)
        .unwrap();
    assert_eq!(old.model, "model");
    assert!(old.tools);
    assert_eq!(old.reasoning_level, None);

    let profile = store
        .save_provider_profile(None, draft(ProviderAuthMode::None))
        .unwrap();
    let profile = store
        .activate_provider_profile(&profile.id, profile.revision)
        .unwrap();
    for (project, reasoning) in [("first", "high"), ("second", "low")] {
        let current = store.provider_profile(&profile.id).unwrap();
        store
            .select_provider_model(
                &profile.id,
                current.revision,
                project,
                "model",
                true,
                "binding",
                Some(reasoning),
            )
            .unwrap();
    }
    assert_eq!(
        store
            .provider_profile(&profile.id)
            .unwrap()
            .reasoning_level
            .as_deref(),
        Some("low")
    );
    drop(store);

    let store = DesktopStore::open(&path, None).unwrap();
    let selection = store.selection().unwrap();
    for (project, session, reasoning) in [("first", "s1", "high"), ("second", "s2", "low")] {
        assert_eq!(
            store
                .bound_session_selection(project, session, "binding", false)
                .unwrap()
                .reasoning_level
                .as_deref(),
            Some(reasoning)
        );
        let project = selection
            .projects
            .iter()
            .find(|item| item.id == project)
            .unwrap();
        assert_eq!(project.reasoning_level.as_deref(), Some(reasoning));
    }

    store
        .select_bound_model("first", "model", true, Some("binding"))
        .unwrap();
    assert_eq!(
        store
            .bound_session_selection("first", "s1", "binding", false)
            .unwrap()
            .reasoning_level,
        None
    );
    assert_eq!(
        store
            .bound_session_selection("second", "s2", "binding", false)
            .unwrap()
            .reasoning_level
            .as_deref(),
        Some("low")
    );
}

#[test]
fn cleanup_failure_reports_committed_revoke_and_retries_on_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/workspace.sqlite");
    let store = DesktopStore::open(&path, None).unwrap();
    let profile = store
        .save_provider_profile(None, draft(ProviderAuthMode::ApiKey))
        .unwrap();
    let profile = store
        .rotate_provider_key(&profile.id, profile.revision, ORIGIN, FIRST_KEY, None)
        .unwrap();

    let file = key_files(&path).pop().unwrap();
    let moved = file.with_file_name("displaced-file");
    fs::rename(&file, &moved).unwrap();
    fs::create_dir(&file).unwrap();

    let error = store
        .revoke_provider_key(&profile.id, profile.revision)
        .unwrap_err();
    assert_eq!(error.code, "provider_credential_cleanup");
    assert!(!error.message.contains(FIRST_KEY));
    assert!(!error
        .message
        .contains(file.file_name().unwrap().to_str().unwrap()));
    let revoked = store.provider_profile(&profile.id).unwrap();
    assert_eq!(revoked.revision, profile.revision + 1);
    assert_eq!(
        store
            .provider_credential_status(&revoked.id, revoked.revision)
            .unwrap(),
        ProviderCredentialStatus::Revoked
    );
    assert_eq!(
        store
            .resolve_provider_key(&revoked.id, revoked.revision, ORIGIN)
            .unwrap_err()
            .code,
        "provider_credential_unavailable"
    );
    drop(store);

    fs::remove_dir(&file).unwrap();
    fs::rename(moved, &file).unwrap();
    let store = DesktopStore::open(&path, None).unwrap();
    assert!(!file.exists());
    assert_eq!(
        store
            .provider_credential_status(&revoked.id, revoked.revision)
            .unwrap(),
        ProviderCredentialStatus::Revoked
    );
}
