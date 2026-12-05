# Reproducible research bundles

`project.athena` carries the versioned inputs, outputs, and execution records for one project. Use `preview_bundle` to inspect its contents before approving an import into a fresh project directory.

## Version 1 wire format

All integers are unsigned and little-endian. The fixed header is 26 bytes.

| Byte offset | Size | Field |
| ---: | ---: | --- |
| 0 | 8 | Magic `ATHENA1\0` (seven ASCII characters followed by a NUL byte) |
| 8 | 2 | Format version, `1` |
| 10 | 4 | Number of manifest entries, including digest-only references |
| 14 | 4 | Length in bytes of the canonical manifest |
| 18 | 8 | Total embedded payload bytes, excluding frame prefixes |

The remainder of the file has three parts in order.

1. **Manifest.** Compact UTF-8 JSON encodes the typed `BundleManifest` with object keys sorted recursively and array order preserved. Readers reserialize it and require byte-for-byte equality. It records the project, environment, kernels, packages, seeds, parameters, expected metrics, execution receipts, provenance, and a path-indexed entry for each version. Each entry must match its artifact or dataset pin in the reproduction manifest.
2. **Payload frames.** In lexicographic path order, each embedded entry contributes an 8-byte length followed by that many uncompressed bytes. The manifest supplies the path. The length and SHA-256 must match the entry. Readers skip digest-only entries entirely, including the length prefix.
3. **Seal.** The last 32 bytes are the raw SHA-256 of the header, manifest, frame prefixes, and payloads. Readers reject a mismatched seal, truncation, or trailing bytes.

## Dataset licenses

Each dataset declares a nonempty license and an inclusion policy. Choose `redistributable_embed` when the license permits distributing the bytes. Choose `non_redistributable_digest_ref` to record the version, size, SHA-256, license, and public acquisition instructions. Export verifies the supplied local copy for either policy and rejects an embedded entry with the same digest as a restricted dataset.

Preview lists the licenses and external dataset paths. Import writes only the reference into the manifest. A recipient who obtains the dataset separately can use `verify_external_dataset` to check the local file's size and digest before reproduction.

## Validation and approval

- **Paths and links.** Entries use slash-separated relative paths with portable ASCII components. Validation rejects traversal, absolute paths, backslashes, device names, case collisions, file/directory conflicts, and collisions with the reserved `manifest.json`. The bundle and source files must be regular files. Import checks workspace ancestors and walks the workspace and staged tree for symlinks, including reparse points on Windows.
- **Archive size.** v1 caps the manifest at 1 MiB, all entries at 4,096, each embedded payload at 16 MiB, and their sum at 256 MiB. The expansion ratio is 1. Readers check header bounds against the file size before allocating the manifest, then validate totals and individual frame lengths before allocating payloads. `preview_bundle_with_limits` can tighten these limits.
- **Secret exclusion.** The reproduction manifest must declare `includesSecrets` false. Export and preview scan manifest keys and values and all embedded payloads, including binary content, for supported token and key formats. These include GitLab personal access tokens (`glpat-`), GitHub fine-grained tokens (`github_pat_`), Slack bot and user tokens (`xoxb-`, `xoxp-`), API keys, bearer tokens, private keys, and credentials in URLs. JSON inspection also checks decoded keys and strings, including repeated keys. Detection is marker-based.
- **Project isolation.** Pins, receipts, and provenance must agree with the manifest. Project ID fields in the manifest and inspected JSON payloads must match the project being exported. Import also requires the caller's target project ID to match and refuses an existing destination.
- **Explicit approval.** Preview verifies the whole bundle without writing to the workspace. After reviewing the manifest, sizes, and licenses, the caller supplies the preview's `bundle_sha256` in an `ImportApproval`. This lowercase hex digest covers the complete file **including the seal**. Import recomputes it and checks the target project before creating the workspace. Replacing the file with a different valid bundle requires fresh approval.

## Atomic publication and crash recovery

Export writes and syncs a temporary file alongside the destination, then publishes it without overwriting an existing bundle. Import locks the workspace and creates a sibling of the destination named `.athena-import-staging-<sha256(project ID)>`. It writes the canonical `manifest.json` and embedded files there, checking the payload digests again and syncing each file. Before publication it rereads the staged files, verifies sizes and digests, and rejects missing or unexpected paths.

A single rename publishes the verified tree at `<workspace>/<project ID>`. On Unix, import also syncs the staged directories and the workspace's parent before the rename, then syncs the workspace afterward. A failure before rename leaves the destination absent and triggers staging cleanup. If the process exits before cleanup, the OS releases the lock. The next approved import for that project removes its abandoned stage under the lock and rebuilds it. A concurrent importer cannot acquire the lock to remove an active stage.

## Test results

On Linux, all 15 tests in `reproducible_research_bundle` passed. The round-trip tests check byte-identical exports, verify a separately acquired restricted dataset, and rerun a seeded calculation using the imported inputs. They compare deterministic output digests and expected metrics, including tolerance and drift cases. The recovery tests inject a write-stage interruption and terminate a child process mid-import, then retry and check the published tree.

The full `cargo test -p athena-storage` run passed 105 tests, with 0 failures and 5 ignored. This total includes the 15 bundle tests.
