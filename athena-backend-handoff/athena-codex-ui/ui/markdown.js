/* Safe, dependency-free Markdown, code, table, math, and image renderer
 * for Athena assistant messages. Raw HTML is always escaped; only safe URL
 * schemes are accepted for links and images.
 */
(() => {
  'use strict';

  const esc = value => String(value ?? '').replace(/[&<>"']/g, ch => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
  }[ch]));

  const SAFE_LINK = /^(https?:\/\/|mailto:)/i;
  const SAFE_IMAGE = /^(https?:\/\/|data:image\/(png|jpeg|jpg|gif|webp|svg\+xml);base64,)/i;

  const MATH_SYMBOLS = {
    alpha: 'α', beta: 'β', gamma: 'γ', delta: 'δ', epsilon: 'ε', varepsilon: 'ε',
    zeta: 'ζ', eta: 'η', theta: 'θ', vartheta: 'ϑ', iota: 'ι', kappa: 'κ',
    lambda: 'λ', mu: 'μ', nu: 'ν', xi: 'ξ', pi: 'π', rho: 'ρ', sigma: 'σ',
    tau: 'τ', upsilon: 'υ', phi: 'φ', varphi: 'φ', chi: 'χ', psi: 'ψ', omega: 'ω',
    Gamma: 'Γ', Delta: 'Δ', Theta: 'Θ', Lambda: 'Λ', Xi: 'Ξ', Pi: 'Π',
    Sigma: 'Σ', Phi: 'Φ', Psi: 'Ψ', Omega: 'Ω',
    infty: '∞', pm: '±', mp: '∓', times: '×', div: '÷', cdot: '·',
    leq: '≤', le: '≤', geq: '≥', ge: '≥', neq: '≠', ne: '≠', approx: '≈',
    equiv: '≡', sim: '∼', propto: '∝', sum: '∑', prod: '∏', int: '∫',
    partial: '∂', nabla: '∇', sqrt: '√', to: '→', rightarrow: '→',
    leftarrow: '←', Rightarrow: '⇒', Leftarrow: '⇐', leftrightarrow: '↔',
    in: '∈', notin: '∉', subset: '⊂', subseteq: '⊆', cup: '∪', cap: '∩',
    forall: '∀', exists: '∃', degree: '°', circ: '∘', dots: '…', ldots: '…', cdots: '⋯'
  };

  function formatMath(expr) {
    let out = esc(String(expr || '').trim());
    // \frac{a}{b} -> styled fraction
    out = out.replace(/\\frac\{([^{}]+)\}\{([^{}]+)\}/g, '<span class="ac-md-frac"><span class="ac-md-num">$1</span><span class="ac-md-den">$2</span></span>');
    // \text{...} / \mathrm{...}
    out = out.replace(/\\(?:text|mathrm|mathbf)\{([^{}]+)\}/g, '<span class="ac-md-math-text">$1</span>');
    // Known Greek / math commands
    out = out.replace(/\\([a-zA-Z]+)/g, (match, name) => Object.hasOwn(MATH_SYMBOLS, name) ? MATH_SYMBOLS[name] : match);
    // Superscripts and subscripts: ^{...}, _{...}, ^x, _x
    out = out.replace(/\^\{([^{}]+)\}/g, '<sup>$1</sup>');
    out = out.replace(/_\{([^{}]+)\}/g, '<sub>$1</sub>');
    out = out.replace(/\^([a-zA-Z0-9+-])/g, '<sup>$1</sup>');
    out = out.replace(/_([a-zA-Z0-9+-])/g, '<sub>$1</sub>');
    // Clean remaining TeX spacing commands
    out = out.replace(/\\[,;:! ]/g, ' ');
    return out;
  }

  function formatInline(raw, { externalMedia = true } = {}) {
    const tokens = [];
    const stash = html => {
      const id = '\u0000' + tokens.length + '\u0000';
      tokens.push(html);
      return id;
    };

    let text = String(raw ?? '');

    // Inline code first so nothing inside backticks is transformed
    text = text.replace(/`([^`\n]+)`/g, (_, code) => stash('<code class="ac-md-inline-code">' + esc(code) + '</code>'));

    // Inline math: \( ... \) and $...$ (avoid matching currency like $100)
    text = text.replace(/\\\((.+?)\\\)/g, (_, expr) => stash('<span class="ac-md-math" role="math">' + formatMath(expr) + '</span>'));
    text = text.replace(/(^|[^\\$])\$(?!\s)([^$\n]+?)(?<!\s)\$(?!\d)/g, (m, lead, expr) => {
      // Skip plain currency numbers like $10 or $10.50
      if (/^\d+(?:[.,]\d+)*$/.test(expr.trim())) return m;
      return lead + stash('<span class="ac-md-math" role="math">' + formatMath(expr) + '</span>');
    });

    // Images: ![alt](url)
    text = text.replace(/!\[([^\]]*)\]\(([^)\s]+)\)/g, (_, alt, url) => {
      if (!externalMedia) return stash(esc(alt || url));
      if (!SAFE_IMAGE.test(url)) return esc(alt || url);
      return stash('<img class="ac-md-image" src="' + esc(url) + '" alt="' + esc(alt) + '" loading="lazy">');
    });

    // Links: [label](url)
    text = text.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_, label, url) => {
      if (!externalMedia) return stash(esc(label + ' (' + url + ')'));
      if (!SAFE_LINK.test(url)) return esc(label);
      return stash('<a class="ac-md-link" href="' + esc(url) + '" target="_blank" rel="noopener noreferrer">' + esc(label) + '</a>');
    });

    // Escape remaining HTML
    text = esc(text);

    // Bold + Italic, Bold, Italic, Strikethrough
    text = text.replace(/\*\*\*(.+?)\*\*\*/g, '<strong><em>$1</em></strong>');
    text = text.replace(/\*\*(.+?)\*\*/g, '<strong>$1</strong>');
    text = text.replace(/__(.+?)__/g, '<strong>$1</strong>');
    text = text.replace(/(^|[^\w])\*([^*\n]+)\*(?!\w)/g, '$1<em>$2</em>');
    text = text.replace(/~~(.+?)~~/g, '<del>$1</del>');

    // Restore stashed HTML tokens
    return text.replace(/\u0000(\d+)\u0000/g, (_, idx) => tokens[Number(idx)] ?? '');
  }

  function isTableSeparator(line) {
    return /^\s*\|?(\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?\s*$/.test(line);
  }

  function splitTableRow(line) {
    const trimmed = line.trim().replace(/^\|/, '').replace(/\|$/, '');
    return trimmed.split('|').map(cell => cell.trim());
  }

  function renderCodeBlock(lang, codeLines) {
    const code = codeLines.join('\n');
    const cleanLang = String(lang || '').trim().replace(/[^a-zA-Z0-9_+#.-]/g, '');
    return '<div class="ac-md-code-block">'
      + '<div class="ac-md-code-head"><span class="ac-md-code-lang">' + esc(cleanLang || 'code') + '</span>'
      + '<button type="button" class="ac-md-code-copy cursor-interaction" data-ac-copy-code aria-label="Copy code"><i data-lucide="copy" aria-hidden="true"></i><span>Copy</span></button></div>'
      + '<pre class="ac-md-pre"><code>' + esc(code) + '</code></pre></div>';
  }

  const MAX_QUOTE_DEPTH = 16;

  function render(markdown, options) {
    return renderBlocks(markdown, options, 0);
  }

  function renderBlocks(markdown, options, quoteDepth) {
    const inline = text => formatInline(text, options);
    const source = String(markdown ?? '').replace(/\r\n?/g, '\n');
    if (!source.trim()) return '';

    const lines = source.split('\n');
    const blocks = [];
    let i = 0;

    while (i < lines.length) {
      const line = lines[i];

      // Skip blank lines
      if (!line.trim()) { i++; continue; }

      // Fenced code block
      const fence = line.match(/^```([^\s`]*)\s*$/);
      if (fence) {
        const lang = fence[1] || '';
        const codeLines = [];
        i++;
        while (i < lines.length && !/^```\s*$/.test(lines[i])) {
          codeLines.push(lines[i]);
          i++;
        }
        if (i < lines.length) i++;
        blocks.push(renderCodeBlock(lang, codeLines));
        continue;
      }

      // Block math $$...$$ or \[...\]
      if (/^\s*\$\$\s*$/.test(line) || /^\s*\\\[\s*$/.test(line)) {
        const closeRe = /^\s*\$\$/.test(line) ? /^\s*\$\$\s*$/ : /^\s*\\\]\s*$/;
        const mathLines = [];
        i++;
        while (i < lines.length && !closeRe.test(lines[i])) {
          mathLines.push(lines[i]);
          i++;
        }
        if (i < lines.length) i++;
        blocks.push('<div class="ac-md-math-block" role="math">' + formatMath(mathLines.join('\n')) + '</div>');
        continue;
      }
      const singleMath = line.match(/^\s*\$\$(.+)\$\$\s*$/) || line.match(/^\s*\\\[(.+)\\\]\s*$/);
      if (singleMath) {
        blocks.push('<div class="ac-md-math-block" role="math">' + formatMath(singleMath[1]) + '</div>');
        i++;
        continue;
      }

      // Heading
      const heading = line.match(/^(#{1,4})\s+(.+)$/);
      if (heading) {
        const level = heading[1].length;
        blocks.push('<h' + level + ' class="ac-md-h' + level + '">' + inline(heading[2].trim()) + '</h' + level + '>');
        i++;
        continue;
      }

      // Horizontal rule
      if (/^\s*(?:---+|\*\*\*+|___+)\s*$/.test(line)) {
        blocks.push('<hr class="ac-md-hr">');
        i++;
        continue;
      }

      // Table
      if (line.includes('|') && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
        const headers = splitTableRow(line);
        i += 2;
        const rows = [];
        while (i < lines.length && lines[i].includes('|') && lines[i].trim()) {
          rows.push(splitTableRow(lines[i]));
          i++;
        }
        const thead = '<thead><tr>' + headers.map(cell => '<th>' + inline(cell) + '</th>').join('') + '</tr></thead>';
        const tbody = '<tbody>' + rows.map(row => '<tr>' + headers.map((_, idx) => '<td>' + inline(row[idx] ?? '') + '</td>').join('') + '</tr>').join('') + '</tbody>';
        blocks.push('<div class="ac-md-table-wrap"><table class="ac-md-table">' + thead + tbody + '</table></div>');
        continue;
      }

      // Blockquote
      if (/^\s*>\s?/.test(line)) {
        const quoteLines = [];
        while (i < lines.length && /^\s*>\s?/.test(lines[i])) {
          quoteLines.push(lines[i].replace(/^\s*>\s?/, ''));
          i++;
        }
        const quoted = quoteLines.join('\n');
        if (quoteDepth >= MAX_QUOTE_DEPTH) {
          blocks.push('<p class="ac-md-p">' + quoteLines.map(text => esc('> ' + text)).join('<br>') + '</p>');
        } else {
          blocks.push('<blockquote class="ac-md-quote">' + renderBlocks(quoted, options, quoteDepth + 1) + '</blockquote>');
        }
        continue;
      }

      // Unordered list
      if (/^\s*[-*+]\s+/.test(line)) {
        const items = [];
        while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
          items.push(lines[i].replace(/^\s*[-*+]\s+/, ''));
          i++;
        }
        blocks.push('<ul class="ac-md-list">' + items.map(item => '<li>' + inline(item) + '</li>').join('') + '</ul>');
        continue;
      }

      // Ordered list
      if (/^\s*\d+\.\s+/.test(line)) {
        const items = [];
        while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
          items.push(lines[i].replace(/^\s*\d+\.\s+/, ''));
          i++;
        }
        blocks.push('<ol class="ac-md-list ac-md-olist">' + items.map(item => '<li>' + inline(item) + '</li>').join('') + '</ol>');
        continue;
      }

      // Paragraph: collect contiguous non-special lines
      const paraLines = [];
      while (
        i < lines.length &&
        lines[i].trim() &&
        !/^```/.test(lines[i]) &&
        !/^(#{1,4})\s+/.test(lines[i]) &&
        !/^\s*>\s?/.test(lines[i]) &&
        !/^\s*[-*+]\s+/.test(lines[i]) &&
        !/^\s*\d+\.\s+/.test(lines[i]) &&
        !/^\s*(?:---+|\*\*\*+|___+)\s*$/.test(lines[i]) &&
        !/^\s*(?:\$\$|\\\[)/.test(lines[i]) &&
        !(lines[i].includes('|') && i + 1 < lines.length && isTableSeparator(lines[i + 1]))
      ) {
        paraLines.push(lines[i]);
        i++;
      }
      // A streamed line may have the opening marker of a block without its contents yet.
      if (!paraLines.length) paraLines.push(lines[i++]);
      blocks.push('<p class="ac-md-p">' + paraLines.map(inline).join('<br>') + '</p>');
    }

    return blocks.join('');
  }

  window.AthenaMarkdown = Object.freeze({ render, formatInline, formatMath });
})();
