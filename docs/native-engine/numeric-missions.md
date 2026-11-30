# Native numeric missions

A numeric mission coordinates the existing blinded trial engine. Register one to four trial plans first with `research plan`. All candidates use the same local Ollama model. The independently selected Overall and Mission bots have stable project IDs and pinned revisions. They act separately from each candidate's Worker and Reviewer.

```sh
athena-native research mission propose --db ./native-data/study.db --project PROJECT \
  --title "Replicate the numerical criterion" --overall OVERALL_ID --planner MISSION_ID \
  --plan-version 1 --plan-version 2 --max-iterations 2 --timeout-seconds 300
athena-native research mission approve --db ./native-data/study.db --project PROJECT \
  --mission MISSION --proposal-sha256 PROPOSAL_SHA256 --note "Approve this frozen iteration."
athena-native research mission run --db ./native-data/study.db --project PROJECT --mission MISSION
```

The Mission bot proposes an evaluation of the next frozen candidate in the supplied order. The approval binds the exact proposal digest and an operator rationale. The numeric run then uses the original isolated Worker and Reviewer protocol. The checkpoint links the approval to the tool receipts, measured outcome and any existing Book decisions. The Overall bot's synthesis is commentary. Book promotion remains an explicit operator action.

An unsupported measured criterion opens `next_available` when a frozen candidate and iteration budget remain. Use `research mission next` to create the next proposal, then approve that new digest. A supported criterion closes the mission with `goal_met`. An exhausted iteration budget closes it with `iteration_limit`. The time budget runs from mission creation across restarts. A stable project lease serializes admission and checkpoint writes.

Use `research mission status` to read durable progress and `research mission stop --note NOTE` to stop new work and cancel active computation. A later `run` on a settled checkpoint returns the stored result. When the process stopped after the trial completed, resuming revalidates the existing measurement receipts before recording the checkpoint. A terminal failed measurement in the underlying trial journal requires operator inspection.

The live arm64 Ollama check used `qwen3:0.6b`. The first approved candidate reproduced a mean of 4.0 and missed its expected mean of 7.0. The next candidate required a new approval and reproduced a mean of 5.0, which met its criterion. The first Overall synthesis incorrectly described the target 7.0 as the measured mean and claimed success. The host retained the measured 4.0 and required a new approval. Reopening the terminal mission kept model requests, published editions, runs and journal events unchanged. [Synthetic mission receipt](evidence/synthetic-mission.json)
