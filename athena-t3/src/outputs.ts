import * as Schema from "effect/Schema";
import { scopedThreadKey } from "@t3tools/client-runtime/environment";
import {
  AuthOrchestrationOperateScope,
  AuthTerminalOperateScope,
  type ScopedThreadRef,
} from "@t3tools/contracts";
import { useEffect } from "react";
import { create } from "zustand";
import { selectActiveRightPanel, useRightPanelStore } from "~/rightPanelStore";
import { usePrimaryEnvironmentId } from "~/state/environments";
import { useEnvironmentScope } from "~/state/session";
import {
  encodeBytes,
  sha256,
  validTrial,
  validateIndex,
  type Receipt,
  type OutputIndex,
  type Trial,
  type Pin,
} from "./contract";
import {
  editionId,
  kindFor,
  legacyId,
  listItems,
  putFile,
  RemovedCopy,
  savedCopies,
  scopeFor,
  selectItem,
  unsupported,
  UnsupportedFile,
} from "./library";

type Copies = { failures: string[]; unsupported: string[]; missing: string[] };
type State = Partial<OutputIndex> & {
  failed?: boolean;
  denied?: boolean;
  copies?: Copies;
  running?: boolean;
  waiting?: boolean;
};
const useFiles = create<Record<string, State>>(() => ({}));
const retries = new EventTarget();
export function useOutputs(ref: ScopedThreadRef) {
  return useFiles((s) => s[scopedThreadKey(ref)]);
}
export function retryCopies(ref: ScopedThreadRef, legacy = false) {
  retries.dispatchEvent(new CustomEvent(scopedThreadKey(ref), { detail: legacy }));
}

async function request<T>(path: string, body: unknown, signal?: AbortSignal) {
  const res = await fetch("/api/athena/" + path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    signal: signal ?? null,
  });
  if (!res.ok) throw new Error(String(res.status));
  const data = (await res.json()) as T & { error?: string };
  if (data.error) throw new Error(data.error);
  return data;
}
export async function attachFile(
  thread: string,
  blob: Blob,
  expected: string,
  mediaType: Pin["mediaType"],
  signal: AbortSignal,
  draft = false,
) {
  if (!blob.size || blob.size > (mediaType === "text/csv" ? 1 : 4) * 1024 ** 2)
    throw new Error("size");
  const bytes = await blob.arrayBuffer();
  if ((await sha256(bytes)) !== expected) throw new Error("digest");
  const data = encodeBytes(new Uint8Array(bytes));
  const result = await request<{ source?: Pin; size: number; reference: string; draft?: boolean }>(
    "selection",
    { thread, sha256: expected, data, mediaType, draft },
    signal,
  );
  const { source, size, reference } = result;
  const id = (mediaType === "text/csv" ? "CSV-" : "STEP-") + expected.slice(0, 24);
  if (reference !== id || size !== blob.size) throw new Error("digest");
  if (draft && result.draft) return reference;
  if (
    !source ||
    source.mediaType !== mediaType ||
    source.sha256 !== expected ||
    !Number.isSafeInteger(source.version) ||
    source.version < 1
  )
    throw new Error("digest");
  return reference;
}

export async function outputFile(thread: string, receipt: Receipt, signal?: AbortSignal) {
  const { data, trial } = await request<{ data: string; trial?: Trial | null }>(
    "research",
    {
      thread,
      action: "output",
      name: receipt.name,
      version: receipt.version,
    },
    signal,
  );
  const bytes = Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
  if (
    bytes.length !== receipt.size ||
    (await sha256(bytes.buffer)) !== receipt.sha256 ||
    (trial && !validTrial(trial, receipt))
  )
    throw new Error("Changed output");
  return {
    file: new File([bytes], receipt.name, { type: receipt.media_type }),
    origin: { thread, receipt, ...(trial ? { trial } : {}) },
  };
}

export function canView(name: string) {
  return (
    !!kindFor(name) &&
    (!name.endsWith(".json") ||
      /verification_report|measurements|signal_rms|observations-analysis|^rc_simulation\.json$/.test(
        name,
      ))
  );
}

const isRemoved = Schema.is(RemovedCopy);
const isUnsupported = Schema.is(UnsupportedFile);
export async function collect(
  thread: string,
  scope: string,
  outputs: readonly Receipt[],
  signal: AbortSignal,
  restoreLegacy = false,
) {
  const result: Copies = { failures: [], unsupported: [], missing: [] };
  if (!outputs.length) return result;
  const legacy = Number(
    localStorage.getItem(JSON.stringify(["athena.imported", scope, thread])) ?? 0,
  );
  const items = legacy ? await listItems(scope) : [];
  const ids = outputs.map((r) => editionId(scope, thread, r));
  const states = await savedCopies(ids);
  for (const [i, r] of outputs.entries()) {
    if (signal.aborted) break;
    if (!canView(r.name)) continue;
    const id = ids[i]!;
    if (r.size > 8 * 1024 ** 2) {
      result.unsupported.push(id);
      continue;
    }
    const state = states.get(id);
    if (state === "unsupported") result.unsupported.push(id);
    if (state) continue;
    if (
      i < legacy &&
      !restoreLegacy &&
      !items.some((item) => item.id === legacyId(scope, r.name, r.sha256) && item.name === r.name)
    ) {
      // The old counter could mean either a failed write or an explicit deletion.
      result.missing.push(r.name + " · v" + r.version);
      continue;
    }
    try {
      const { file, origin } = await outputFile(thread, r, signal);
      if (signal.aborted) break;
      await putFile(scope, file, { origin, auto: true, legacy: i < legacy });
    } catch (e) {
      if (signal.aborted) break;
      if (isRemoved(e)) continue;
      if (isUnsupported(e)) {
        result.unsupported.push(id);
        await unsupported(id);
      } else result.failures.push(r.name + " · v" + r.version);
    }
  }
  return result;
}

export function useWatchOutputs(
  ref: ScopedThreadRef,
  project: string | undefined,
  running: boolean,
  visible: boolean,
  waiting: boolean,
) {
  const { environmentId, threadId } = ref;
  const primary = usePrimaryEnvironmentId();
  const authorized = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  const canExecute = useEnvironmentScope(environmentId, AuthTerminalOperateScope);
  const enabled = primary === environmentId && authorized && canExecute;
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Observe the selected thread while its turn runs and refresh after completion or an explicit retry.
  useEffect(() => {
    const thread = { environmentId, threadId };
    const key = scopedThreadKey(thread);
    if (!enabled) {
      useFiles.setState({ [key]: { failed: true, denied: true } });
      return;
    }
    const scope = scopeFor(thread, project);
    const controller = new AbortController();
    const { signal } = controller;
    let fetching = false;
    let queued: boolean | undefined;
    async function refresh(legacy = false) {
      if (signal.aborted) return;
      if (fetching) {
        queued = queued || legacy;
        return;
      }
      fetching = true;
      try {
        const index = validateIndex(
          await request<unknown>("research", { thread: threadId, action: "outputs" }, signal),
        );
        if (signal.aborted) return;
        const previous = useFiles.getState()[key];
        const state: State = {
          ...index,
          running,
          waiting,
          ...(previous?.copies ? { copies: previous.copies } : {}),
        };
        useFiles.setState({ [key]: state });
        if (!visible && previous?.outputs && index.outputs.length > previous.outputs.length) {
          const panel = useRightPanelStore.getState();
          if (!selectActiveRightPanel(panel.byThreadKey, thread)) {
            selectItem(thread, scope, { kind: "outputs" });
            panel.open(thread, "athena");
          }
        }
        const copies = await collect(threadId, scope, index.outputs, signal, legacy).catch(() => ({
          failures: index.outputs.filter((r) => canView(r.name)).map((r) => r.name),
          unsupported: [],
          missing: [],
        }));
        if (!signal.aborted) useFiles.setState({ [key]: { ...state, copies } });
      } catch {
        if (!signal.aborted)
          useFiles.setState({ [key]: { ...useFiles.getState()[key], failed: true } });
      } finally {
        fetching = false;
        if (queued !== undefined) {
          const retry = queued;
          queued = undefined;
          void refresh(retry);
        }
      }
    }
    const reload = () => void refresh();
    const retry = (e: Event) => void refresh(e instanceof CustomEvent && e.detail === true);
    reload();
    const timer = running ? window.setInterval(reload, 2200) : undefined;
    if (visible) window.addEventListener("focus", reload);
    retries.addEventListener(key, retry);
    return () => {
      controller.abort();
      window.clearInterval(timer);
      window.removeEventListener("focus", reload);
      retries.removeEventListener(key, retry);
    };
  }, [enabled, environmentId, threadId, project, running, visible, waiting]);
}
