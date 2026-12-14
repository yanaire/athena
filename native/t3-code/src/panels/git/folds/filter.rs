//! Mirror the fork's changedFileKind.isTestChangedFile for native diffs.
//! Only Git separators count. A generated file is never hidden, not even
//! inside tests or fixtures. Do not read the path from the filesystem.

const GENERATED: &[&str] = &[
    "bun.lock",
    "bun.lockb",
    "cargo.lock",
    "composer.lock",
    "deno.lock",
    "flake.lock",
    "gemfile.lock",
    "go.sum",
    "gradle.lockfile",
    "mix.lock",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "packages.lock.json",
    "pipfile.lock",
    "pnpm-lock.yaml",
    "podfile.lock",
    "poetry.lock",
    "pubspec.lock",
    "uv.lock",
    "yarn.lock",
];

fn generated(name: &str) -> bool {
    GENERATED.contains(&name)
        || name.contains(".generated.")
        || name.contains(".gen.")
        || [
            ".g.dart",
            ".pb.go",
            "_pb2.py",
            "_pb2_grpc.py",
            ".pb.cc",
            ".pb.h",
            ".min.js",
            ".min.css",
            ".js.map",
            ".mjs.map",
            ".cjs.map",
            ".jsx.map",
            ".d.ts.map",
            ".d.cts.map",
            ".d.mts.map",
            ".css.map",
        ]
        .iter()
        .any(|end| name.ends_with(end))
}

fn mock_prefix(name: &str) -> bool {
    [
        "Mock", "mock", "Fixture", "fixture", "Stub", "stub", "Fake", "fake",
    ]
    .iter()
    .filter_map(|s| name.strip_prefix(s))
    .any(|suffix| {
        let tail = suffix.strip_prefix('s').unwrap_or(suffix);
        matches!(
            tail.as_bytes().first(),
            None | Some(b'-' | b'_' | b'.' | b'A'..=b'Z')
        )
    })
}

pub(in crate::panels::git) fn test_file(path: &str) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let lower = name.to_ascii_lowercase();
    if generated(&lower) {
        return false;
    }
    let mut in_tests = false;
    for part in dir.split('/') {
        match part.to_ascii_lowercase().as_str() {
            "__generated__" | "_generated" | "generated" => return false,
            "__fixtures__" | "__mocks__" | "__snapshots__" | "fakes" | "fixture" | "fixtures"
            | "mock" | "mocks" | "stubs" | "testdata" | "__tests__" | "__test__" | "cypress"
            | "e2e" | "evals" | "spec" | "specs" | "test" | "tests" => in_tests = true,
            _ => {}
        }
    }
    if in_tests || mock_prefix(name) || lower.ends_with(".snap") {
        return true;
    }
    let Some((stem, ext)) = lower.rsplit_once('.').filter(|(_, ext)| !ext.is_empty()) else {
        return false;
    };
    if [
        ".test",
        ".spec",
        ".e2e",
        ".eval",
        ".stories",
        "_test",
        "_tests",
        "_spec",
        ".mock",
        ".mocks",
        ".fixture",
        ".fixtures",
        ".stub",
        ".stubs",
        ".fake",
        ".fakes",
    ]
    .iter()
    .any(|end| stem.ends_with(end))
        || matches!(stem, "vitest.setup" | "jest.setup")
    {
        return true;
    }
    if ext == "py" && (stem == "conftest" || stem.starts_with("test_") && stem.len() > 5) {
        return true;
    }
    if [".test-d", ".spec-d", ".cy"]
        .iter()
        .any(|end| stem.ends_with(end))
    {
        let primary = ext.strip_prefix(['m', 'c']).unwrap_or(ext);
        if matches!(primary, "ts" | "tsx" | "js" | "jsx") {
            return true;
        }
    }
    name.rsplit_once('.').is_some_and(|(class, ext)| {
        matches!(
            ext,
            "java" | "kt" | "kts" | "scala" | "groovy" | "cs" | "php" | "swift" | "m"
        ) && ["Test", "Tests", "Spec"]
            .iter()
            .any(|end| class.ends_with(end))
    })
}
