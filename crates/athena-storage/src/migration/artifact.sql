CREATE TABLE IF NOT EXISTS imported_legacy_projects (
    project TEXT PRIMARY KEY REFERENCES desktop_projects(id),
    snapshot_sha256 TEXT NOT NULL,
    source_project TEXT NOT NULL,
    source_name TEXT NOT NULL,
    UNIQUE(snapshot_sha256,source_project)
) STRICT;
CREATE TABLE IF NOT EXISTS imported_legacy_artifacts (
    project TEXT NOT NULL REFERENCES imported_legacy_projects(project),
    artifact TEXT NOT NULL,
    source_session TEXT NOT NULL,
    source_version TEXT NOT NULL,
    name TEXT NOT NULL,
    version INTEGER NOT NULL,
    digest TEXT NOT NULL,
    PRIMARY KEY(project,artifact),
    UNIQUE(project,name,version),
    FOREIGN KEY(project,name,version) REFERENCES native_publications(project,name,version)
) STRICT;
