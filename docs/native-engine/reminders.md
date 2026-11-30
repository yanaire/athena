# Native project reminders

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
