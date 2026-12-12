import type { ScopedThreadRef } from "@t3tools/contracts";
import { useGT, useLocale } from "gt-react";
import {
  BookOpen,
  Box,
  ChartNoAxesCombined,
  Download,
  FileArchive,
  Files,
  Library,
  MessageSquarePlus,
  RotateCw,
} from "lucide-react";
import { useState } from "react";
import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import { delta, downloadBlob, validTrial, type Receipt } from "./contract";
import { draftInChat } from "./composer";
import { editionId, kindFor, putFile, selectItem, type Item } from "./library";
import { canView, outputFile, retryCopies, useOutputs } from "./outputs";

export function OutputsView({
  threadRef,
  items,
  scope,
  open,
  project,
  afterDraft,
}: {
  threadRef: ScopedThreadRef;
  items: Item[] | undefined;
  scope: string;
  open: (item: Item) => void;
  project: boolean;
  afterDraft: () => void;
}) {
  const gt = useGT();
  const locale = useLocale();
  const state = useOutputs(threadRef);
  const [busy, setBusy] = useState<Receipt>();
  const [error, fail] = useState("");
  const { outputs, study, copies } = state ?? {};
  const books = items?.filter((i) => i.kind === "papers").length ?? 0;
  async function view(r: Receipt, download = false) {
    setBusy(r);
    fail("");
    try {
      const { file, origin } = await outputFile(threadRef.threadId, r);
      if (download) downloadBlob(file, file.name);
      else {
        open(await putFile(scope, file, { origin }));
        retryCopies(threadRef);
      }
    } catch {
      fail(gt`Could not open this output. Try downloading the original.`);
    } finally {
      setBusy(undefined);
    }
  }
  const labels: Record<string, string> = {
    "manuscript.md": gt`Manuscript`,
    "manuscript-draft.md": gt`Draft for review`,
    "project.athena": gt`Research archive`,
    "literature.md": gt`Retrieved papers`,
    "literature_review.md": gt`Literature review`,
    "research_gap.md": gt`Research question`,
    "comparison.md": gt`Comparison report`,
    "references.bib": gt`Bibliography`,
    "observations-analysis.json": gt`Column statistics`,
    "signal_rms.json": gt`Signal measurements`,
    "rc_sweep.csv": gt`Frequency response`,
    "rc_simulation.json": gt`Step response`,
  };
  const current = outputs?.slice(study?.firstOutput ?? 0) ?? [];
  const previous = outputs?.slice(0, study?.firstOutput ?? 0) ?? [];
  const featured: Receipt[] = [],
    other: Receipt[] = [];
  for (const r of current.toReversed()) {
    const kind = kindFor(r.name);
    const summary =
      !!labels[r.name] ||
      kind === "models" ||
      r.media_type === "application/pdf" ||
      r.name.endsWith("_measurements.json");
    const superseded = r.name === "manuscript-draft.md" && study?.status === "completed";
    (summary && !superseded && !featured.some((f) => f.name === r.name) ? featured : other).push(r);
  }
  const priority = (r: Receipt) =>
    r.name.startsWith("manuscript") ? 0 : r.name === "project.athena" ? 2 : 1;
  featured.sort((a, b) => priority(a) - priority(b));
  const list = (rows: Receipt[]) => (
    <ul className="divide-y divide-border/50">
      {rows.map((r) => {
        const id = editionId(scope, threadRef.threadId, r);
        const kind = kindFor(r.name);
        const readable = canView(r.name) && !copies?.unsupported.includes(id);
        const Glyph = !readable
          ? FileArchive
          : kind === "papers"
            ? BookOpen
            : kind === "models"
              ? Box
              : ChartNoAxesCombined;
        const book = kind === "papers" ? items?.find((i) => i.id === id) : undefined;
        const label = labels[r.name] ?? book?.title ?? r.name;
        return (
          <li key={id} className="flex items-center gap-2 py-1">
            <button
              type="button"
              className="flex min-w-0 flex-1 cursor-pointer items-center gap-3 rounded-md p-2 text-left hover:bg-accent"
              disabled={!!busy}
              onClick={() => void view(r, !readable)}
            >
              {busy === r ? (
                <Spinner />
              ) : (
                <Glyph className="size-4 shrink-0 text-muted-foreground" />
              )}
              <span className="min-w-0">
                <span className="block truncate text-sm">{label}</span>
                <span className="block truncate text-2xs text-muted-foreground tabular-nums">
                  {label !== r.name ? r.name + " · " : ""}v{r.version} ·{" "}
                  {Math.ceil(r.size / 1024).toLocaleString()} KB
                  {copies?.unsupported.includes(id) ? " · " + gt`Download only` : ""}
                </span>
              </span>
            </button>
            <Button
              variant="ghost-muted"
              size="icon-sm"
              disabled={!!busy}
              aria-label={gt`Download original` + " · " + r.name}
              onClick={() => void view(r, true)}
            >
              <Download />
            </Button>
          </li>
        );
      })}
    </ul>
  );
  const status = study?.status;
  const resume = () => {
    const inserted = draftInChat(
      threadRef,
      locale.startsWith("ko")
        ? "이 대화의 아테나 연구 상태와 저장된 근거를 먼저 확인한 뒤, 중복 실험 없이 남은 단계부터 이어서 진행해 줘."
        : "Check the Athena study status and existing evidence in this thread, then resume from the next unfinished step. Do not repeat completed experiments.",
    );
    if (!inserted) fail(gt`Unable to add to chat`);
    else afterDraft();
  };
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto scrollbar-gutter-both p-4 text-xs">
      {state?.failed && (
        <div role="alert" className="mb-3 rounded-lg border p-3 text-muted-foreground">
          <p>
            {state.denied
              ? gt`Research requires a local chat with permission to run tools.`
              : gt`Thread outputs unavailable. Saved copies are still on this device.`}
          </p>
          {!state.denied && (
            <Button size="compact" variant="ghost" onClick={() => retryCopies(threadRef)}>
              <RotateCw />
              {gt`Retry`}
            </Button>
          )}
        </div>
      )}
      {error && (
        <p role="alert" className="mb-3 text-destructive-foreground">
          {error}
        </p>
      )}
      {!!copies?.failures.length && (
        <div className="mb-3 rounded-lg border p-3" role="alert">
          <p>{gt`Some copies could not be saved on this device. The originals are still available.`}</p>
          <p className="my-1 break-words text-muted-foreground">{copies.failures.join(" · ")}</p>
          <Button size="compact" variant="outline" onClick={() => retryCopies(threadRef)}>
            <RotateCw />
            {gt`Retry`}
          </Button>
        </div>
      )}
      {!!copies?.missing.length && (
        <div className="mb-3 rounded-lg border p-3">
          <p>{gt`Older copies may have been removed. Restore them to this browser?`}</p>
          <p className="my-1 break-words text-muted-foreground">{copies.missing.join(" · ")}</p>
          <Button
            size="compact"
            variant="outline"
            onClick={() => retryCopies(threadRef, true)}
          >{gt`Restore copies`}</Button>
        </div>
      )}
      {study && (
        <div className="mb-4 flex flex-col gap-2 rounded-xl border border-border/70 bg-muted/20 p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 role="status" className="text-sm font-medium">
              {state?.waiting
                ? gt`Waiting for your decision`
                : status === "completed"
                  ? gt`Completed`
                  : status === "paused"
                    ? gt`Paused`
                    : status === "cancelled"
                      ? gt`Stopped`
                      : status === "expired"
                        ? gt`Execution limit reached`
                        : status === "needs_revision"
                          ? gt`Draft for review`
                          : state?.running
                            ? gt`In progress`
                            : gt`Ready to resume`}
            </h2>
            <span className="text-muted-foreground">
              {gt`Searches`} {study.searches} · {gt`Experiments`} {study.experiments}
            </span>
          </div>
          {study.goal && <p className="line-clamp-2 text-sm break-words">{study.goal}</p>}
          {study.sources > 0 && (
            <p className="leading-relaxed text-muted-foreground">
              {gt`Sources`} {study.sources} · {gt`With excerpts`} {study.withExcerpts} ·{" "}
              {study.reviewed ? gt`Reviewed` : gt`Not yet reviewed`}
            </p>
          )}
          {study.findings
            .slice(-2)
            .toReversed()
            .map(({ receipt, summary, summaryKo }) => (
              <p
                key={editionId(scope, threadRef.threadId, receipt)}
                className="border-t pt-2 leading-relaxed break-words tabular-nums"
              >
                {locale.startsWith("ko") ? summaryKo : summary}
              </p>
            ))}
          {study.revision && (
            <p className="leading-relaxed break-words whitespace-pre-line text-warning-foreground">
              {study.revision}
            </p>
          )}
          {study.lastError && (
            <p className="break-words">
              {gt`Last step failed`} · {study.lastError}
            </p>
          )}
          {study.pending && !state?.running && (
            <p>{gt`Check the previous run before retrying. Its outcome is unknown.`}</p>
          )}
          {study.trials
            .filter((trial) => validTrial(trial, trial.receipt))
            .map((trial) => (
              <div
                key={editionId(scope, threadRef.threadId, trial.receipt)}
                className="flex flex-col gap-2 border-t pt-3"
              >
                <p className="text-muted-foreground">
                  {gt`Synthetic data`} · {gt`Seed`} {trial.seed}
                </p>
                <div className="flex flex-wrap items-end justify-between gap-1 tabular-nums">
                  <div>
                    <div className="mb-1 text-muted-foreground">{gt`Balanced accuracy`}</div>
                    <span className="text-sm font-medium">
                      {(trial.baseline * 100).toFixed(2)}% → {(trial.proposed * 100).toFixed(2)}%
                    </span>
                  </div>
                  <strong className="text-lg font-semibold tracking-tight">
                    {delta(trial.improvement, locale)}
                  </strong>
                </div>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span>
                    {gt`Independent replay`} · {trial.reproduced ? gt`Matched` : gt`Mismatch`}
                  </span>
                  <span>
                    {!trial.reproduced
                      ? gt`Unverified`
                      : trial.supported
                        ? gt`Threshold met`
                        : gt`Below threshold`}
                  </span>
                </div>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => void view(trial.receipt)}
                  disabled={!!busy}
                >
                  <ChartNoAxesCombined />
                  {gt`View chart`}
                </Button>
              </div>
            ))}
          {status === "completed" && current.some((r) => r.name === "manuscript.md") && (
            <p className="leading-relaxed text-muted-foreground">{gt`Model interpretation · no independent peer review`}</p>
          )}
          {status !== "completed" && status !== "cancelled" && (
            <p className="text-muted-foreground tabular-nums">
              {gt`Remaining`} · {Math.floor(study.remainingSeconds / 60)}:
              {String(study.remainingSeconds % 60).padStart(2, "0")} · {gt`Steps`}{" "}
              {study.remainingSteps}
            </p>
          )}
          {!state?.running &&
            !state?.waiting &&
            !state?.failed &&
            (status !== "completed" || !!study.pending) &&
            status !== "cancelled" && (
              <Button variant="outline" size="sm" onClick={resume}>
                <MessageSquarePlus />
                {gt`Continue in chat`}
              </Button>
            )}
        </div>
      )}
      {!outputs && !state?.failed ? (
        <Spinner className="m-auto" />
      ) : !outputs?.length && !state?.failed ? (
        <div className="m-auto flex max-w-64 flex-col items-center gap-3 py-6 text-center">
          <Files className="size-7 text-muted-foreground" />
          <h3 className="text-sm font-medium">{gt`No outputs yet`}</h3>
          <p className="leading-relaxed text-muted-foreground">{gt`Describe a research topic in chat. Papers, models and experiment files appear here.`}</p>
        </div>
      ) : (
        <>
          {!!featured.length && list(featured)}
          {(
            [
              [gt`Run files`, other],
              [gt`Previous studies`, previous.toReversed()],
            ] as const
          ).map(([label, rows]) =>
            rows.length ? (
              <details key={label} className="my-1 border-t pt-2">
                <summary className="cursor-pointer py-1.5 text-muted-foreground">
                  {label} · {rows.length}
                </summary>
                {list(rows)}
              </details>
            ) : null,
          )}
        </>
      )}
      {!!outputs?.length && (
        <p className="my-3 text-2xs leading-relaxed text-muted-foreground">{gt`Deleting the conversation hides its results. Research files on the server and copies on this device are retained.`}</p>
      )}
      {books > 0 && (
        <div className="mt-auto border-t pt-3">
          <Button
            size="sm"
            variant="ghost"
            className="w-full justify-start"
            onClick={() => selectItem(threadRef, scope, { kind: "papers" })}
          >
            <Library />
            {project ? gt`Project bookshelf` : gt`Bookshelf`} · {books}
          </Button>
        </div>
      )}
    </div>
  );
}
