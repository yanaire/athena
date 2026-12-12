import * as Schema from "effect/Schema";

// Both hosts expose the same versioned Rust projection. Never accept a trial
// embedded in a user file or a portable shelf copy as a host replay receipt.
export const contractVersion = 1;
const receiptSchema = Schema.Struct({
  name: Schema.NonEmptyString,
  version: Schema.Int,
  size: Schema.Int,
  sha256: Schema.String,
  media_type: Schema.NonEmptyString,
});
const trialSchema = Schema.Struct({
  receipt: receiptSchema,
  baseline: Schema.Number,
  proposed: Schema.Number,
  minimum: Schema.Number,
  improvement: Schema.Number,
  reproduced: Schema.Boolean,
  supported: Schema.Boolean,
  seed: Schema.Int,
});
const studySchema = Schema.Struct({
  status: Schema.Literals([
    "running",
    "completed",
    "cancelled",
    "paused",
    "expired",
    "needs_revision",
  ]),
  pending: Schema.NullOr(Schema.String),
  lastStep: Schema.NullOr(Schema.String),
  revision: Schema.NullOr(Schema.String),
  lastError: Schema.NullOr(Schema.String),
  goal: Schema.NullOr(Schema.String),
  sources: Schema.Int,
  withExcerpts: Schema.Int,
  reviewed: Schema.Boolean,
  remainingSteps: Schema.Int,
  remainingSeconds: Schema.Int,
  searches: Schema.Int,
  experiments: Schema.Int,
  firstOutput: Schema.Int,
  trials: Schema.Array(trialSchema),
  findings: Schema.Array(
    Schema.Struct({ receipt: receiptSchema, summary: Schema.String, summaryKo: Schema.String }),
  ),
});
const indexSchema = Schema.Struct({
  contractVersion: Schema.Literal(contractVersion),
  draft: Schema.optional(Schema.Boolean),
  outputs: Schema.Array(receiptSchema),
  study: Schema.optional(studySchema),
});
export type Receipt = typeof receiptSchema.Type;
export type Trial = typeof trialSchema.Type;
export type Study = typeof studySchema.Type;
export type OutputIndex = typeof indexSchema.Type;
const isIndex = Schema.is(indexSchema);
const isTrial = Schema.is(trialSchema);
export function validateIndex(value: unknown): OutputIndex {
  if (!isIndex(value)) throw new Error("Unsupported Athena response");
  const { outputs, study } = value;
  if (!outputs.every((r) => r.version > 0 && r.size >= 0 && /^[a-f0-9]{64}$/.test(r.sha256)))
    throw new Error("Invalid output");
  if (study) {
    const current = outputs.slice(study.firstOutput);
    if (
      study.firstOutput < 0 ||
      study.firstOutput > outputs.length ||
      study.withExcerpts > study.sources ||
      !study.trials.every((t) => current.some((r) => validTrial(t, r))) ||
      !study.findings.every((f) => current.some((r) => matches(f.receipt, r)))
    )
      throw new Error("Invalid study index");
  }
  return value;
}
export type Origin = { thread: string; receipt: Receipt; trial?: Trial };
export type Pin = Pick<Receipt, "version" | "sha256"> & { mediaType: "text/csv" | "model/step" };

export function matches(a: Receipt, b: Receipt) {
  return (
    a.name === b.name &&
    a.version === b.version &&
    a.sha256 === b.sha256 &&
    a.size === b.size &&
    a.media_type === b.media_type
  );
}

export function validTrial(t: Trial, receipt: Receipt) {
  return (
    isTrial(t) &&
    matches(t.receipt, receipt) &&
    receipt.name.endsWith("-verification_report.json") &&
    [t.baseline, t.proposed].every((x) => Number.isFinite(x) && x >= 0 && x <= 1) &&
    t.minimum >= 0.01 &&
    t.minimum <= 0.5 &&
    Number.isInteger(t.seed) &&
    typeof t.reproduced === "boolean" &&
    Math.abs(t.proposed - t.baseline - t.improvement) <= Number.EPSILON &&
    t.supported === (t.reproduced && t.improvement + Number.EPSILON >= t.minimum)
  );
}

export async function sha256(bytes: ArrayBuffer) {
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(digest), (x) => x.toString(16).padStart(2, "0")).join("");
}
export function encodeBytes(bytes: Uint8Array) {
  let data = "";
  for (let offset = 0; offset < bytes.length; offset += 24576) {
    data += btoa(String.fromCharCode(...bytes.subarray(offset, offset + 24576)));
  }
  return data;
}
export function downloadBlob(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.download = name;
  a.href = url;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 30000);
}
export const delta = (n: number, locale: string) =>
  (n > 0 ? "+" : "") + (n * 100).toFixed(2) + (locale.startsWith("ko") ? "%p" : " pp");
