CREATE TABLE IF NOT EXISTS scientific_blobs (
    project TEXT NOT NULL,
    sha TEXT NOT NULL,
    size INTEGER NOT NULL CHECK(size >= 0),
    media TEXT NOT NULL,
    created INTEGER NOT NULL,
    filename TEXT NOT NULL UNIQUE,
    PRIMARY KEY(project, sha)
) STRICT;
CREATE TABLE IF NOT EXISTS scientific_chunks (
    project TEXT NOT NULL,
    sha TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest) = 32),
    PRIMARY KEY(project, sha, ordinal),
    FOREIGN KEY(project, sha) REFERENCES scientific_blobs ON DELETE CASCADE
) STRICT;
CREATE TABLE IF NOT EXISTS scientific_datasets (
    project TEXT NOT NULL,
    name TEXT NOT NULL,
    version INTEGER NOT NULL CHECK(version > 0),
    sha TEXT NOT NULL,
    PRIMARY KEY(project, name, version),
    FOREIGN KEY(project, sha) REFERENCES scientific_blobs
) STRICT;
CREATE INDEX IF NOT EXISTS scientific_dataset_blob ON scientific_datasets(project, sha);
CREATE TABLE IF NOT EXISTS scientific_dataset_formats (
    project TEXT NOT NULL,
    name TEXT NOT NULL,
    version INTEGER NOT NULL,
    format TEXT NOT NULL,
    PRIMARY KEY(project, name, version),
    FOREIGN KEY(project, name, version) REFERENCES scientific_datasets ON DELETE CASCADE
) STRICT;
CREATE TABLE IF NOT EXISTS scientific_companions (
    project TEXT NOT NULL,
    sha TEXT NOT NULL,
    layout TEXT NOT NULL,
    receipt BLOB NOT NULL,
    PRIMARY KEY(project, sha, layout),
    FOREIGN KEY(project, sha) REFERENCES scientific_blobs ON DELETE CASCADE
) STRICT;
