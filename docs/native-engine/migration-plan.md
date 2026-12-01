# Migration plan and release gates

Baseline main is `de1b59050d3a8501672412e8e049f131a0d9e04e`. Branch from this revision. Keep each milestone reviewable. M0 targets main, M1 targets the M0 review branch until that review lands. Rebase or retarget after review. PR #37 targets the verification branch. Coordinate changes through reviewed host contracts and never assume that an open PR is part of main. [Feature inventory](legacy-feature-inventory.md)

| Milestone | Deliverable and dependency | Exit evidence for its PR |
| --- | --- | --- |
| M0 | Freeze the current model catalog, locate every legacy feature and state file, decide engine boundaries and publish event/host contracts. | Rebuild the locked catalog, run existing host, WASI, UI and branch-specific regression tests, record controlled vs live results and retain fixture paths. |
| M1 | Isolated Rust workspace, native provider trait, one Ollama adapter, standalone bounded tool loop, journal and CLI. | One provider stream through tool selection, result returned to the model, real final response, restart, negative-path and cancellation tests. Mark all other providers individually pending. Before parity: support the rest of the catalog, token-aware context folding, credential broker, steering and hard budget reservations. |
| M2 | Native tool grants and execution broker consume the M1 call/result boundary. Port existing MCP registration/verification, plugin and skill readers, pinned schemas, stdio/HTTP clients, Code Mode and Wasmtime jobs. | Preserve configured registrations and package revisions, negotiate protocol and transport, exercise list/call/cancel/reconnect and server shutdown. Repeat offline WASI/Python/QuickJS and project-confined file tests. Verify denied egress and stale grants. |
| M3 | Persistent bot registry, role/profile revisions, bot memory, scoped shared messages, explicit mentions, worker attempts, DAG and approval queue. | Create/update/disable/delete bots, route only to named or delegated participants, resume mailboxes after restart, prevent duplicate/cyclic work and grant or budget escalation under concurrency. |
| M4 | Hyra-inspired Overall, Mission, Worker and independent Review roles with bounded research decisions, Board and versioned Books. Depends on M2 execution evidence and M3 identities; reconcile verification-branch changes through its review. | Real experiment and independently reproduced evidence or a recorded rejection, comparable conditions, interruption and human decision tests. Observation/verified/convention transitions remain attributable. |
| M5 | Paper Discovery adapters and Rust PaperOrchestra orchestrator use M4's verified material manifest. | Bounded literature search with actual source metadata and OA terms, claim-level evidence, parallel figures and literature, reviewed draft and signed-off template license. Compile a real PDF, persist hashes of TeX/BibTeX/figures/data and report unresolved claims. |
| M6 | Consolidate memory, artifacts and scheduler. Connect the Rust host through the existing Tauri/bootstrap bridge. Integrate eligible desktop-control/CAD work once reviewed. | Real Team/Flow/Results/Tools views, state after reconnect and host restart. Exercise each supported interactive OS, native permission denial, takeover and cancellation. Publish whether scheduled work requires the app to remain open. |
| M7 | Import existing data, prove feature parity, select Rust as default, then retire the Pi SDK/process and Node backend. | Repeat platform install/launch/upgrade/rollback, persisted session migration, live provider and end-to-end research acceptance. Record matched performance samples. Delete legacy execution only after sign-off on each inventory row. |

## Storage transition and rollback

1. Run the two engines against separate storage roots until import and reversal have acceptance tests. The native DB has its own application ID/schema version and run journal. Existing `workspace.sqlite`, `connections.sqlite`, Pi JSONL, authentication files and project artifacts are source data.
2. For an M7 import, stop or coordinate the current writer. Use SQLite's backup API for a consistent snapshot that includes committed WAL data. Copy referenced session trees, package versions, source editions and artifact bytes to a user-private staging area. Record format/version, source identity, hashes and counts. Obtain secret references through the existing broker and preserve the legacy credential file/vault intact.
3. Resolve each project, session and worker attempt from `sessions` and scoped `records`. Validate the Pi header/cwd and the active leaf, import entry IDs and parent links, preserve both active and branched histories, tool IDs, calls/results, and compaction/steering entries. Store unknown entry formats verbatim in a quarantined import record and flag the corresponding session for review. Preserve UTF-8, ordering and multiline text.
4. Import into a fresh native destination inside a transaction per logical session. Record a unique source revision/row mapping for idempotent retries. Respect scoped foreign keys, grant revisions, evidence supersession, approval decisions and the source's request receipts. Reject unrelated or changed sources using the manifest, report unresolved references and refuse automatic cutover.
5. Compare counts and hashes, restore conversations against their active leaves, verify causal links on retries and re-open the destination from a second process. Test interrupted import, insufficient space, malformed history, revoked permissions, legacy and verification-branch formats and mixed schema versions. Run a clean second import and prove that the reports agree.
6. Switch the engine selector only after parity review. Keep the pre-cutover source and backup available for rollback. If there were post-cutover writes, retain that native journal separately and reconcile/export those new sessions before returning a project to a writable legacy host. Never allow two writers to a single legacy project store. There is no automatic reverse converter in M1.

### Review and import a legacy workspace

Open the migration section in native Settings to detect a source and review a dry run. Desktop detection checks `ATHENA_LEGACY_DATA_DIR` when set and otherwise checks `~/.athena/workspace`, the installed legacy desktop default. If the source lives elsewhere, set the variable to its absolute path before starting the app. The CLI takes the workspace directory explicitly.

Review the counts, warnings, provider sign-ins and items awaiting approval. Approve the displayed plan hash to execute. The import records a migration ID and leaves a source backup under `migration-backups` in the native data directory. For a CLI import, choose a native database and private backup directory outside the legacy workspace. Provider credentials require native sign-in. The plan and receipt identify disabled items that require explicit approval before use.

```sh
athena-native migration plan-workspace --source-dir "$legacy_dir"
athena-native migration import-workspace --db "$native_db" --source-dir "$legacy_dir" \
  --backup-dir "$backup_dir" --plan-sha256 "$reviewed_plan_sha" --approve
athena-native migration verify-workspace --db "$native_db" --migration-id "$migration_id"
athena-native migration rollback-workspace --db "$native_db" --migration-id "$migration_id" --approve
```

Use verification to check the saved receipt, backup digest and database integrity. Repeating an import of the same source snapshot returns the existing migration receipt. Rollback is available for an eligible import and retains its backup. If native activity has made rollback ineligible, preserve that activity for reconciliation.

The backup file contains `workspace.sqlite` only. It uses the same SQLite snapshot path as the standalone command below and includes committed WAL changes in a standalone database. The plan digest also binds the scanned contents of a supported `connections.sqlite` and the file observations used by the importer. These files and the originals remain in the legacy workspace. Retain that workspace for recovery of connections, session trees and artifacts. An import writes its records in one native transaction after checking that the captured source still matches the reviewed plan.

The supported workspace schemas are the original `de1b590` layout and the layout with the additional `records_project_kind` index. Each database scan accepts up to 100,000 rows, 24 MiB per text or BLOB field and 256 MiB of text and BLOB data. The importer reads up to 256 MiB of external files in total. Individual limits are 32 MiB and 100,000 entries for a Pi v3 tree, 16 MiB for a general file edition, 8 MiB for a project library original and 1 MiB for an analysis result. The Pi projection limits below also apply. A file must pass its scope, format and digest checks before it can become a native edition. The redacted archive uses a digest reference when a body exceeds 128 KiB or the combined archive bodies reach 64 MiB.

#### Native migration IPC

The native window has access to the following migration commands. Request argument names use camelCase. Migration response fields use snake_case. The nested workspace selection uses Core's camelCase fields. These payloads belong to the local migration commands. The generated `desktop-v1.schema.json` describes the Core desktop wire payloads.

| Command | Request arguments | Response |
| --- | --- | --- |
| `native_migration_detect` | Optional `sourceDir` | `{ detected, source_dir, source_dir_label, source_fingerprint, inventory }` |
| `native_migration_plan` | Optional `sourceDir` | `{ plan_sha256, source_dir_label, source_snapshot_sha256, counts, warnings, reauth_required, reapproval_required }` |
| `native_migration_execute` | Optional `sourceDir`, required `planSha256` and `approve` | Receipt fields with `selection` |
| `native_migration_status` | Optional `migrationId`, `offset` and `limit` | `{ runs, reauth_required, reapproval_required, legacy_archive_count, legacy_archive }` |
| `native_migration_rollback` | Required `migrationId` and `approve` | Receipt fields with `selection` |

`sourceDir` accepts an absolute path. Detection inventory reports which supported source databases and directories are present. The source fingerprint identifies a canonical source directory for notice dismissal and completed-run matching. `selection` uses the native workspace selection shape. Count fields describe projects, conversations, branches, bots, memory, provider profiles, artifacts, extensions, permission grants, schedules, archived records and provider reauthentication. `reauth_required` entries have `{ provider_id, profile_name, reason }`. `reapproval_required` entries have `{ item_kind, item_key, label, status }`.

Each receipt has `{ migration_id, source_dir_label, source_fingerprint, source_snapshot_sha256, backup_path, backup_sha256, plan_sha256, status, already_migrated, duplicates_created, counts, foreign_key_ok, quick_check_ok, reauth_required, reapproval_required }`. The integrity flags record checks performed by the committed transaction. Run `verify-workspace` to check current integrity. The status command returns a page of the requested migration's redacted archive or uses the latest recorded run when `migrationId` is omitted. `legacy_archive` is null before any import. Pages have `{ items, total, offset, limit }`, and each item has `{ seq, category, source_id, reason, redacted_body, source_sha256 }`. The default limit is 25, with a permitted range of 1 to 100 and a default offset of zero.

### Capture a legacy SQLite rollback copy

Create a private staging directory and choose a destination filename that does not exist. Save the JSON receipt alongside the copy and pass its `sha256` to validation.

```sh
athena-native migration snapshot --source "$legacy_dir/workspace.sqlite" \
  --destination "$staging_dir/workspace.backup.sqlite"
athena-native migration validate --snapshot "$staging_dir/workspace.backup.sqlite" \
  --sha256 "$recorded_sha256"
athena-native migration plan --snapshot "$staging_dir/workspace.backup.sqlite" \
  --sha256 "$recorded_sha256"
```

The snapshot captures one committed SQLite view, including WAL changes from an active writer. It accepts the original workspace layout at `de1b590` and the subsequent layout with the `records_project_kind` lookup index. The captured file retains its original indexes. Before publishing a standalone database, the command checks row counts and compares SQLite's resolved schema with the selected legacy layout. It checks column types and nullability, primary and unique keys, foreign-key mappings and actions, and index columns, order and collation. Validation also checks the file digest, integrity and foreign keys. The plan command revalidates the receipt and reports counts for projects, sessions, artifact records and other records without opening a destination database or displaying private records. The count includes all legacy artifact records. The selected analysis import below checks individual eligibility and file bytes. The Pi session trees, files referenced by the workspace and other databases require their own coordinated backup before an import or rollback.

### Import selected analysis results

Download the desired result from the legacy Results view. Use the artifact ID from its download URI (`/api/artifacts/<session>/<artifact>`) and the original project ID. The source is a standalone, validated `workspace.sqlite` snapshot. The command reads the exported result from standard input and verifies its byte length and SHA-256 against the selected project, session, task, attempt and immutable artifact version. It supports completed UTF-8 analysis CSV, JSON, Markdown and `.txt` results up to 1 MiB. Executable scripts and credentials stay outside this transfer. SQLite record values are never interpreted as filesystem paths.

```sh
athena-native migration import-artifact --db "$native_db" \
  --snapshot "$snapshot" --snapshot-sha256 "$snapshot_sha" \
  --source-project "$legacy_project" --artifact-id "$artifact_id" --approve < "$exported_file"
```

The receipt identifies the original session and version and the destination publication. Results from the same snapshot and legacy project share an isolated native project with the original project name. A retry returns the same edition. Distinct selected results with the same name receive distinct native editions. The import leaves the current desktop selection in place. Select the imported project and open Results to inspect the publications.

To undo an unused import, first select another project. This command removes all transferred editions for that source project and snapshot. It refuses the entire transaction if the imported project is selected, has native conversations, settings, notebooks, independent editions or other dependent records. The desktop may initialize its default team when the project is opened. These native profiles also prevent project removal. To exercise immediate rollback, inspect the import receipt before opening the project. The original legacy workspace, its snapshot and exported files remain available.

```sh
athena-native migration undo-artifact-project --db "$native_db" \
  --snapshot-sha256 "$snapshot_sha" --source-project "$legacy_project" --approve
```

The acceptance script uses the original Node `Storage` and `AnalysisFiles` APIs and the release CLI. Run `node scripts/accept-legacy-artifact.mjs target/release/athena-native` to reproduce the transfer, digest checks, limited undo and retained source data. [Acceptance receipt](evidence/legacy-analysis-artifact.json)

### Recover a pinned Pi session tree

The operator selects a backed-up Pi v3 JSONL file, its recorded SHA-256 and the destination project. The native CLI imports its original bytes in a single transaction and records its entry, message and leaf counts. Invalid digests, duplicate entry IDs, missing parents and unsupported versions fail before publication. Each project has a private recovery table. The raw tree can include model reasoning and extension metadata and has no publication or chat endpoint.

```sh
athena-native migration import-pi-tree --db "$native_db" --project "$project" \
  --sha256 "$tree_sha" < "$staging_dir/session.jsonl"
athena-native migration restore-pi-tree --db "$native_db" --project "$project" \
  --session-id "$session_id" --sha256 "$tree_sha" --destination "$private_dir/recovered.jsonl"
```

Recovery verifies the digest and creates a new private file. The pinned Pi SessionManager created a synthetic two-branch tree and reopened the recovered file with identical bytes and tree structure. This covers individual supplied v3 trees up to 32 MiB and 100,000 entries. [Round-trip receipt](evidence/pi-tree-round-trip.json)

### Display a verified tree as a read-only archive

After importing a private backup, explicitly approve its projection into the same native project. The receipt includes one native conversation ID per source leaf. Pass one of those IDs to the scoped reader or select its numbered branch from the native conversation list.

```sh
athena-native migration import-pi-archive --db "$native_db" --project "$project" \
  --source-session-id "$session_id" --sha256 "$tree_sha" --approve
athena-native migration read-pi-archive --db "$native_db" --project "$project" \
  --session-id "$archive_branch_id" --after 0 --limit 128
```

A branch follows its original ancestor path and retains public user and assistant text, entry timestamps and recognized Pi stop reasons. The archive reader returns typed entries and source hashes. The desktop shows plain text and disables sending. Unanswered prompts remain unanswered, and historical errors and aborts remain visible. No native journal events, run IDs, tool receipts or provider context are generated.

The original backup remains separately recoverable byte for byte. The display projection excludes private thinking, tool calls and results, attachments and custom metadata. It masks recognized credential patterns in public text. Review the selected backup before approval if it can contain secrets written as ordinary prose.

Retrying the same project, source session and digest returns the same branch IDs without replacing the active conversation. Projection is atomic and capped at 256 leaves, 16,384 displayed entries, 64 KiB per message and 32 MiB displayed across branches. The writable continuation below covers eligible branches. Bulk project mapping, external artifact reconciliation, delegated/tool histories, credential grants and older Pi formats remain open. [Native archive proof](evidence/pi-native-archive.json)

### Continue a supported Pi branch

After projecting the verified archive, inspect `continuationEligibility` in its receipt. Each row names the archived branch, counts unsupported entries and reports whether it contains complete alternating user and assistant turns. The `encodedHistoryBytes` and `maxHistoryBytes` fields measure the dialogue after JSON escaping, including role fields and array framing. A portable fork admits at most 112 KiB of history, leaving 16 KiB for instructions and a first prompt in the 128 KiB desktop Team context. The scoped desktop and CLI allow larger total contexts. Oversized branches stay readable in full and the continuation command reports `pi_continuation_context_limit` before creating a writable session. Review its public text and select the target project's model before approving the fork. The next model call will send those prior turns to the selected provider. A person can write a secret in ordinary prose that a token-pattern check cannot identify.

```sh
athena-native migration continue-pi-archive --db "$native_db" --project "$project" \
  --session-id "$archive_branch_id" --sha256 "$tree_sha" --approve
```

The receipt binds the new writable session to the destination project, archive branch, original tree digest and leaf digest. The fork supports plain public text and completed assistant turns. Historical model and reasoning-level selections are ignored. Attachments, tools, compaction, unknown entries, detected credentials, private reasoning and incomplete replies require operator review and remain available in the original backup. The provider receives the approved dialogue through the normal bounded chief context. Named workers retain their own histories. The archive displays the earlier turns, and the writable session's journal begins with its first native run. A retry returns the same fork without overwriting later work.

An unused fork can be removed explicitly. Select a different conversation first. The transaction verifies the project and tree digest, and refuses a fork with a native run or delegated task. Retain and reconcile any new native work before a project rollback. The original Pi tree and read-only branch remain recoverable in either case.

```sh
athena-native migration undo-pi-continuation --db "$native_db" --project "$project" \
  --session-id "$continued_session_id" --sha256 "$tree_sha" --approve
```

In a Linux run, Pi 1.6.0 created a two-turn fixture, the native CLI imported it, and a local Ollama model recalled its specimen code on a new turn. A new CLI process replayed the ten native events byte for byte, and the recovered Pi file matched its source. [Continuation receipt](evidence/pi-native-continuation.json)

## Regression and release evidence

The pinned catalog is reproducible with `npm ci --ignore-scripts` and `node scripts/check-native-baseline.mjs`. Source-level inventory and controlled regression cases are linked per feature. An installed desktop smoke, live provider call, controlled HTTP stream and pure policy unit test must be identified separately in release notes. Negative cases include unsolicited tool calls, read scope violations, leaked secrets, interrupted streams, post-cancel operations and cursor repair. [Legacy feature evidence](legacy-feature-inventory.md) · [Research and manuscript migration](research-workflows.md)

For the final EMG acceptance run, require user-supplied measurements and a recorded input digest, real literature metadata/coverage, explicit model and tool receipts, CSV and plots from execution, reviewer independence and a durable decision, followed by versioned TeX, BibTeX, PDF and report. Reopen the installed app and verify the same bot messages, DAG, result editions and file hashes. A controlled fixture or a local numeric smoke test satisfies only its own stage. Performance comparisons require the same case, account/model, inputs, tools, OS and build profile. Keep model-service time separate from engine startup, transport, tool, persistence and replay time.
