# Athena Phase 2: Collaborative Research Team — Backend Contract Handoff

Date: 2026-11-30  
UI Branch: `feature/antigravity-phase2-research-team`  
Base Workflow Revision: `feat/research-bot-verification` (`7c305d764956e1d9811dfa2877d307ad1f331568`)

This document records the current runtime implementation status in `runtime/` and specifies the exact RPC, storage, and SSE event contracts required from the backend (Codex) to power persistent multi-bot collaboration without mock or fabricated UI state.

---

## 1. Current Runtime Audit (8 Core Contracts)

| Contract | Status | Current Implementation in `runtime/` | Gap for Phase 2 |
| :--- | :--- | :--- | :--- |
| **1. Bot Registry** | **Not implemented** *(partial role config)* | Static 8-role map in `runtime/worker-roles.ts` (`worker`, `mission`, `literature`, `experiment`, `verification`, `writer`, `editor`, `reviewer`) and role-level model assignment via `setWorkerModelPreference` (`runtime/server.ts:252`). | No CRUD RPC or SQLite schema for persistent user-created Research Bots (name, geometric avatar seed, role, system prompt, allowed tools/skills, model profile, active state). |
| **2. Agent-to-Agent Messaging** | **Partial** *(parent ↔ ephemeral child only)* | Parent Pi session delegates one-shot child tasks via `spawn_agent` / `wait_for_agents` (`runtime/manager.ts`, `runtime/orchestration.ts`). | No structured peer-to-peer or coordinator-to-bot message bus emitting user-visible handoff messages with `fromBotId` / `toBotId` without leaking raw tool JSON. |
| **3. Shared Conversation Store** | **Partial** *(session journal only)* | Session-scoped SQLite + JSONL transcripts (`runtime/history.ts`, `runtime/orchestration-journal.ts`). | Messages lack `speakerBotId`, `targetBotIds`, `threadKind` (`project_team` vs `bot_direct`), and `executionMode` (`single` \| `team` \| `autonomous`). |
| **4. Mention Routing** | **Not implemented** | Composer sends `@` mention metadata in UI, but `runtime/server.ts` / `manager.ts` submits all prompts to the single active parent Pi session. | No `@bot` parser/router to dispatch a user turn to a specific persistent Bot or target subset in Team mode. |
| **5. Persistent Agent Memory** | **Partial** *(project-level only)* | Project-scoped Research Books & verified knowledge decisions (`runtime/research.ts`: `getResearch`, `decideKnowledge`). | No per-bot durable memory store (`bot_memory`) scoped across sessions within a project or workspace. |
| **6. Steering API** | **Not implemented in host** | Pi bridge contracts define `steer` / `follow_up` (`pi-bridge-contracts.d.ts`), but host rejects prompts while busy (`docs/ui-capability-audit.md`). | Host needs mid-run steering RPC (`steerRun` or `pi` `steer` command) with delivery receipt and UI queue sync. |
| **7. Scheduler** | **Not implemented** | Event-driven checkpoint resumption exists (`resumeResearch`, `answerResearch`), but no cron/interval wake-up service. | No scheduled or recurring research trigger RPC / persistence. |
| **8. Approval & Permissions** | **Partial** | Project execution policy (`setProjectExecution`), research decision checkpoint (`answerResearch`), and UI approval sheet wired to `capabilities.decideApproval`. | General tool-level interactive approval queue (`listApprovals`, `decideApproval`) needs consistent host emission in `WorkspaceSnapshot.approvals`. |

---

## 2. Proposed Backend Interfaces (`host-wire.d.ts` & `task-manager.d.ts`)

### 2.1 Bot Registry

```ts
export type BotKind = 'persistent' | 'ephemeral_subagent';
export type BotStatus = 'available' | 'coordinating' | 'running' | 'waiting_approval' | 'completed' | 'failed';

export interface ResearchBot {
  readonly id: string;
  readonly name: string;
  readonly role: WorkerRole | 'coordinator' | 'custom';
  readonly description: string;
  readonly avatarSeed: string;
  readonly modelProfileId: string | null;
  readonly skillIds: readonly string[];
  readonly mcpServerIds: readonly string[];
  readonly systemPrompt?: string;
  readonly builtIn: boolean;
  readonly status: BotStatus;
  readonly lastActiveAt: string | null;
  readonly revision: number;
}

// RPC Methods:
// - listBots(projectId?: string): Promise<{ bots: readonly ResearchBot[] }>
// - saveBot(input: Omit<ResearchBot, 'status' | 'lastActiveAt' | 'builtIn'>): Promise<{ bot: ResearchBot }>
// - deleteBot(botId: string, revision: number): Promise<{ deleted: true }>
// - openBotDirectSession(botId: string): Promise<WireSessionActivation>
```

### 2.2 Shared Conversation, Mention Routing & Execution Mode

```ts
export type ResearchExecutionMode = 'single' | 'team' | 'autonomous';

export interface TeamMessageMetadata {
  readonly speakerBotId: string | null;       // null for user
  readonly speakerName?: string;
  readonly speakerRole?: string;
  readonly targetBotIds?: readonly string[];  // parsed @mentions or delegation targets
  readonly handoffKind?: 'delegation' | 'report' | 'verification' | 'direct';
  readonly artifactRefs?: readonly { readonly id: string; readonly version: string; readonly name: string }[];
}

// Extended prompt / session RPC:
// - setSessionMode(sessionId: string, mode: ResearchExecutionMode): Promise<{ mode: ResearchExecutionMode }>
// - pi(sessionId, { type: 'prompt', message, fileReferences, mentions?: readonly string[], targetBotId?: string | null, mode?: ResearchExecutionMode })
```

### 2.3 Agent-to-Agent Messaging Events (SSE `/api/events`)

To avoid exposing raw JSON, internal task IDs, or duplicate events in the chat stream:

```ts
export interface BotMessageEvent {
  readonly type: 'bot_message';
  readonly sessionId: string;
  readonly runId: string;
  readonly messageId: string;               // idempotency key for deduplication
  readonly speakerBotId: string;
  readonly targetBotIds: readonly string[];
  readonly summary: string;                 // concise user-facing work update (never hidden chain-of-thought)
  readonly handoffKind: 'delegation' | 'report' | 'verification';
  readonly artifactRefs?: readonly { readonly id: string; readonly version: string; readonly name: string }[];
  readonly timestamp: number;
}
```

### 2.4 Steering API & Approval Queue

```ts
// Steering RPC (when host capability 'steer_run' is advertised):
// - steerRun(sessionId: string, runId: string, input: { message: string; delivery: 'steer' | 'follow_up'; targetBotId?: string | null }): Promise<{ queuedId: string; accepted: true }>

// Approval RPC (when host capability 'decideApproval' is advertised):
// - decideApproval(approvalId: string, decision: 'allow_once' | 'reject', note?: string): Promise<{ approvalId: string; status: 'approved' | 'rejected' }>
```

### 2.5 Persistent Agent Memory & Scheduler (Future Phase)

```ts
// Per-bot durable memory:
// - listBotMemory(botId: string, projectId?: string): Promise<{ entries: readonly BotMemoryEntry[] }>
// - deleteBotMemory(botId: string, entryId: string): Promise<{ deleted: true }>

// Scheduler (opt-in local cron/interval triggers):
// - listSchedules(projectId: string): Promise<{ schedules: readonly ResearchSchedule[] }>
// - saveSchedule(input: ResearchScheduleInput): Promise<{ schedule: ResearchSchedule }>
// - setScheduleEnabled(scheduleId: string, enabled: boolean): Promise<{ schedule: ResearchSchedule }>
```

---

## 3. UI Capability Honesty Rules
Until the backend advertises these capabilities in `HostBootstrap.capabilities`:
- The UI distinguishes **persistent team roles** (mapped to `workerRoles` + local role presets) from **ephemeral subagents** (runtime tasks/attempts).
- Unimplemented contracts (`Bot Registry` server persistence, `Mention Routing`, `Steering`, `Scheduler`, `Persistent Agent Memory`, `Browser` automation, `Device`, `Files`, `Diff`, `Computer Use`, `Code Mode`) explicitly disclose their status and never fabricate fake bot replies or fake execution progress.
