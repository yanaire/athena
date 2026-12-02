// Generated from Athena Core by scripts/native-desktop-types.mjs.

export type ApprovalPreview = {
  readonly "approvalSha256": string;
  readonly "environment": Environment;
  readonly "inputs": ReadonlyArray<Receipt>;
  readonly "request": ExecutionRequest;
  readonly "timeoutMs": number;
  readonly "tool": Tool;
};

export type ArtifactPin = {
  readonly "name": string;
  readonly "sha256": string;
  readonly "version": number;
};

export type Environment = {
  readonly "architecture": string;
  readonly "backend": string;
  readonly "executableSha256": string;
  readonly "executableVersion": string;
  readonly "packages": Readonly<Record<string, string>>;
  readonly "platform": string;
  readonly "processPolicy": string;
  readonly "runtime": RuntimeKind;
};

export type ExecutionReceipt = {
  readonly "cancelled": boolean;
  readonly "duration_ms": number;
  readonly "exit_code": number | null;
  readonly "isolation_level": PlatformIsolation;
  readonly "isolation_verification": PolicyVerification;
  readonly "platform": Platform;
  readonly "policy_hash": string;
  readonly "program": string;
  readonly "stderr_bytes": number;
  readonly "stderr_sha256": string;
  readonly "stdout_bytes": number;
  readonly "stdout_sha256": string;
  readonly "streams_complete": boolean;
  readonly "timed_out": boolean;
  readonly "tool_id": string;
};

export type ExecutionRequest = {
  readonly "botId": string | null;
  readonly "invocation": Invocation;
  readonly "projectId": string;
  readonly "runId": string;
  readonly "sessionId": string;
};

export type ExecutionResult = {
  readonly "approvalSha256": string;
  readonly "durationMs": number | null;
  readonly "environment": Environment;
  readonly "errorCode": string | null;
  readonly "executionId": string;
  readonly "executionReceipt"?: ExecutionReceipt | null;
  readonly "files": ReadonlyArray<Receipt>;
  readonly "inputs": ReadonlyArray<Receipt>;
  readonly "log": ProcessLog | null;
  readonly "request": ExecutionRequest;
  readonly "status": ExecutionStatus;
  readonly "structuredContent": unknown;
  readonly "surfaces": ReadonlyArray<Surface>;
  readonly "verification": ReadonlyArray<Verification>;
};

export type ExecutionStatus = "queued" | "preparing" | "approval_required" | "running" | "cancelling" | "completed" | "failed" | "cancelled" | "interrupted" | "timed_out";

export type Invocation = {
  readonly "idempotencyKey": string;
  readonly "inputs": ReadonlyArray<ArtifactPin>;
  readonly "parameters": unknown;
  readonly "plugin": PluginPin;
  readonly "timeoutMs": number | null;
  readonly "toolId": string;
};

export type Manifest = {
  readonly "architectures": ReadonlyArray<string>;
  readonly "associatedSkills": ReadonlyArray<string>;
  readonly "category": string;
  readonly "dependencies": Readonly<Record<string, string>>;
  readonly "description": string;
  readonly "executableDiscovery": string;
  readonly "installation": string;
  readonly "license": string;
  readonly "name": string;
  readonly "platforms": ReadonlyArray<string>;
  readonly "plugin": PluginPin;
  readonly "publisher": string;
  readonly "runtime": RuntimeKind;
  readonly "runtimeRequirements": ReadonlyArray<string>;
  readonly "schemaVersion": number;
  readonly "tools": ReadonlyArray<Tool>;
};

export type OutputFile = {
  readonly "mediaType": string;
  readonly "name": string;
  readonly "surface": SurfaceKind;
};

export type Permission = "local_process" | "read_project_artifact" | "publish_project_artifact";

export type Platform = "linux" | "macos" | "windows" | "other";

export type PlatformIsolation = "process_group" | "seatbelt_and_process_group" | "unsupported" | {
  readonly "windows_job_object": WindowsIsolation;
};

export type PluginInfo = {
  readonly "diagnostic": string;
  readonly "environment": Environment | null;
  readonly "manifest": Manifest;
  readonly "policy": Policy | null;
  readonly "state": PluginState;
};

export type PluginPin = {
  readonly "id": string;
  readonly "sha256": string;
  readonly "version": string;
};

export type PluginState = "available" | "not_installed" | "installed" | "ready" | "disabled" | "unsupported" | "dependency_missing" | "permission_required" | "failed";

export type Policy = {
  readonly "enabled": boolean;
  readonly "plugin": PluginPin;
  readonly "revision": number;
};

export type PolicyVerification = "verified" | "declared" | "unverified_by_host_os";

export type ProcessLog = {
  readonly "exitCode": number;
  readonly "stderrSha256": string;
  readonly "stdoutSha256": string;
};

export type Receipt = {
  readonly "media_type": string;
  readonly "name": string;
  readonly "project": string;
  readonly "run": string | null;
  readonly "session": string | null;
  readonly "sha256": string;
  readonly "size": number;
  readonly "version": number;
};

export type Resources = {
  readonly "cpuThreads": number;
  readonly "gpuRequired": boolean;
  readonly "memoryMib": number;
  readonly "timeoutMs": number;
};

export type RuntimeKind = "native_rust" | "wasi" | "managed_python" | "local_process" | "mcp_stdio" | "mcp_streamable_http" | "application_sdk" | "computer_use" | "remote_compute";

export type Surface = {
  readonly "artifact": Receipt;
  readonly "kind": SurfaceKind;
};

export type SurfaceKind = "json" | "data_table" | "chart" | "scientific_signal" | "medical_imaging" | "circuit" | "cad3d" | "mesh" | "scientific_field" | "training_dashboard";

export type Tool = {
  readonly "description": string;
  readonly "id": string;
  readonly "inputMediaType": string | null;
  readonly "inputSchema": unknown;
  readonly "outputSchema": unknown;
  readonly "outputs": ReadonlyArray<OutputFile>;
  readonly "permissions": ReadonlyArray<Permission>;
  readonly "resources": Resources;
  readonly "verification": ReadonlyArray<string>;
};

export type Verification = {
  readonly "absoluteTolerance": number;
  readonly "actual": number;
  readonly "expected": number;
  readonly "metric": string;
  readonly "passed": boolean;
};

export type WindowsIsolation = {
  readonly "app_container_required": boolean;
  readonly "kill_process_tree_on_job_close": boolean;
  readonly "restricted_token_required": boolean;
};

export type EngineeringPayload = Manifest | PluginInfo | Invocation | ApprovalPreview | ExecutionResult;
