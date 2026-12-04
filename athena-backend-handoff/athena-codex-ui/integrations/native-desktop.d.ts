// Generated from Athena Core by scripts/native-desktop-types.mjs.

export type AppearancePreferences = {
  readonly "defaultSideView": AppearanceSideView;
  readonly "dismissedMigrationFingerprints"?: ReadonlyArray<string>;
  readonly "reducedMotion": boolean;
  readonly "sendKey": AppearanceSendKey;
  readonly "sidebarCollapsed"?: boolean | null;
  readonly "textSize": AppearanceTextSize;
  readonly "theme": AppearanceTheme;
};

export type AppearanceSendKey = "enter" | "mod-enter";

export type AppearanceSideView = "home" | "browser" | "files" | "workflow" | "artifacts" | "timeline" | "knowledge" | "research";

export type AppearanceTextSize = "compact" | "default" | "large";

export type AppearanceTheme = "light" | "dark" | "system";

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
  readonly "appearancePreferences": boolean;
  readonly "attachmentImport": boolean;
  readonly "autonomousStudy": boolean;
  readonly "bot_direct": boolean;
  readonly "bot_registry": boolean;
  readonly "cancellation": boolean;
  readonly "chatMcp": boolean;
  readonly "citationVerification": boolean;
  readonly "code_mode": boolean;
  readonly "descriptiveStats": boolean;
  readonly "emgAnalysis": boolean;
  readonly "engineeringRuns": boolean;
  readonly "extensions": boolean;
  readonly "figurePreview": boolean;
  readonly "literatureEvidence": boolean;
  readonly "measurementScheduling": boolean;
  readonly "mention_routing": boolean;
  readonly "modelSelection": boolean;
  readonly "nativeProviderSettings": boolean;
  readonly "numericMission": boolean;
  readonly "optimize": boolean;
  readonly "paperDiscovery": boolean;
  readonly "paperExport": boolean;
  readonly "paperWriting": boolean;
  readonly "pdfPreview": boolean;
  readonly "pluginExecution": boolean;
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
  readonly "workspaceShell": boolean;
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
  readonly "description": string | null;
  readonly "id": string;
  readonly "model": string | null;
  readonly "modelTools": boolean;
  readonly "name": string;
  readonly "reasoningLevel": string | null;
};

export type ProjectTemplate = "research";

export type ProviderAdapterView = {
  readonly "adapterId": string;
  readonly "apiKey": string;
  readonly "apiKeyEnvDefault": string | null;
  readonly "defaultEndpoint": string | null;
  readonly "displayName": string;
  readonly "endpointMode": string;
  readonly "oauthNote": string;
  readonly "supportsImageInput": boolean;
  readonly "supportsReasoningLevel": boolean;
  readonly "supportsStructuredOutput": boolean;
  readonly "supportsTools": boolean;
};

export type ProviderAuthMode = "none" | "api_key" | "env_var" | "oauth_official_unavailable";

export type ProviderConnectionView = {
  readonly "modelCount": number;
};

export type ProviderCredentialStatus = "not_required" | "missing" | "configured" | "expired" | "revoked" | "unavailable";

export type ProviderCredentialView = {
  readonly "credentialStatus": ProviderCredentialStatus;
  readonly "hasCredential": boolean;
  readonly "revision": number;
};

export type ProviderModelView = {
  readonly "contextWindow": number | null;
  readonly "id": string;
  readonly "reasoningLevels": ReadonlyArray<string>;
  readonly "supportsImageInput": boolean;
  readonly "supportsReasoningLevel": boolean;
  readonly "supportsStructuredOutput": boolean;
  readonly "supportsTools": boolean;
};

export type ProviderProfileInput = {
  readonly "adapterId": string;
  readonly "apiKeyEnv": string | null;
  readonly "apiKeyOrigin": string | null;
  readonly "authMode": ProviderAuthMode;
  readonly "displayName": string;
  readonly "endpoint": string | null;
  readonly "id": string | null;
  readonly "revision": number | null;
};

export type ProviderProfileView = {
  readonly "adapterId": string;
  readonly "apiKeyEnv": string | null;
  readonly "apiKeyOrigin": string | null;
  readonly "authMode": ProviderAuthMode;
  readonly "credentialStatus": ProviderCredentialStatus;
  readonly "defaultModel": string | null;
  readonly "displayName": string;
  readonly "endpoint": string | null;
  readonly "hasCredential": boolean;
  readonly "id": string;
  readonly "isActive": boolean;
  readonly "reasoningLevel": string | null;
  readonly "revision": number;
  readonly "updatedAt": number;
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
  readonly "activeProviderProfileId": string | null;
  readonly "capabilities": NativeCapabilities;
  readonly "engineKind": EngineKind;
  readonly "managedStoragePath": string;
  readonly "projects": ReadonlyArray<Project>;
  readonly "providerId": string;
  readonly "selectedProjectId": string | null;
  readonly "selectedSessionId": string | null;
  readonly "sessions": ReadonlyArray<Session>;
};

export type Started = {
  readonly "runId": string;
};

export type DesktopPayload = Snapshot | LiveEvent | Started | ReplayPage | ProviderProfileView | ReadonlyArray<ProviderProfileView> | ReadonlyArray<ProviderAdapterView> | ReadonlyArray<ProviderModelView> | ProviderCredentialView | ProviderConnectionView;
