import { scopedThreadKey } from "@t3tools/client-runtime/environment";
import type { ScopedThreadRef } from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { create } from "zustand";
import { sha256, type Origin, type Receipt } from "./contract";

export const formats = {
  papers: ["pdf", "md", "markdown", "txt"],
  models: ["step", "stp", "iges", "igs", "brep", "stl"],
  results: ["json", "csv", "tsv"],
};
export type Kind = keyof typeof formats;
export const kinds = Object.keys(formats) as Kind[];
export const fileLimit = (kind: Kind) =>
  (kind === "papers" ? 64 : kind === "models" ? 32 : 8) * 1024 ** 2;
export const extension = (name: string) => name.split(".").at(-1)?.toLowerCase() ?? "";
export const kindFor = (name: string) => kinds.find((k) => formats[k].includes(extension(name)));
export const scopeFor = (ref: ScopedThreadRef, project?: string) =>
  JSON.stringify([ref.environmentId, project ?? null, project ? null : ref.threadId]);
export const editionId = (scope: string, thread: string, r: Receipt) =>
  JSON.stringify([scope, thread, r.name, r.version, r.sha256]);
export const legacyId = (scope: string, name: string, digest: string) =>
  scope + digest + "." + extension(name);
export type CopyState = "saved" | "removed" | "unsupported";
export interface Reading {
  page: number;
  bookmarks: number[];
  openedAt?: number;
}
export interface Item extends Reading {
  id: string;
  scope: string;
  kind: Kind;
  name: string;
  title: string;
  cover?: string;
  size: number;
  pages: number;
  saved: number;
  sha256?: string;
  origin?: Origin;
  addedFrom?: string;
}
export const hasOpened = (item: Item) =>
  !!item.openedAt || item.page > 1 || item.bookmarks.length > 0;
interface Selection {
  kind: Kind | "outputs";
  id?: string;
  backToOutputs?: boolean;
}
export const useResearchView = create<Record<string, Selection>>(() => ({}));
export function selectItem(ref: ScopedThreadRef, scope: string, selection: Selection) {
  useResearchView.setState({ [JSON.stringify([scopedThreadKey(ref), scope])]: selection });
}
export function useSelection(ref: ScopedThreadRef, scope: string) {
  const key = JSON.stringify([scopedThreadKey(ref), scope]);
  return useResearchView((s) => s[key]);
}

function connect() {
  return new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open("athena.research", 2);
    request.onupgradeneeded = (e) => {
      const db = request.result;
      if (e.oldVersion < 1) {
        db.createObjectStore("items", { keyPath: "id" }).createIndex("scope", "scope");
        db.createObjectStore("files");
      }
      db.createObjectStore("copies");
    };
    request.onsuccess = () => {
      request.result.onversionchange = () => request.result.close();
      resolve(request.result);
    };
    request.onerror = () => reject(request.error);
  });
}
async function transaction<T>(
  write: boolean,
  work: (
    items: IDBObjectStore,
    files: IDBObjectStore,
    done: (value: T) => void,
    copies: IDBObjectStore,
  ) => void,
) {
  const db = await connect();
  try {
    return await new Promise<T>((resolve, reject) => {
      const tx = db.transaction(["items", "files", "copies"], write ? "readwrite" : "readonly");
      let result: T;
      tx.oncomplete = () => resolve(result);
      tx.onabort = () => reject(tx.error ?? new Error("Storage unavailable"));
      work(
        tx.objectStore("items"),
        tx.objectStore("files"),
        (value) => {
          result = value;
        },
        tx.objectStore("copies"),
      );
    });
  } finally {
    db.close();
  }
}
export function listItems(scope: string) {
  return transaction<Item[]>(false, (items, _, done) => {
    const req = items.index("scope").getAll(scope);
    req.onsuccess = () => done((req.result as Item[]).sort((a, b) => b.saved - a.saved));
  });
}
export function loadFile(id: string) {
  return transaction<Blob | undefined>(false, (_, files, done) => {
    const req = files.get(id);
    req.onsuccess = () => done(req.result);
  });
}
export function savedCopies(ids: string[]) {
  return transaction<Map<string, CopyState>>(false, (_, __, done, copies) => {
    const states = new Map<string, CopyState>();
    for (const id of ids) {
      const req = copies.get(id);
      req.onsuccess = () => {
        if (req.result) states.set(id, req.result);
      };
    }
    done(states);
  });
}
export function unsupported(id: string) {
  return transaction<void>(true, (_, __, done, copies) => {
    const read = copies.get(id);
    read.onsuccess = () => {
      if (!read.result) copies.put("unsupported", id);
      done();
    };
  });
}

export const changes = new EventTarget();
export class UnsupportedFile extends Schema.TaggedError<
  UnsupportedFile,
  { readonly brand: unique symbol }
>()("UnsupportedFile", {
  reason: Schema.String,
}) {}
export class RemovedCopy extends Schema.TaggedError<
  RemovedCopy,
  { readonly brand: unique symbol }
>()("RemovedCopy", {}) {}
type SaveOptions = {
  origin?: Origin;
  auto?: boolean;
  legacy?: boolean;
  reading?: Reading;
  addedFrom?: string;
};
export async function putFile(scope: string, file: File, options: SaveOptions = {}) {
  const name = file.name.split(/[\\/]/).at(-1) ?? file.name;
  const kind = kindFor(name);
  if (!kind || file.size === 0 || file.size > fileLimit(kind))
    throw new UnsupportedFile({ reason: "size" });
  const bytes = await file.arrayBuffer();
  const digest = await sha256(bytes);
  const origin = options.origin;
  if (
    origin &&
    (origin.receipt.sha256 !== digest ||
      origin.receipt.name !== name ||
      origin.receipt.size !== file.size)
  )
    throw new Error("Changed output");
  const oldId = legacyId(scope, name, digest);
  const id = origin
    ? editionId(scope, origin.thread, origin.receipt)
    : JSON.stringify([scope, "local", name, digest]);
  let metadata: { pages: number; cover?: string; title?: string };
  try {
    metadata =
      kind === "papers" ? await (await import("./paper")).inspectPaper(bytes, name) : { pages: 1 };
    if (kind === "results")
      (await import("./experiment")).parseExperiment(
        name,
        new TextDecoder("utf-8", { fatal: true }).decode(bytes),
        origin,
      );
  } catch (e) {
    if (e instanceof DOMException) throw e;
    throw new UnsupportedFile({ reason: "format" });
  }
  const item: Item = {
    id,
    scope,
    name,
    kind,
    sha256: digest,
    title: name.replace(/\.[^.]+$/, "").replaceAll("_", " "),
    page: 1,
    bookmarks: [],
    size: file.size,
    saved: Date.now(),
    ...metadata,
    ...(origin ? { origin } : {}),
    ...(options.addedFrom ? { addedFrom: options.addedFrom } : {}),
  };
  const pageInRange = (page: number) =>
    Number.isSafeInteger(page) && page >= 1 && page <= item.pages;
  if (options.reading) {
    if (!pageInRange(options.reading.page) || !options.reading.bookmarks.every(pageInRange))
      throw new UnsupportedFile({ reason: "page" });
    Object.assign(item, options.reading);
  }
  const saved = await transaction<Item | undefined>(true, (items, files, done, copies) => {
    const seen = copies.get(id);
    seen.onsuccess = () => {
      // A delete in another tab wins over an earlier background download.
      if (options.auto && seen.result === "removed") {
        done(undefined);
        return;
      }
      const req = items.get(id);
      req.onsuccess = () => {
        const existing = req.result as Item | undefined;
        if (origin) copies.put("saved", id);
        if (existing) {
          const current = {
            ...existing,
            sha256: digest,
            ...(origin ? { origin } : {}),
            ...(options.reading
              ? {
                  bookmarks: [
                    ...new Set([...existing.bookmarks, ...options.reading.bookmarks]),
                  ].sort((a, b) => a - b),
                  ...((options.reading.openedAt ?? 0) >= (existing.openedAt ?? 0)
                    ? {
                        page: options.reading.page,
                        ...(options.reading.openedAt ? { openedAt: options.reading.openedAt } : {}),
                      }
                    : {}),
                }
              : {}),
          };
          items.put(current);
          done(current);
          return;
        }
        const write = () => {
          items.add(item);
          files.add(new Blob([bytes], { type: file.type }), id);
          done(item);
        };
        if (origin && !options.legacy) {
          write();
          return;
        }
        const prior = items.get(oldId);
        prior.onsuccess = () => {
          const previous = prior.result as Item | undefined;
          if (
            previous &&
            !previous.origin &&
            previous.name === name &&
            (!origin || !previous.sha256)
          ) {
            if (!options.reading) item.page = previous.page;
            item.bookmarks = [...new Set([...previous.bookmarks, ...item.bookmarks])];
            item.saved = previous.saved;
            if (previous.openedAt && !item.openedAt) item.openedAt = previous.openedAt;
            if (!origin && previous.addedFrom && !item.addedFrom)
              item.addedFrom = previous.addedFrom;
            files.delete(oldId);
            items.delete(oldId);
          }
          write();
        };
      };
    };
  });
  if (!saved) throw new RemovedCopy();
  changes.dispatchEvent(new Event(scope));
  return saved;
}

export async function editItem(item: Item, update: ((current: Item) => Item) | null) {
  await transaction<void>(true, (items, files, done, copies) => {
    const req = items.get(item.id);
    req.onsuccess = () => {
      if (req.result) {
        if (update) items.put(update(req.result));
        else {
          items.delete(item.id);
          files.delete(item.id);
          if (item.origin) copies.put("removed", item.id);
        }
      }
      done();
    };
  });
  changes.dispatchEvent(new Event(item.scope));
}
