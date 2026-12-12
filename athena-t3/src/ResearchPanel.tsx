import "./research.css";
import { useMediaQuery } from "~/hooks/useMediaQuery";
import { useRightPanelStore } from "~/rightPanelStore";
import { exportShelf, importBook, readShelf } from "./book";
import { Source, type Excerpt } from "./Source";
import { downloadBlob } from "./contract";
import { APP_BASE_NAME } from "~/branding";
import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { useGT } from "gt-react";
import type { ScopedThreadRef } from "@t3tools/contracts";
import {
  ArrowLeft,
  BookOpen,
  Box,
  ChartNoAxesCombined,
  Download,
  Files,
  Library,
  Maximize2,
  Minimize2,
  Plus,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Spinner } from "../ui/spinner";
import { OutputsView } from "./OutputsView";
import {
  changes,
  editItem,
  extension,
  fileLimit,
  formats,
  kindFor,
  hasOpened,
  kinds,
  listItems,
  loadFile,
  putFile,
  scopeFor,
  selectItem,
  useSelection,
  type Item,
} from "./library";

const CadView = lazy(() => import("./CadView"));
const ExperimentView = lazy(() => import("./ExperimentView"));
const Reader = lazy(() => import("./Reader"));
const icons = { papers: Library, models: Box, results: ChartNoAxesCombined };
const loading = (
  <div className="m-auto">
    <Spinner size="lg" />
  </div>
);
const supported = kinds
  .flatMap((k) => formats[k].map((ext) => "." + ext))
  .concat(".athenabook", ".athenashelf")
  .join(",");

function Viewer({
  item,
  threadRef,
  project,
  afterDraft,
  back,
  onError,
  visible,
}: {
  item: Item;
  threadRef: ScopedThreadRef;
  project: boolean;
  afterDraft: () => void;
  back: () => void;
  onError: () => void;
  visible: boolean;
}) {
  const [blob, setBlob] = useState<Blob | null>();
  const [excerpt, select] = useState<Excerpt>();
  const [deleting, confirm] = useState(false);
  const gt = useGT();
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- This viewer only reads its own file, without reloading it on every page turn.
  useEffect(() => {
    let disposed = false;
    void loadFile(item.id)
      .then((file) => {
        if (!disposed) setBlob(file ?? null);
      })
      .catch(() => {
        if (!disposed) setBlob(null);
      });
    return () => {
      disposed = true;
    };
  }, [item.id]);
  return (
    <>
      <div className="flex items-center gap-2 border-b border-border/60 px-3 py-2">
        <Button variant="ghost" size="icon-sm" aria-label={gt`Back to library`} onClick={back}>
          <ArrowLeft />
        </Button>
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-sm font-medium">{item.title}</h2>
          <div className="truncate text-2xs text-muted-foreground">
            {item.name} · {Math.ceil(item.size / 1024).toLocaleString()} KB
          </div>
        </div>
        <Button
          size="icon-sm"
          variant="ghost-muted"
          disabled={!blob}
          aria-label={gt`Download original`}
          onClick={() => {
            if (blob) downloadBlob(blob, item.name);
          }}
        >
          <Download />
        </Button>
        <Button
          size="icon-sm"
          variant="ghost-destructive"
          aria-label={gt`Remove from library`}
          onClick={() => confirm(!deleting)}
        >
          <Trash2 />
        </Button>
      </div>
      {blob && (
        <Source
          item={item}
          threadRef={threadRef}
          blob={blob}
          excerpt={excerpt}
          project={project}
          afterDraft={afterDraft}
        />
      )}
      {deleting && (
        <div className="flex flex-wrap items-center gap-2 border-b p-3 text-xs" role="alert">
          <span className="mr-auto">
            {gt`Remove the copy on this device?`}{" "}
            {item.origin
              ? gt`The server original will remain in the conversation.`
              : gt`This also removes saved reading progress for this copy.`}
          </span>
          <Button size="compact" variant="ghost" onClick={() => confirm(false)}>
            {gt`Cancel`}
          </Button>
          <Button
            size="compact"
            variant="destructive"
            onClick={() => void editItem(item, null).then(back).catch(onError)}
          >
            {gt`Remove`}
          </Button>
        </div>
      )}
      <Suspense fallback={loading}>
        {blob === null ? (
          <p role="alert" className="p-4">
            {gt`File unavailable.`}
          </p>
        ) : !blob ? (
          loading
        ) : item.kind === "papers" ? (
          <Reader item={item} blob={blob} onError={onError} select={select} />
        ) : item.kind === "models" ? (
          visible ? (
            <CadView blob={blob} name={item.name} select={select} />
          ) : null
        ) : (
          <ExperimentView blob={blob} name={item.name} origin={item.origin} />
        )}
      </Suspense>
    </>
  );
}

function Cover({ item, open }: { item: Item; open: () => void }) {
  const gt = useGT();
  return (
    <button
      type="button"
      className="group flex min-w-0 cursor-pointer flex-col gap-2 text-left -outline-offset-2"
      onClick={open}
      aria-label={item.title}
    >
      <span
        data-athena-book=""
        className="relative flex aspect-[.738] w-full overflow-hidden rounded-r-md rounded-l-xs transition-transform motion-safe:group-hover:-translate-y-1"
      >
        {item.cover ? (
          <img
            className="h-full w-full bg-white object-contain object-top"
            src={item.cover}
            alt=""
          />
        ) : (
          <span className="flex w-full flex-col justify-between p-4">
            <BookOpen className="size-5" />
            <span className="line-clamp-4 font-serif text-sm break-words">{item.title}</span>
            <span className="text-2xs tracking-widest uppercase">{extension(item.name)}</span>
          </span>
        )}
        <span className="absolute inset-y-0 left-0 w-[8%] border-r border-black/10 bg-linear-to-r from-black/25 via-transparent to-black/10" />
        {item.bookmarks.length > 0 && (
          <span className="absolute top-0 right-3 h-6 w-3 bg-warning [clip-path:polygon(0_0,100%_0,100%_100%,50%_75%,0_100%)]" />
        )}
      </span>
      <span className="mt-1 line-clamp-2 w-full text-sm leading-snug font-medium break-words">
        {item.title}
      </span>
      <span className="max-w-full truncate text-2xs text-muted-foreground">
        {item.origin
          ? gt`Conversation copy` + " · v" + item.origin.receipt.version
          : gt`Local copy`}
      </span>
      {!hasOpened(item) ? (
        <span className="mt-auto text-2xs font-medium text-muted-foreground">{gt`Unread`}</span>
      ) : (
        <span className="mt-auto flex w-full items-center gap-2 text-2xs text-muted-foreground tabular-nums">
          <span>
            {item.page} / {item.pages} {gt`pp`}
          </span>
          <span className="h-1 flex-1 overflow-hidden rounded-full bg-muted">
            <span
              className="block h-full bg-success"
              style={{ width: (item.page / item.pages) * 100 + "%" }}
            />
          </span>
        </span>
      )}
    </button>
  );
}

function openDialog(node: HTMLDialogElement | null) {
  if (!node) return;
  node.showModal();
  return () => node.close();
}

export default function ResearchPanel({
  threadRef,
  projectId,
  visible,
}: {
  threadRef: ScopedThreadRef;
  projectId: string | undefined;
  visible: boolean;
}) {
  const gt = useGT();
  const titles = { papers: gt`Bookshelf`, models: "CAD", results: gt`Results` };
  const scope = scopeFor(threadRef, projectId);
  const selected = useSelection(threadRef, scope);
  const tab = selected?.kind ?? "outputs";
  const kind = tab === "outputs" ? "papers" : tab;
  const [items, setItems] = useState<Item[]>();
  const [query, search] = useState("");
  const [error, report] = useState("");
  const [busy, setBusy] = useState(false);
  const [expanded, expand] = useState(false);
  const mobile = useMediaQuery("(max-width: 700px)");
  const fullscreen = visible && (expanded || mobile);
  const afterDraft = () => {
    expand(false);
    if (mobile) useRightPanelStore.getState().close(threadRef);
  };
  const [drag, setDrag] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const storageFailure = gt`Check browser storage space and permissions.`;
  const onError = () => report(storageFailure);
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Refresh the indexed shelf on imports, progress writes, and returning to this tab.
  useEffect(() => {
    if (!visible) return;
    let generation = 0;
    function refresh() {
      const id = ++generation;
      void listItems(scope)
        .then((list) => {
          if (generation === id) setItems(list);
        })
        .catch(() => {
          if (generation === id) report(storageFailure);
        });
    }
    refresh();
    changes.addEventListener(scope, refresh);
    window.addEventListener("focus", refresh);
    return () => {
      generation++;
      changes.removeEventListener(scope, refresh);
      window.removeEventListener("focus", refresh);
    };
  }, [scope, visible, storageFailure]);

  function open(item: Item, backToOutputs = false) {
    selectItem(threadRef, scope, { kind: item.kind, id: item.id, backToOutputs });
  }
  async function add(files: File[]) {
    if (busy || !files.length) return;
    setBusy(true);
    report("");
    search("");
    let last: Item | undefined;
    const errors: string[] = [];
    for (const file of files) {
      try {
        if (extension(file.name) === "athenashelf") {
          for (const member of await readShelf(file)) last = await importBook(scope, member);
        } else {
          last =
            extension(file.name) === "athenabook"
              ? await importBook(scope, file)
              : await putFile(scope, file);
        }
      } catch (e) {
        const type = kindFor(file.name);
        const message =
          e instanceof DOMException
            ? storageFailure
            : type && file.size > fileLimit(type)
              ? gt`File too large`
              : type === "results"
                ? gt`Check numeric columns, headers and file format.`
                : gt`Unsupported or damaged file.`;
        errors.push(file.name + " · " + message);
      }
    }
    setBusy(false);
    report(errors.join("\n"));
    if (last) {
      if (files.length === 1 && extension(files[0]!.name) !== "athenashelf") open(last);
      else selectItem(threadRef, scope, { kind: last.kind });
    }
  }
  const item = items?.find((i) => i.id === selected?.id);
  const group = items?.filter((i) => i.kind === kind) ?? [];
  const shown = group.filter((i) =>
    (i.title + " " + i.name).toLowerCase().includes(query.toLowerCase().trim()),
  );
  async function saveShelf() {
    if (busy) return;
    report("");
    setBusy(true);
    try {
      await exportShelf(shown);
    } catch (e) {
      report(
        e instanceof RangeError ? gt`Use search to export fewer books at a time.` : storageFailure,
      );
    } finally {
      setBusy(false);
    }
  }
  const shelfLabel = gt`Export visible books with reading history`;
  const Icon = icons[kind];
  const addLabel = gt`Add files`;
  const content = (
    <section
      className="@container relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
      aria-label={APP_BASE_NAME}
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes("Files")) {
          e.preventDefault();
          e.stopPropagation();
          setDrag(true);
        }
      }}
      onDragLeave={(e) => {
        if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)))
          setDrag(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        e.stopPropagation();
        setDrag(false);
        void add(Array.from(e.dataTransfer.files));
      }}
    >
      {mobile && (
        <div className="flex shrink-0 items-center border-b border-border/60 p-1">
          <Button variant="ghost" size="sm" onClick={afterDraft}>
            <ArrowLeft />
            {gt`Back to chat`}
          </Button>
        </div>
      )}
      <div className="flex shrink-0 flex-wrap items-center gap-0.5 border-b border-border/60 px-2 py-2">
        <Button
          size="compact"
          variant={tab === "outputs" ? "secondary" : "ghost-muted"}
          aria-pressed={tab === "outputs"}
          onClick={() => {
            report("");
            selectItem(threadRef, scope, { kind: "outputs" });
          }}
        >
          <Files />
          {gt`This conversation`}
        </Button>
        {kinds.map((k) => {
          const Glyph = icons[k];
          return (
            <Button
              key={k}
              size="compact"
              variant={tab === k ? "secondary" : "ghost-muted"}
              aria-pressed={tab === k}
              onClick={() => {
                search("");
                report("");
                selectItem(threadRef, scope, { kind: k });
              }}
            >
              <Glyph />
              {titles[k]}
            </Button>
          );
        })}
        <div className="ml-auto flex items-center gap-1">
          {!mobile && (
            <Button
              size="icon-sm"
              variant="ghost-muted"
              aria-label={expanded ? gt`Exit full screen` : gt`Full screen`}
              onClick={() => expand(!expanded)}
            >
              {expanded ? <Minimize2 /> : <Maximize2 />}
            </Button>
          )}
          <input
            hidden
            ref={input}
            type="file"
            multiple
            accept={supported}
            onChange={(e) => {
              void add(Array.from(e.target.files ?? []));
              e.target.value = "";
            }}
          />
          <Button
            size="icon-sm"
            aria-label={addLabel}
            title={addLabel}
            disabled={busy}
            variant="outline"
            onClick={() => input.current?.click()}
          >
            {busy ? <Spinner /> : <Plus />}
          </Button>
        </div>
      </div>
      {error && (
        <div
          role="alert"
          className="flex max-h-36 items-start gap-2 overflow-auto border-b p-3 text-xs break-words whitespace-pre-line text-destructive-foreground"
        >
          <span className="min-w-0 flex-1">{error}</span>
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label={gt`Dismiss`}
            onClick={() => report("")}
          >
            <X />
          </Button>
        </div>
      )}
      {tab === "outputs" ? (
        <OutputsView
          items={items}
          threadRef={threadRef}
          scope={scope}
          open={(result) => open(result, true)}
          project={!!projectId}
          afterDraft={afterDraft}
        />
      ) : item ? (
        <Viewer
          key={item.id}
          item={item}
          afterDraft={afterDraft}
          threadRef={threadRef}
          project={!!projectId}
          back={() =>
            selectItem(threadRef, scope, { kind: selected?.backToOutputs ? "outputs" : kind })
          }
          onError={onError}
          visible={visible}
        />
      ) : !items && !error ? (
        loading
      ) : (
        <div className="flex min-h-0 flex-1 flex-col overflow-y-auto p-5 @min-[560px]:p-7">
          {group.length ? (
            <>
              <div className="mb-5 flex flex-wrap items-center justify-between gap-3">
                <div className="flex items-baseline gap-2">
                  <h2 className="text-lg font-semibold tracking-tight">{titles[kind]}</h2>
                  <span className="text-xs text-muted-foreground">{group.length}</span>
                  {kind === "papers" && shown.length > 0 && (
                    <Button
                      size="icon-sm"
                      variant="ghost-muted"
                      aria-label={shelfLabel}
                      title={shelfLabel}
                      disabled={busy}
                      onClick={() => void saveShelf()}
                    >
                      <Download />
                    </Button>
                  )}
                </div>
                <div className="w-40">
                  <Input
                    type="search"
                    size="compact"
                    placeholder={gt`Search library`}
                    aria-label={gt`Search library`}
                    value={query}
                    onChange={(e) => search(e.target.value)}
                  />
                </div>
              </div>
              {shown.length === 0 ? (
                <p className="text-sm text-muted-foreground">{gt`No matches.`}</p>
              ) : kind === "papers" ? (
                <div className="grid grid-cols-[repeat(auto-fill,minmax(min(124px,100%),1fr))] gap-x-5 gap-y-7 pb-5">
                  {shown.map((i) => (
                    <Cover key={i.id} item={i} open={() => open(i)} />
                  ))}
                </div>
              ) : (
                <div className="divide-y">
                  {shown.map((i) => (
                    <button
                      key={i.id}
                      type="button"
                      className="flex w-full cursor-pointer items-center gap-3 py-3 text-left hover:bg-accent/40"
                      onClick={() => open(i)}
                    >
                      <Icon className="size-5 shrink-0 text-muted-foreground" />
                      <span className="truncate text-sm">{i.name}</span>
                      <span className="ml-auto shrink-0 text-xs text-muted-foreground">
                        {Math.ceil(i.size / 1024)} KB
                      </span>
                    </button>
                  ))}
                </div>
              )}
            </>
          ) : (
            <div className="my-auto flex flex-col items-center gap-3 py-6 text-center">
              <Icon className="mb-1 size-9 text-muted-foreground" strokeWidth={1.35} />
              <h2 className="text-base font-semibold">
                {kind === "papers"
                  ? gt`Build your paper collection`
                  : kind === "models"
                    ? gt`Inspect a 3D model`
                    : gt`Compare experiment results`}
              </h2>
              <p className="max-w-72 text-xs leading-relaxed text-muted-foreground">
                {gt`Drop files here or use the research action on a file opened from chat.`}
              </p>
              <Button disabled={busy} size="sm" onClick={() => input.current?.click()}>
                <Upload />
                {addLabel}
              </Button>
              <p className="text-2xs text-muted-foreground">
                {formats[kind].join(" · ").toUpperCase()} · {fileLimit(kind) / 1024 ** 2} MB
              </p>
            </div>
          )}
        </div>
      )}
      {tab !== "outputs" && !item && (
        <footer className="border-t border-border/50 px-4 py-2 text-2xs text-muted-foreground">
          {projectId ? gt`Project library` : gt`This conversation`} ·{" "}
          {gt`Saved in this browser on this device.`}
        </footer>
      )}
      {drag && (
        <div className="pointer-events-none absolute inset-2 grid place-items-center rounded-lg border-2 border-dashed border-success bg-background/95 text-sm">
          {gt`Drop to add`}
        </div>
      )}
    </section>
  );
  if (!fullscreen) return content;
  return (
    <dialog
      aria-label={gt`Outputs`}
      onCancel={(event) => {
        event.preventDefault();
        afterDraft();
      }}
      ref={openDialog}
      className="m-auto flex h-dvh max-h-dvh w-screen max-w-screen flex-col bg-background p-0 text-foreground backdrop:bg-background"
    >
      {content}
    </dialog>
  );
}
