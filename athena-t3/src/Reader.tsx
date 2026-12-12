import { TextLayer } from "pdfjs-dist";
import "../files/pdfViewer.css";
import { pdfFindMatchRuns } from "../files/pdfLayout";
import type { Excerpt } from "./Source";
import { PaperSearch } from "./PaperSearch";
import { TextPage } from "./TextPage";
import { observeResize } from "~/lib/observeResize";
import { useEffect, useRef, useState } from "react";
import {
  Bookmark,
  BookOpen,
  ChevronLeft,
  ChevronRight,
  File,
  Minus,
  Plus,
  Search,
  Text as TextIcon,
} from "lucide-react";
import { useGT } from "gt-react";
import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import { editItem, extension, type Item } from "./library";
import { openPdf } from "../files/pdfDocument";
import { paginate, type Paper } from "./paper";

// Keep text editions inert. Only canonical links constructed by the native
// literature reader can navigate to a bibliographic record.
function plainText(text: string) {
  return text.replace(/\\([\\[\]<>`*_~&|])/g, "$1");
}

function SourceLine({ line }: { line: string }) {
  const parts = line.split(
    /<(https:\/\/(?:doi\.org|pubmed\.ncbi\.nlm\.nih\.gov|pmc\.ncbi\.nlm\.nih\.gov)\/[^<>\s]+)>/g,
  );
  return (
    <>
      {parts.map((part, i) =>
        i % 2 ? (
          <a
            key={part}
            className="underline underline-offset-2"
            href={part}
            target="_blank"
            rel="noopener noreferrer"
          >
            {part}
          </a>
        ) : (
          plainText(part)
        ),
      )}
    </>
  );
}

function Page({ paper, number, query }: { paper: Paper; number: number; query: string }) {
  const text = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const [error, setError] = useState(false);
  const gt = useGT();
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Paint only visible pages at the size of the reading pane.
  useEffect(() => {
    const el = canvas.current;
    const node = text.current;
    if (!el || !node || Array.isArray(paper)) return;
    let disposed = false;
    let cancel: (() => void) | undefined;
    let last = 0;
    const stopObserving = observeResize(el, () => {
      const width = Math.ceil(el.clientWidth * Math.min(2.5, window.devicePixelRatio + 0.4));
      if (width === 0 || width === last) return;
      last = width;
      cancel?.();
      void paper
        .getPage(number)
        .then((page) => {
          if (disposed || width !== last) return;
          const view = page.getViewport({ scale: 1 });
          const scale = Math.min(width / view.width, 4200 / Math.max(view.width, view.height));
          const viewport = page.getViewport({ scale });
          el.width = viewport.width;
          el.height = viewport.height;
          const render = page.render({ canvas: el, viewport });
          const visible = page.getViewport({ scale: el.clientWidth / view.width });
          node.replaceChildren();
          node.style.setProperty("--total-scale-factor", String(visible.scale));
          const layer = new TextLayer({
            container: node,
            textContentSource: page.streamTextContent(),
            viewport: visible,
          });
          cancel = () => {
            render.cancel();
            layer.cancel();
          };
          return Promise.all([render.promise, layer.render().catch(() => undefined)]);
        })
        .catch((e: unknown) => {
          if (!disposed && !(e instanceof Error && e.name === "RenderingCancelledException"))
            setError(true);
        });
    });

    return () => {
      disposed = true;
      stopObserving();
      cancel?.();
    };
  }, [paper, number]);
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Search spans produced asynchronously by PDF.js, including after a zoom.
  useEffect(() => {
    const node = text.current;
    if (!node) return;
    const mark = () => {
      const elements = Array.from(node.querySelectorAll('span[role="presentation"],br'));
      const matches = pdfFindMatchRuns(
        elements.map((e) => (e.tagName === "BR" ? "\n" : (e.textContent ?? ""))),
        query,
      );
      elements.forEach((e, i) => e.classList.toggle("pdf-find-match", !!matches[i]));
    };
    mark();
    const observer = new MutationObserver(mark);
    observer.observe(node, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, [query]);
  if (error) return <p role="alert">{gt`Could not display page.`}</p>;
  return (
    <div
      data-athena-page={number}
      className="relative min-w-0 flex-1 overflow-hidden rounded-xs bg-white text-black shadow-lg ring-1 ring-black/10"
    >
      {Array.isArray(paper) ? (
        <article className="min-h-full space-y-3 p-6 font-serif leading-relaxed break-words whitespace-pre-wrap select-text">
          {Array.from(paper[number - 1]!.matchAll(/[^\n]+/g), ({ 0: line, index }) =>
            /^#{1,6}\s/.test(line) ? (
              <h3 key={index} className="text-xl leading-snug font-semibold">
                {plainText(line.replace(/^#+\s+/, ""))}
              </h3>
            ) : (
              line && (
                <p key={index}>
                  <SourceLine line={line} />
                </p>
              )
            ),
          )}
          <div className="pt-5 text-center text-xs text-black/55">{number}</div>
        </article>
      ) : (
        <>
          <canvas
            className="block h-auto w-full"
            ref={canvas}
            aria-label={gt`Page` + " " + number}
          />
          <div ref={text} data-pdf-text-layer="" />
        </>
      )}
      <span
        aria-hidden
        className="pointer-events-none absolute inset-y-0 left-0 w-3 bg-linear-to-r from-black/6 to-transparent"
      />
    </div>
  );
}

export default function Reader({
  item,
  blob,
  onError,
  select,
}: {
  item: Item;
  blob: Blob;
  onError: () => void;
  select: (excerpt: Excerpt | undefined) => void;
}) {
  const gt = useGT();
  const [paper, setPaper] = useState<Paper>();
  const [textMode, showText] = useState(false);
  const [two, setSpread] = useState(false);
  const [wide, setWide] = useState(false);
  const spread = two && wide && !textMode;
  const [query, change] = useState("");
  const [searching, search] = useState(false);
  const [zoom, setZoom] = useState(1);
  const [failed, setFailed] = useState(false);
  const scroller = useRef<HTMLDivElement>(null);
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Own this reader's worker task; releasing the view must not close another book.
  useEffect(() => {
    let disposed = false;
    let task: ReturnType<typeof openPdf> | undefined;
    void (async () => {
      const bytes = await blob.arrayBuffer();
      if (disposed) return;
      if (extension(item.name) !== "pdf") {
        setPaper(paginate(new TextDecoder().decode(bytes)));
        return;
      }
      task = openPdf(bytes);
      const doc = await task.promise;
      if (!disposed) setPaper(doc);
    })().catch(() => {
      if (!disposed) setFailed(true);
    });
    return () => {
      disposed = true;
      void task?.destroy();
    };
  }, [blob, item.name]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Require room for both full pages in the actual pane, including after a split resize.
  useEffect(() => {
    const root = scroller.current;
    if (!root || !paper) return;
    return observeResize(root, () => setWide(root.clientWidth >= 740));
  }, [paper]);
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Record the first successful document load, independently of page changes and background shelf imports.
  useEffect(() => {
    if (paper && !item.openedAt)
      void editItem(item, (current) => ({
        ...current,
        openedAt: current.openedAt ?? Date.now(),
      })).catch(onError);
  }, [item, paper, onError]);
  function capture() {
    const s = window.getSelection();
    const anchor = s?.anchorNode?.parentElement?.closest<HTMLElement>("[data-athena-page]");
    const endpoint = s?.focusNode?.parentElement?.closest("[data-athena-page]");
    if (!s || !anchor || anchor !== endpoint || !scroller.current?.contains(anchor)) return;
    const text = s.toString().trim();
    select(
      text
        ? {
            page: Number(anchor.dataset.athenaPage),
            text: Array.from(text).slice(0, 4000).join(""),
          }
        : undefined,
    );
  }
  const page = item.page;
  const step = spread ? 2 : 1;
  function go(n: number) {
    const next = Math.min(item.pages, Math.max(1, n));
    scroller.current?.scrollTo(0, 0);
    select(undefined);
    void editItem(item, (current) => ({ ...current, page: next })).catch(onError);
  }
  const marked = item.bookmarks.includes(page);
  const bookmark = () =>
    void editItem(item, (current) => ({
      ...current,
      bookmarks: current.bookmarks.includes(page)
        ? current.bookmarks.filter((p) => p !== page)
        : [...current.bookmarks, page].sort((a, b) => a - b),
    })).catch(onError);
  if (failed) return <p role="alert">{gt`Cannot load paper.`}</p>;
  if (!paper)
    return (
      <div className="m-auto">
        <Spinner size="lg" />
      </div>
    );
  return (
    <div
      className="flex min-h-0 flex-1 flex-col"
      onKeyDown={(e) => {
        if (e.target instanceof HTMLInputElement || e.altKey || e.ctrlKey || e.metaKey) return;
        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
          e.preventDefault();
          e.stopPropagation();
          go(page + (e.key === "ArrowLeft" ? -step : step));
        }
      }}
    >
      <div className="flex flex-wrap items-center justify-center gap-1 border-b border-border/60 px-2 py-1.5 text-xs">
        <Button
          variant="ghost"
          size="icon-xs"
          aria-label={gt`Zoom out`}
          disabled={zoom <= 0.75}
          onClick={() => setZoom(zoom - 0.25)}
        >
          <Minus />
        </Button>
        <Button
          variant="ghost"
          size="compact"
          aria-label={gt`Fit width`}
          onClick={() => setZoom(1)}
        >
          {zoom === 1 && !textMode ? gt`Fit width` : zoom * 100 + "%"}
        </Button>
        <Button
          variant="ghost"
          size="icon-xs"
          aria-label={gt`Zoom in`}
          disabled={zoom >= 3}
          onClick={() => setZoom(zoom + 0.25)}
        >
          <Plus />
        </Button>
        <span className="mx-1 h-4 border-l" />
        {!Array.isArray(paper) && (
          <Button
            size="icon-sm"
            aria-pressed={textMode}
            variant={textMode ? "secondary" : "ghost"}
            aria-label={gt`Text view`}
            title={gt`Text view`}
            onClick={() => {
              showText(!textMode);
              setZoom(1);
              select(undefined);
              scroller.current?.scrollTo(0, 0);
            }}
          >
            <TextIcon />
          </Button>
        )}
        <Button
          variant={spread ? "secondary" : "ghost"}
          size="compact"
          aria-pressed={spread}
          disabled={item.pages < 2 || !wide || textMode}
          title={!wide ? gt`Expand the reader to see two pages.` : undefined}
          onClick={() => setSpread(!spread)}
        >
          {spread ? <File /> : <BookOpen />}
          {spread ? gt`Single` : gt`Spread`}
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={gt`Bookmark`}
          aria-pressed={marked}
          onClick={bookmark}
        >
          <Bookmark className={marked ? "fill-warning text-warning-foreground" : ""} />
        </Button>
        <Button
          size="icon-sm"
          variant="ghost"
          aria-pressed={searching}
          aria-label={gt`Find in paper`}
          onClick={() => {
            search(!searching);
            change("");
          }}
        >
          <Search />
        </Button>
      </div>
      {searching && (
        <PaperSearch
          paper={paper}
          query={query}
          page={page}
          go={go}
          change={change}
          close={() => {
            search(false);
            change("");
          }}
        />
      )}
      {item.bookmarks.length > 0 && (
        <div className="flex shrink-0 items-center gap-1 overflow-x-auto px-3 py-1 text-xs text-muted-foreground">
          <Bookmark className="size-3.5 shrink-0" />
          {item.bookmarks.map((p) => (
            <Button
              key={p}
              size="micro"
              variant={p === page ? "secondary" : "ghost"}
              onClick={() => go(p)}
            >
              {p}
            </Button>
          ))}
        </div>
      )}
      <div
        ref={scroller}
        onPointerUp={capture}
        onKeyUp={capture}
        tabIndex={0}
        role="region"
        aria-label={item.title}
        className="min-h-0 flex-1 overflow-auto scrollbar-gutter-both bg-muted p-4 outline-none focus-visible:ring-1 focus-visible:ring-inset dark:bg-black/30"
      >
        <div
          className="mx-auto flex min-h-max items-start justify-center gap-px"
          style={
            textMode
              ? { maxWidth: "45rem", fontSize: zoom * 17 + "px" }
              : { width: zoom * 100 + "%", fontSize: zoom * 15 + "px" }
          }
        >
          {textMode && !Array.isArray(paper) ? (
            <TextPage query={query} key={page} paper={paper} number={page} />
          ) : (
            <Page query={query} key={page} paper={paper} number={page} />
          )}
          {spread &&
            (page < item.pages ? (
              <Page query={query} key={page + 1} paper={paper} number={page + 1} />
            ) : (
              <div className="flex-1" />
            ))}
        </div>
      </div>
      <div className="flex items-center gap-2 border-t border-border/60 px-3 py-2 text-xs tabular-nums">
        <Button
          size="icon-sm"
          variant="ghost"
          disabled={page === 1}
          aria-label={gt`Previous page`}
          onClick={() => go(page - step)}
        >
          <ChevronLeft />
        </Button>
        <input
          type="range"
          className="min-w-0 flex-1 cursor-pointer accent-foreground"
          aria-label={gt`Page`}
          min={1}
          max={item.pages}
          value={page}
          onChange={(e) => go(Number(e.target.value))}
        />
        <span>
          {page}
          {spread && page < item.pages ? "–" + (page + 1) : ""} / {item.pages}
        </span>
        <Button
          size="icon-sm"
          variant="ghost"
          disabled={page + step > item.pages}
          aria-label={gt`Next page`}
          onClick={() => go(page + step)}
        >
          <ChevronRight />
        </Button>
      </div>
    </div>
  );
}
