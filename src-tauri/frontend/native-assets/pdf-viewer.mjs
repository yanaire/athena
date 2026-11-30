// Only the selected, digest-checked edition is passed to PDF.js. The canvas UI
// has no annotation layer, document actions, network URL, or executable content.
import { getDocument, GlobalWorkerOptions } from './pdfjs/pdf.min.mjs';

GlobalWorkerOptions.workerSrc = new URL('./pdfjs/pdf.worker.min.mjs', import.meta.url).href;

export function mountPdf(container, bytes) {
  const loading = getDocument({
    data: bytes, isEvalSupported: false, useWasm: false, useSystemFonts: true,
    useWorkerFetch: false, disableFontFace: true, maxImageSize: 4000000,
    isOffscreenCanvasSupported: false, isImageDecoderSupported: false,
  });
  let document, rendering, textJob, current = 1, busy = false, closed = false;
  const status = container.ownerDocument.createElement('p');
  status.setAttribute('role', 'status');
  const canvas = container.ownerDocument.createElement('canvas');
  canvas.style.maxWidth = '100%';
  canvas.style.height = 'auto';
  canvas.setAttribute('aria-label', 'Rendered manuscript page');
  const button = (label, delta) => {
    const node = container.ownerDocument.createElement('button');
    node.type = 'button';
    node.textContent = label;
    node.disabled = true;
    node.addEventListener('click', () => void draw(current + delta));
    return node;
  };
  const previous = button('Previous PDF page', -1), next = button('Next PDF page', 1);
  const readText = container.ownerDocument.createElement('button');
  readText.type = 'button';
  readText.disabled = true;
  const pageText = container.ownerDocument.createElement('section');
  const textStatus = container.ownerDocument.createElement('p');
  textStatus.setAttribute('role', 'status');
  const transcript = container.ownerDocument.createElement('pre');
  pageText.append(textStatus, transcript);
  function hideText() {
    const old = textJob;
    textJob = undefined;
    if (old?.reader) void old.reader.cancel().catch(() => {});
    pageText.hidden = true;
    textStatus.textContent = transcript.textContent = '';
    readText.textContent = 'Read page text';
    readText.setAttribute('aria-expanded', 'false');
  }
  hideText();
  readText.addEventListener('click', async () => {
    if (closed || busy || readText.disabled) return;
    if (textJob) { hideText(); return; }
    const job = { page: current };
    textJob = job;
    readText.textContent = 'Hide page text';
    readText.setAttribute('aria-expanded', 'true');
    pageText.setAttribute('aria-label', 'Embedded text for PDF page ' + job.page);
    pageText.hidden = false;
    textStatus.textContent = 'Reading PDF page ' + job.page + '…';
    try {
      const page = await document.getPage(job.page);
      if (textJob !== job) return;
      const reader = page.streamTextContent().getReader();
      job.reader = reader;
      let text = '', items = 0, truncated = false;
      while (!truncated) {
        const chunk = await reader.read();
        if (textJob !== job) return;
        if (chunk.done) break;
        for (const item of chunk.value.items) {
          if (++items > 10000) { truncated = true; break; }
          if (typeof item.str !== 'string') continue;
          const value = item.str + (item.hasEOL ? '\n' : '');
          const available = 32768 - text.length;
          text += value.slice(0, available);
          if (value.length > available) { truncated = true; break; }
        }
      }
      if (truncated) {
        // Keep the prefix valid if the limit fell inside a UTF-16 surrogate pair.
        text = text.replace(/[\uD800-\uDBFF]$/, '');
        void reader.cancel().catch(() => {});
      }
      transcript.textContent = text;
      textStatus.textContent = truncated ? 'Page ' + job.page + ' text (truncated).'
        : text.trim() ? 'Page ' + job.page + ' text' : 'This page has no embedded text.';
    } catch (_) {
      if (textJob === job) textStatus.textContent = 'Embedded text could not be read for this page.';
    } finally {
      job.reader?.releaseLock();
      job.reader = undefined;
    }
  });
  container.replaceChildren(status, readText, pageText, canvas, previous, next);
  function failed() { status.textContent = 'PDF preview unavailable. Save this edition to open the original file.'; }
  async function draw(number) {
    if (closed || busy || number < 1 || number > document.numPages) return;
    hideText();
    busy = previous.disabled = next.disabled = readText.disabled = true;
    try {
      const page = await document.getPage(number);
      if (closed) return;
      const unit = page.getViewport({ scale: 1 });
      if (!(unit.width > 0 && unit.height > 0)) throw new Error('Invalid PDF page size');
      const viewport = page.getViewport({ scale: Math.min(2, 1500 / unit.width, 1900 / unit.height) });
      canvas.width = Math.max(1, Math.ceil(viewport.width));
      canvas.height = Math.max(1, Math.ceil(viewport.height));
      rendering = page.render({ canvasContext: canvas.getContext('2d'), viewport, canvas });
      await rendering.promise;
      if (closed) return;
      current = number;
      readText.disabled = false;
      status.textContent = 'PDF page ' + current + ' of ' + document.numPages;
      page.cleanup();
    } catch (_) {
      if (!closed) failed();
    } finally {
      busy = false;
      previous.disabled = closed || current <= 1;
      next.disabled = closed || current >= document.numPages;
    }
  }
  status.textContent = 'Rendering verified PDF…';
  loading.promise.then(pdf => {
    if (closed) return;
    document = pdf;
    return draw(1);
  }).catch(() => { if (!closed) failed(); });
  return () => {
    closed = true;
    hideText();
    rendering?.cancel();
    void loading.destroy().catch(() => {});
  };
}
