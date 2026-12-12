import { downloadBlob, sha256 } from "./contract";
import {
  fileLimit,
  kindFor,
  loadFile,
  putFile,
  UnsupportedFile,
  type Item,
  type Reading,
} from "./library";

// ATHBOOK1 + little-endian JSON length + JSON + unchanged document bytes.
// There is deliberately no thread identity or verification authority in a personal copy.
const tag = "ATHBOOK1";
const max = 256 * 1024;
export async function bookBlob(item: Item, blob: Blob) {
  const digest = await sha256(await blob.arrayBuffer());
  if (item.kind !== "papers" || (item.sha256 && item.sha256 !== digest))
    throw new UnsupportedFile({ reason: "book" });
  const header = new TextEncoder().encode(
    JSON.stringify({
      name: item.name,
      sha256: digest,
      page: item.page,
      bookmarks: item.bookmarks,
      openedAt: item.openedAt ?? null,
    }),
  );
  if (header.length > max) throw new UnsupportedFile({ reason: "metadata" });
  const size = new ArrayBuffer(4);
  new DataView(size).setUint32(0, header.length, true);
  return new Blob([tag, size, header, blob], { type: "application/octet-stream" });
}
export async function exportBook(item: Item, blob: Blob) {
  downloadBlob(await bookBlob(item, blob), item.name + ".athenabook");
}
export async function importBook(scope: string, archive: Blob) {
  if (archive.size <= 12 || archive.size > fileLimit("papers") + max + 12)
    throw new UnsupportedFile({ reason: "size" });
  const bytes = await archive.arrayBuffer();
  const view = new DataView(bytes);
  const length = view.getUint32(8, true);
  const utf8 = new TextDecoder("utf-8", { fatal: true });
  if (utf8.decode(bytes.slice(0, 8)) !== tag || length > max || length + 12 >= archive.size)
    throw new UnsupportedFile({ reason: "format" });
  const header: unknown = JSON.parse(utf8.decode(bytes.slice(12, length + 12)));
  if (!header || typeof header !== "object") throw new UnsupportedFile({ reason: "format" });
  const { name, sha256: digest, bookmarks, page, openedAt } = header as Record<string, unknown>;
  const data = bytes.slice(length + 12);
  if (
    typeof name !== "string" ||
    name.length > 512 ||
    /[\\/\p{Cc}]/u.test(name) ||
    kindFor(name) !== "papers" ||
    typeof page !== "number" ||
    !Number.isSafeInteger(page) ||
    page < 1 ||
    !Array.isArray(bookmarks) ||
    !bookmarks.every((p) => Number.isSafeInteger(p) && p >= 1) ||
    new Set(bookmarks).size !== bookmarks.length ||
    (openedAt !== null &&
      (typeof openedAt !== "number" || !Number.isSafeInteger(openedAt) || openedAt <= 0)) ||
    digest !== (await sha256(data))
  )
    throw new UnsupportedFile({ reason: "book" });
  const reading: Reading = {
    page,
    bookmarks,
    ...(typeof openedAt === "number" ? { openedAt } : {}),
  };
  return putFile(scope, new File([data], name), { reading });
}

// A sequence of individually portable books, without paths or compression.
// Reading a frame requires at most one book in memory.
const shelfTag = "ATHSHLF1";
const maxBooks = 4096;
const maxShelf = 4 * 1024 ** 3;
function word(n: number) {
  const bytes = new ArrayBuffer(4);
  new DataView(bytes).setUint32(0, n, true);
  return bytes;
}
export async function exportShelf(items: Item[]) {
  if (!items.length || items.length > maxBooks) throw new RangeError();
  const parts: BlobPart[] = [shelfTag, word(items.length)];
  let total = 12;
  for (const item of items) {
    const blob = await loadFile(item.id);
    if (!blob) throw new UnsupportedFile({ reason: "missing" });
    const member = await bookBlob(item, blob);
    total += member.size + 68;
    if (total > maxShelf) throw new RangeError();
    const checksum = await sha256(await member.arrayBuffer());
    parts.push(word(member.size), checksum, member);
  }
  downloadBlob(new Blob(parts, { type: "application/octet-stream" }), "athena.athenashelf");
}
export async function readShelf(archive: Blob) {
  const invalid = () => new UnsupportedFile({ reason: "shelf" });
  if (
    archive.size < 12 ||
    archive.size > maxShelf ||
    (await archive.slice(0, 8).text()) !== shelfTag
  )
    throw invalid();
  const number = async (start: number) =>
    new DataView(await archive.slice(start, start + 4).arrayBuffer()).getUint32(0, true);
  const count = await number(8);
  if (!count || count > maxBooks) throw invalid();
  const members: Blob[] = [];
  let start = 12;
  for (let i = 0; i < count; i++) {
    if (start + 68 > archive.size) throw invalid();
    const size = await number(start);
    const checksum = await archive.slice(start + 4, start + 68).text();
    start += 68;
    if (size <= 12 || size > fileLimit("papers") + max + 12 || start + size > archive.size)
      throw invalid();
    const member = archive.slice(start, start + size);
    if ((await sha256(await member.arrayBuffer())) !== checksum) throw invalid();
    members.push(member);
    start += size;
  }
  if (start !== archive.size) throw invalid();
  return members;
}
