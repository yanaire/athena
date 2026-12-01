# Directed native bot runs

The native CLI stores stable bot IDs, versioned profiles, per-bot notes and directed deliveries in the managed project's native database. Display names can repeat. Role labels provide different system instructions through the same bounded agent loop. A role change or disable creates a new revision and supersedes pending deliveries for the former revision.

Create a managed project, conversation and worker. The commands return project and session IDs for subsequent operations.

```sh
athena-native research project --db ./native-data/lab.db --name "Bench study"
athena-native bot session --db ./native-data/lab.db --project PROJECT --name "Measurements"
athena-native bot create --db ./native-data/lab.db --project PROJECT \
  --bot worker-1 --role worker --name "Measurements worker"
athena-native bot create --db ./native-data/lab.db --project PROJECT \
  --bot reviewer-1 --role reviewer --name "Independent reviewer"
```

Address a task to the exact registered ID and use the returned task ID to run it.

```sh
athena-native bot dispatch --db ./native-data/lab.db --project PROJECT --session SESSION \
  --bot worker-1 --prompt "Use descriptive_stats for [2, 4, 6]. Report the mean."
athena-native bot run --db ./native-data/lab.db --project PROJECT --session SESSION \
  --task TASK --model LOCAL_MODEL --max-rounds 4 --timeout-seconds 120
```

A subsequent dispatch can attach the public final message of a completed peer run from the same project. The delivery pins the peer run and the recipient profile revision.

```sh
athena-native bot dispatch --db ./native-data/lab.db --project PROJECT --session SESSION \
  --bot reviewer-1 --source-run WORKER_RUN --prompt "Review this result and identify limitations."
athena-native bot run --db ./native-data/lab.db --project PROJECT --session SESSION \
  --task REVIEW_TASK --model LOCAL_MODEL --no-tools
athena-native bot inbox --db ./native-data/lab.db --project PROJECT --session SESSION \
  --bot reviewer-1
athena-native replay --db ./native-data/lab.db --session SESSION
```

Delivery is an explicit operator action. Typing a bot name or mention into a prompt leaves routing unchanged. A bot turn reads its own prior messages in the conversation, its project-scoped memory note from `bot memory` and any specifically attached peer answer. The built-in statistics tool uses its existing finite numeric bounds. `--max-tokens` additionally requires provider usage reports.

The session lease admits one run at a time across processes. Admission claims a delivery and records its actor identity in one database transaction. Each delivery is executed at most once. An interrupted attempt remains in the journal and a new delivery can be submitted under the current profile. Replay keeps the stable bot and task IDs on every event. Tool-start events include arguments only for the validated numeric statistics tool. A peer handoff records provenance and a model review is a separate claim. Verified research requires an evidence-backed determination.

The live macOS arm64 check used Ollama and `qwen3:0.6b`. The worker and reviewer each selected the statistics tool for the synthetic vector `[2, 4, 6]`, received count 3 and mean 4.0, and completed their run. The reviewer had access to the worker's answer through the explicit handoff. A separate CLI process reopened the database and replayed both recorded actors and tasks.

## Native Team mode

Give Chief a managed session and one to four distinct registered bot IDs. The model may make one `delegate_team` call. Each selected target can receive one task.

```sh
athena-native team run --db ./native-data/lab.db --project PROJECT --session SESSION \
  --model LOCAL_MODEL --bot worker-1 --bot reviewer-1 \
  --prompt "Delegate a separate bounded task to each selected bot, then synthesize their results."
```

Athena validates all requested targets and their instructions before starting any child. The parent tool receipt records stable child task, run and conversation IDs. Each child runs in a fresh detached conversation using only its assigned instruction, with tools and further delegation disabled. Two child requests can be active at a time. The chief shares one deadline with its children. The token budget reserves half for the chief and divides the remainder among the selected children. These limits use provider-reported usage when each turn ends.

Chief receives the exact public response for each completed child and an error receipt for unsuccessful work. The same result is preserved as a correlated tool message in the chief journal. The chief's next request can synthesize the result. Cancellation drops active child attempts and leaves queued work unstarted.

In the live arm64 Ollama check, `qwen3:0.6b` selected two registered bots and they returned `ALPHA-42` and `BETA-17`. A subsequent chief turn synthesized the delivered responses. The portable receipt includes the journaled plan, result delivery and child terminal records. Controlled tests established the two-request concurrency cap and the cancellation behavior. [Live Team receipt](evidence/synthetic-team.json)

The bundled macOS app also completed a live two-bot numerical Team run and displayed both child receipts. Two earlier prompts returned `empty_response` and `tool_limit`. A separate Team run was stopped during delegation. Its parent journal retained cancellation, one child had already completed, and the other child was cancelled. After relaunching, the app restored the earlier two-member receipt and the later cancellation. [Desktop Team acceptance](evidence/desktop-team.json)
