import { openPdf } from "../files/pdfDocument";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { extension } from "./library";

export function paginate(text: string) {
  const pages: string[] = [];
  const chars = Array.from(text.trim());
  if (chars.length === 0) throw new Error("empty");
  for (let start = 0; start < chars.length;) {
    let end = Math.min(start + 1550, chars.length);
    if (end < chars.length) {
      const paragraph = start + 900 + chars.slice(start + 900, end).lastIndexOf("\n");
      if (paragraph > start + 900) end = paragraph + 1;
      else {
        const word = start + 1250 + chars.slice(start + 1250, end).lastIndexOf(" ");
        if (word > start + 1250) end = word + 1;
      }
    }
    pages.push(chars.slice(start, end).join(""));
    start = end;
  }
  return pages;
}

export async function inspectPaper(bytes: ArrayBuffer, name: string) {
  if (extension(name) !== "pdf") {
    if (bytes.byteLength > 2 * 1024 ** 2) throw new Error("size");
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    const heading = text.match(/^#\s+(.+)$/m)?.[1]?.trim();
    return { pages: paginate(text).length, ...(heading ? { title: heading.slice(0, 240) } : {}) };
  }
  // PDF.js transfers its input to a worker. Preserve the original bytes for the shelf.
  const task = openPdf(bytes.slice(0));
  task.onPassword = () => {
    void task.destroy();
  };
  try {
    const doc = await task.promise;
    const page = await doc.getPage(1);
    const view = page.getViewport({ scale: 1 });
    const viewport = page.getViewport({ scale: Math.min(310 / view.width, 450 / view.height) });
    const canvas = document.createElement("canvas");
    canvas.width = viewport.width;
    canvas.height = viewport.height;
    await page.render({ canvas, viewport }).promise;
    const info = (await doc.getMetadata()).info as { Title?: unknown };
    const title = typeof info.Title === "string" ? info.Title.trim() : "";
    return {
      pages: doc.numPages,
      cover: canvas.toDataURL("image/jpeg", 0.86),
      ...(title && !/^untitled$/i.test(title) ? { title: title.slice(0, 240) } : {}),
    };
  } finally {
    await task.destroy();
  }
}

export type Paper = PDFDocumentProxy | string[];
