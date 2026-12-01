"""Build the notice inventory for the locked Photon WASM target."""
import hashlib
import json
from pathlib import Path
import re
import shutil
import sys
import tomllib
from datetime import datetime, timezone

metadata_path, lock_path, upstream_path, output_path = map(Path, sys.argv[1:])
metadata = json.loads(metadata_path.read_text())
upstream_commit = "685f5b155b36c5611c08ca678bb78ddbab3edbac"
source_archive_sha256 = "06e9b6d764d6656aba14f5ae43fbf48ce98ff1b1a6beb4d2e801eb0729f88773"
nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
packages = {package["id"]: package for package in metadata["packages"]}
locked = {(part["name"], part["version"]): part for part in tomllib.loads(lock_path.read_text())["package"]}
root = metadata["resolve"]["root"]
assert packages[root]["name"] == "photon-rs" and packages[root]["version"] == "0.3.3"
assert json.loads((Path(packages[root]["manifest_path"]).parent / ".cargo_vcs_info.json").read_text())["git"]["sha1"] == upstream_commit

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def runtime_dependencies(package_id):
    return sorted(
        edge["pkg"] for edge in nodes[package_id]["deps"]
        if any(kind["kind"] is None for kind in edge["dep_kinds"])
        and not any("proc-macro" in target["kind"] for target in packages[edge["pkg"]]["targets"])
    )

def copy_notice(source, name, directory):
    if not re.fullmatch(r"[A-Za-z0-9_.-]+", name):
        raise ValueError("Unexpected license filename")
    relative = Path("notices") / directory / name
    target = output_path / relative
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)
    return {"path": relative.as_posix(), "sha256": digest(target)}

resolved = set()
remaining = [root]
while remaining:
    package_id = remaining.pop()
    if package_id in resolved:
        continue
    resolved.add(package_id)
    remaining.extend(runtime_dependencies(package_id))

components = []
missing = []
for package_id in sorted(resolved, key=lambda item: (packages[item]["name"], packages[item]["version"])):
    package = packages[package_id]
    name, version = package["name"], package["version"]
    directory = f"{name}-{version}"
    crate = Path(package["manifest_path"]).parent
    candidates = set(path for path in crate.iterdir() if path.is_file()
                     and re.match(r"^(licen[cs]e|notice|copying|copyright)([._-]|$)", path.name, re.I))
    if package["license_file"]:
        explicit = (crate / package["license_file"]).resolve()
        if explicit.is_file() and explicit.is_relative_to(crate.resolve()):
            candidates.add(explicit)
    notice_source = None
    if name in ("phf", "phf_shared") and version == "0.11.0" and not candidates:
        origin = json.loads((crate / ".cargo_vcs_info.json").read_text())["git"]["sha1"]
        if origin != "c0b9ef98e798f807f94544aeb0fff429ef280efc":
            raise ValueError(f"Unexpected upstream commit for {directory}")
        candidates.add(upstream_path / "phf-LICENSE")
        notice_source = f"https://github.com/rust-phf/rust-phf/blob/{origin}/LICENSE"
    if not candidates:
        missing.append(directory)
    components.append({
        "name": name, "version": version, "license": package["license"],
        "source": f"https://static.crates.io/crates/{name}/{directory}.crate",
        "sourceSha256": source_archive_sha256 if package_id == root else locked[(name, version)]["checksum"],
        "dependencies": [f"{packages[dep]['name']}@{packages[dep]['version']}" for dep in runtime_dependencies(package_id)],
        "features": sorted(nodes[package_id]["features"]),
        "notices": [copy_notice(path, path.name, directory) for path in sorted(candidates)],
        **({"noticeSource": notice_source} if notice_source else {}),
    })

rust_notices = [
    copy_notice(upstream_path / f"rust-{name}", name, "rust-1.86.0")
    for name in ("COPYRIGHT", "LICENSE-APACHE", "LICENSE-MIT")
]
artifact_names = ("photon_rs.js", "photon_rs_bg.wasm", "photon_rs.d.ts", "photon_rs_bg.wasm.d.ts")
inventory = {
    "schemaVersion": 1,
    "sourceCommit": upstream_commit,
    "sourceArchiveSha256": source_archive_sha256,
    "cargoLockSha256": digest(lock_path),
    "tools": {"rust": "1.86.0", "wasmPack": "0.13.1", "wasmBindgen": "0.2.95"},
    "target": "wasm32-unknown-unknown",
    "artifacts": {name: digest(output_path / name) for name in artifact_names},
    "dependencyScope": "Cargo normal dependency graph for the WASM target. The linker may discard unused code.",
    "components": components,
    "rustStandardLibrary": {
        "version": "1.86.0",
        "source": "https://github.com/rust-lang/rust/tree/1.86.0/library",
        "notices": rust_notices,
    },
    "missingNotices": sorted(missing),
}
(output_path / "photon-inventory.json").write_text(json.dumps(inventory, indent=2) + "\n")
(output_path / "SHA256SUMS.txt").write_text(
    "".join(f"{digest_value}  {name}\n" for name, digest_value in sorted(inventory["artifacts"].items()))
)
identifiers = {f"{part['name']}@{part['version']}": f"SPDXRef-Package-{index}" for index, part in enumerate(components, 1)}
sbom = {
    "spdxVersion": "SPDX-2.3",
    "dataLicense": "CC0-1.0",
    "SPDXID": "SPDXRef-DOCUMENT",
    "name": "Athena Photon WASM rebuild target graph",
    "documentNamespace": "https://github.com/yanaire/athena/spdx/photon/" + inventory["artifacts"]["photon_rs_bg.wasm"],
    "creationInfo": {
        "created": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "creators": ["Tool: Athena collect-photon-notices"],
    },
    "documentDescribes": ["SPDXRef-PhotonWasm"],
    "packages": [
        {
            "SPDXID": "SPDXRef-PhotonWasm",
            "name": "photon_rs_bg.wasm",
            "versionInfo": "0.3.3",
            "downloadLocation": "NOASSERTION",
            "filesAnalyzed": False,
            "checksums": [{"algorithm": "SHA256", "checksumValue": inventory["artifacts"]["photon_rs_bg.wasm"]}],
            "licenseConcluded": "NOASSERTION",
            "licenseDeclared": "NOASSERTION",
            "copyrightText": "NOASSERTION",
            "comment": "Target dependency graph; includes potential inputs discarded by the linker.",
        },
        *[
            {
                "SPDXID": identifiers[f"{part['name']}@{part['version']}"],
                "name": part["name"],
                "versionInfo": part["version"],
                "downloadLocation": part["source"],
                "filesAnalyzed": False,
                "checksums": [{"algorithm": "SHA256", "checksumValue": part["sourceSha256"]}],
                "licenseConcluded": "NOASSERTION",
                "licenseDeclared": part["license"].replace("/", " OR ") if part["license"] else "NOASSERTION",
                "copyrightText": "NOASSERTION",
            }
            for part in components
        ],
    ],
    "relationships": [
        {"spdxElementId": "SPDXRef-PhotonWasm", "relationshipType": "GENERATED_FROM",
         "relatedSpdxElement": identifiers["photon-rs@0.3.3"]},
        *[
            {"spdxElementId": identifiers[f"{part['name']}@{part['version']}"],
             "relationshipType": "DEPENDS_ON", "relatedSpdxElement": identifiers[dep]}
            for part in components
            for dep in part["dependencies"]
        ],
    ],
}
(output_path / "photon-rebuild.spdx.json").write_text(json.dumps(sbom, indent=2) + "\n")
if missing:
    raise SystemExit("Missing Photon runtime notices: " + ", ".join(sorted(missing)))
