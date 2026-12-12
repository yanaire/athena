import { useGT } from "gt-react";
import { useEffect, useState } from "react";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { pdfFindIncludes, pdfPageText } from "../files/pdfLayout";
import { Spinner } from "../ui/spinner";

// Text view reflows the accessible PDF text. Keep source page boundaries
// for bookmarks, citations, and returning to equations in the original.
export function TextPage({
  paper,
  number,
  query,
}: {
  paper: PDFDocumentProxy;
  number: number;
  query: string;
}) {
  const gt = useGT();
  const [content, setContent] = useState<string | null>();
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Get the current source page from the shared worker and ignore results from a closed book.
  useEffect(() => {
    let live = true;
    void paper
      .getPage(number)
      .then((page) => page.getTextContent())
      .then(({ items }) => {
        if (live) setContent(pdfPageText(items).trim() || null);
      })
      .catch(() => {
        if (live) setContent(null);
      });
    return () => {
      live = false;
    };
  }, [number, paper]);
  if (content === undefined) return <Spinner className="m-auto" />;
  if (!content)
    return (
      <p
        className="p-4 text-sm"
        role="status"
      >{gt`No text on this page. Use the original view for scans and figures.`}</p>
    );
  const occurrences = new Map<string, number>();
  const paragraphs = content
    .replace(/-\n(?=\p{Ll})/gu, "")
    .replace(/(\S{2,}[^.!?。:])\n(?=\p{Ll})/gu, "$1 ")
    .split(/\n+/g)
    .map((part) => {
      const count = occurrences.get(part) ?? 0;
      occurrences.set(part, count + 1);
      return { part, key: count + "-" + part };
    });
  return (
    <article
      data-athena-page={number}
      className="min-w-0 flex-1 space-y-3 rounded-md bg-background px-5 py-6 font-serif leading-relaxed break-words shadow-sm select-text @min-[640px]:p-10"
    >
      {paragraphs.map(({ part, key }) => (
        <p
          key={key}
          className={query && pdfFindIncludes(part, query) ? "bg-warning/30" : undefined}
        >
          {part}
        </p>
      ))}
    </article>
  );
}
