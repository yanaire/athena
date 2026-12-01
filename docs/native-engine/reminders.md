# Native project reminders and measurements

The opt-in native desktop records local project reminders while its app process is open. An operator approves a schedule by selecting the native project, entering the message and choosing an interval in seconds.

```sh
athena-native schedule create-reminder --db "$native_db" --project "$project_id" \
  --every-seconds 3600 --message "Review today's experiment notes."
athena-native schedule list --db "$native_db" --project "$project_id"
athena-native schedule receipts --db "$native_db" --project "$project_id" --after 0
athena-native schedule disable --db "$native_db" --project "$project_id" --schedule "$schedule_id"
```

The first reminder is due one interval after creation. The host records a single overdue occurrence when the app reopens and resumes at the next future interval. A receipt records both the original due time and when it was recorded as Unix seconds. Disabling a schedule retains its history. The scheduler writes a local receipt and advances the due time in one SQLite transaction. It performs no model, network, system notification or external tool action.

Native desktop clients can listen for `athena-native-reminder` on the `native` window and invoke `native_list_reminders` with `projectId` and optional `after`. The command returns up to 128 receipts and a `nextCursor`. Cursors are exclusive and scoped to the same database and project. A client can recover missed live notifications using its last cursor.

## Recurring numeric measurements

Register a numeric experiment with `research plan` and keep the returned publication version and SHA-256. An operator approves recurring descriptive statistics by choosing that exact edition and an interval in the same project.

```sh
athena-native schedule create-measurement --db "$native_db" --project "$project_id" \
  --plan-version "$plan_version" --plan-sha256 "$plan_sha256" --every-seconds 3600
athena-native schedule list-measurements --db "$native_db" --project "$project_id"
athena-native schedule measurement-receipts --db "$native_db" --project "$project_id" --after 0
athena-native schedule disable-measurement --db "$native_db" --project "$project_id" \
  --schedule "$schedule_id"
```

The open native desktop processes due measurements alongside reminders. `schedule tick-measurements` processes due schedules once for the selected project when operating from the CLI. Work resumes after reopening or on the next explicit tick. The first occurrence is due one interval after creation. A late tick records the oldest pending due time once and resumes at the next future interval. Disabling keeps prior receipts and publications.

Athena rechecks the frozen plan hash and uses the same native `descriptive_stats` function as ordinary tool execution. The publication records the plan receipt, count, minimum, maximum, mean, units, original due time, and recording time. The publication, occurrence, and next due time commit in one SQLite transaction. Calculation uses no model or network. The report classifies the result as deterministic analysis with `independent_verification` set to `false`.

In the native desktop, open **Measurement schedules** beside the exact plan edition in **Results** or from its **Research board**. Review the fixed observations, units, plan digest and repeat interval, then approve the schedule. The same dialog can refresh schedules and receipts, page through history and stop a schedule. A published receipt opens its exact edition in Results.
