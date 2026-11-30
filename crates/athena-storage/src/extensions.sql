CREATE TABLE IF NOT EXISTS extension_settings (
    project TEXT PRIMARY KEY REFERENCES desktop_projects(id),
    configuration TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS extension_packages (
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    plugin TEXT NOT NULL,
    version TEXT NOT NULL,
    revision TEXT NOT NULL,
    manifest TEXT NOT NULL,
    PRIMARY KEY (project, revision),
    UNIQUE (project, plugin, version)
) STRICT;
CREATE TABLE IF NOT EXISTS extension_pins (
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    revision TEXT NOT NULL,
    selection TEXT NOT NULL,
    PRIMARY KEY (project, revision)
) STRICT;
