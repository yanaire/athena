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
  let document, rendering, current = 1, busy = false, closed = false;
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
  container.replaceChildren(status, canvas, previous, next);
  function failed() { status.textContent = 'PDF preview unavailable. Save this edition to open the original file.'; }
  async function draw(number) {
    if (closed || busy || number < 1 || number > document.numPages) return;
    busy = previous.disabled = next.disabled = true;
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
    rendering?.cancel();
    void loading.destroy().catch(() => {});
  };
}
