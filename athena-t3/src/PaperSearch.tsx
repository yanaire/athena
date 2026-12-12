import { useGT } from "gt-react";
import { ChevronDown, ChevronUp, X } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { pdfFindIncludes, pdfPageText } from "../files/pdfLayout";
import type { Paper } from "./paper";

export function PaperSearch({
  paper,
  query,
  change,
  page,
  go,
  close,
}: {
  paper: Paper;
  query: string;
  change: (v: string) => void;
  page: number;
  go: (page: number) => void;
  close: () => void;
}) {
  const gt = useGT();
  const [result, set] = useState<{ query: string; hits: number[]; failed: boolean }>();
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Read one PDF page at a time and stop using the worker on close, query change or book switch.
  useEffect(() => {
    const text = query.trim();
    if (!text) return;
    let live = true;
    async function find() {
      const hits: number[] = [];
      const pages = Array.isArray(paper) ? paper.length : paper.numPages;
      for (let i = 1; i <= pages; i++) {
        if (!live) return;
        const contents = Array.isArray(paper)
          ? paper[i - 1]!
          : pdfPageText((await (await paper.getPage(i)).getTextContent()).items);
        if (pdfFindIncludes(contents, text)) hits.push(i);
      }
      if (live) set({ query, hits, failed: false });
    }
    const timer = window.setTimeout(
      () =>
        void find().catch(() => {
          if (live) set({ query, hits: [], failed: true });
        }),
      180,
    );
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [query, paper]);
  const ready = result?.query === query;
  const hits = ready ? result.hits : [];
  const move = (forward: boolean) => {
    const next = forward
      ? (hits.find((n) => n > page) ?? hits[0])
      : (hits.findLast((n) => n < page) ?? hits.at(-1));
    if (next !== undefined) go(next);
  };
  return (
    <div className="flex items-center gap-1 border-b px-2 py-1.5 text-xs">
      <Input
        type="search"
        size="compact"
        placeholder={gt`Find in paper`}
        aria-label={gt`Find in paper`}
        value={query}
        maxLength={160}
        onChange={(e) => change(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            close();
          }
          if (e.key === "Enter") {
            e.preventDefault();
            move(!e.shiftKey);
          }
        }}
      />
      <span role="status" className="shrink-0 text-muted-foreground">
        {!query.trim()
          ? ""
          : !ready
            ? "…"
            : result.failed
              ? gt`Search failed`
              : !hits.length
                ? gt`No matches.`
                : hits.indexOf(page) + 1 + " / " + hits.length}
      </span>
      <Button
        size="icon-xs"
        variant="ghost"
        disabled={!hits.length}
        aria-label={gt`Previous match`}
        onClick={() => move(false)}
      >
        <ChevronUp />
      </Button>
      <Button
        size="icon-xs"
        variant="ghost"
        disabled={!hits.length}
        aria-label={gt`Next match`}
        onClick={() => move(true)}
      >
        <ChevronDown />
      </Button>
      <Button size="icon-xs" variant="ghost" aria-label={gt`Close search`} onClick={close}>
        <X />
      </Button>
    </div>
  );
}
