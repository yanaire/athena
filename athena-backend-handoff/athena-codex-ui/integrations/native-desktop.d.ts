// Generated from Athena Core by scripts/native-desktop-types.mjs.

export type EngineKind = "native";

export type Event = {
  readonly "bot_id": string;
  readonly "kind": string;
  readonly "payload": unknown;
  readonly "run_id": string;
  readonly "seq": number;
  readonly "session_id": string;
  readonly "task_id": string;
  readonly "version": number;
};

export type LiveEvent = {
  readonly "event": Event;
  readonly "projectId": string;
};

export type NativeCapabilities = {
  readonly "attachmentImport": boolean;
  readonly "bot_direct": boolean;
  readonly "bot_registry": boolean;
  readonly "cancellation": boolean;
  readonly "citationVerification": boolean;
  readonly "code_mode": boolean;
  readonly "descriptiveStats": boolean;
  readonly "emgAnalysis": boolean;
  readonly "engineeringRuns": boolean;
  readonly "extensions": boolean;
  readonly "figurePreview": boolean;
  readonly "measurementScheduling": boolean;
  readonly "mention_routing": boolean;
  readonly "modelSelection": boolean;
  readonly "numericMission": boolean;
  readonly "paperDiscovery": boolean;
  readonly "paperExport": boolean;
  readonly "paperWriting": boolean;
  readonly "pdfPreview": boolean;
  readonly "projects": boolean;
  readonly "publicPdfAcquisition": boolean;
  readonly "publications": boolean;
  readonly "reminderManagement": boolean;
  readonly "replay": boolean;
  readonly "researchBoard": boolean;
  readonly "researchKnowledge": boolean;
  readonly "scheduledReminders": boolean;
  readonly "scopedRouting": boolean;
  readonly "sessions": boolean;
  readonly "streaming": boolean;
  readonly "system_web_links": boolean;
  readonly "team_mode": boolean;
};

export type PiArchiveBranch = {
  readonly "leafSha256": string;
  readonly "messages": number;
  readonly "ordinal": number;
  readonly "sessionId": string;
};

export type PiArchiveEntry = {
  readonly "role": PiArchiveRole;
  readonly "seq": number;
  readonly "sourceEntrySha256": string;
  readonly "stopReason": PiStopReason | null;
  readonly "text": string;
  readonly "timestamp": string | null;
};

export type PiArchivePage = {
  readonly "branch": PiArchiveBranch;
  readonly "entries": ReadonlyArray<PiArchiveEntry>;
  readonly "highWater": number;
  readonly "readOnly": boolean;
  readonly "sourceSessionSha256": string;
  readonly "sourceSha256": string;
};

export type PiArchiveRole = "user" | "assistant";

export type PiStopReason = "pending" | "stop" | "length" | "toolUse" | "error" | "aborted" | "deferred";

export type Project = {
  readonly "id": string;
  readonly "model": string | null;
  readonly "modelTools": boolean;
  readonly "name": string;
};

export type ReplayPage = {
  readonly "archive"?: PiArchivePage | null;
  readonly "events": ReadonlyArray<Event>;
  readonly "highWater": number;
};

export type Session = {
  readonly "botId"?: string | null;
  readonly "id": string;
  readonly "name": string;
  readonly "projectId": string;
};

export type Snapshot = {
  readonly "capabilities": NativeCapabilities;
  readonly "engineKind": EngineKind;
  readonly "projects": ReadonlyArray<Project>;
  readonly "providerId": string;
  readonly "selectedProjectId": string | null;
  readonly "selectedSessionId": string | null;
  readonly "sessions": ReadonlyArray<Session>;
};

export type Started = {
  readonly "runId": string;
};

export type DesktopPayload = Snapshot | LiveEvent | Started | ReplayPage;
