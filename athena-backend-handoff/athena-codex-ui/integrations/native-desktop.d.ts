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
  readonly "bot_direct": boolean;
  readonly "bot_registry": boolean;
  readonly "cancellation": boolean;
  readonly "citationVerification": boolean;
  readonly "descriptiveStats": boolean;
  readonly "extensions": boolean;
  readonly "mention_routing": boolean;
  readonly "modelSelection": boolean;
  readonly "paperDiscovery": boolean;
  readonly "projects": boolean;
  readonly "publications": boolean;
  readonly "reminderManagement": boolean;
  readonly "replay": boolean;
  readonly "researchBoard": boolean;
  readonly "scheduledReminders": boolean;
  readonly "sessions": boolean;
  readonly "streaming": boolean;
  readonly "system_web_links": boolean;
  readonly "team_mode": boolean;
};

export type Project = {
  readonly "id": string;
  readonly "model": string | null;
  readonly "modelTools": boolean;
  readonly "name": string;
};

export type ReplayPage = {
  readonly "events": ReadonlyArray<Event>;
  readonly "highWater": number;
};

export type Session = {
  readonly "id": string;
  readonly "name": string;
  readonly "projectId": string;
};

export type Snapshot = {
  readonly "capabilities": NativeCapabilities;
  readonly "engineKind": EngineKind;
  readonly "projects": ReadonlyArray<Project>;
  readonly "selectedProjectId": string | null;
  readonly "selectedSessionId": string | null;
  readonly "sessions": ReadonlyArray<Session>;
};

export type Started = {
  readonly "runId": string;
};

export type DesktopPayload = Snapshot | LiveEvent | Started | ReplayPage;
