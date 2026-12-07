// Local interactive shell. PTY bytes and agent records are independent input streams.
(() => {
  'use strict';
  const node = (tag, cls, text) => {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text != null) el.textContent = text;
    return el;
  };
  const palette = ['#1e2026','#cd3131','#0dbc79','#e5b64c','#477bd1','#bc62c4','#11a8cd','#e5e5e5',
    '#737780','#f14c4c','#37d88b','#f5df80','#76a8ff','#de8ae1','#47d5e9','#ffffff'];
  function color(i) {
    if (!Number.isInteger(i) || i < 0 || i > 255) return '';
    if (i < 16) return palette[i];
    if (i >= 232) { const n = 8 + (i - 232) * 10; return `rgb(${n},${n},${n})`; }
    const cube = [0,95,135,175,215,255], n = i - 16;
    return `rgb(${cube[Math.floor(n / 36)]},${cube[Math.floor(n / 6) % 6]},${cube[n % 6]})`;
  }

  // Rows keep their DOM nodes so typing at a prompt only repaints the changed line.
  class Screen {
    constructor(cols, rows) {
      this.cols = cols;
      this.rows = rows;
      this.reset();
    }
    reset() {
      this.lines = [];
      this.x = this.y = this.base = 0;
      this.style = {};
      this.mode = this.sequence = '';
      this.saved = null;
      this.alternate = null;
      this.bracketPaste = this.appCursor = false;
      this.cursor = true;
      this.line();
    }
    line() {
      while (this.lines.length <= this.base + this.y) this.lines.push({cells: [], dirty: true});
      return this.lines[this.base + this.y];
    }
    resize(cols, rows) {
      const bottom = this.base + this.y;
      this.base = Math.max(0, bottom - rows + 1, Math.min(this.base, this.lines.length - rows));
      this.y = bottom - this.base;
      if (cols !== this.cols) this.x = Math.min(this.x, cols - 1);
      this.cols = cols;
      this.rows = rows;
    }
    down() {
      if (this.y < this.rows - 1) this.y++;
      else if (++this.base > 1500) {
        this.lines.splice(0, 250);
        this.base -= 250;
      }
      this.line();
    }
    move(x, y) {
      this.x = Math.max(0, Math.min(this.cols - 1, x));
      this.y = Math.max(0, Math.min(this.rows - 1, y));
    }
    put(ch) {
      const code = ch.codePointAt(0);
      const width = /\p{Mark}/u.test(ch) || code === 0x200d ? 0 :
        ((code >= 0x1100 && code <= 0x115f) || (code >= 0x2e80 && code <= 0xa4cf) ||
        (code >= 0xac00 && code <= 0xd7a3) || (code >= 0xf900 && code <= 0xfaff) ||
        (code >= 0xff01 && code <= 0xff60) || (code >= 0x1f300 && code <= 0x1faff) ||
        (code >= 0x20000 && code <= 0x3fffd) ? 2 : 1);
      if (width && this.x + width > this.cols) { this.x = 0; this.down(); }
      const row = this.line(), cells = row.cells;
      row.dirty = true;
      if (!width) {
        const prev = cells[this.x - 1]?.ch === '' ? cells[this.x - 2] : cells[this.x - 1];
        if (prev) prev.ch += ch;
        return;
      }
      if (cells[this.x]?.ch === '' && this.x > 0) delete cells[this.x - 1];
      if (cells[this.x + width]?.ch === '') delete cells[this.x + width];
      cells[this.x++] = {ch, style: this.style};
      if (width === 2) cells[this.x++] = {ch:'', style:this.style};
    }
    sgr(args) {
      let s = {...this.style};
      for (let i = 0; i < args.length; i++) {
        const n = args[i];
        if (n === 0) s = {};
        else if (n === 1) s.bold = true;
        else if (n === 2) s.dim = true;
        else if (n === 4) s.underline = true;
        else if (n === 7) s.inverse = true;
        else if (n === 22) s.bold = s.dim = false;
        else if (n === 24) s.underline = false;
        else if (n === 27) s.inverse = false;
        else if (n === 39) delete s.fg;
        else if (n === 49) delete s.bg;
        else if (n >= 30 && n <= 37) s.fg = color(n - 30);
        else if (n >= 40 && n <= 47) s.bg = color(n - 40);
        else if (n >= 90 && n <= 97) s.fg = color(n - 82);
        else if (n >= 100 && n <= 107) s.bg = color(n - 92);
        else if (n === 38 || n === 48) {
          const key = n === 38 ? 'fg' : 'bg', format = args[++i];
          if (format === 5) s[key] = color(args[++i]);
          if (format === 2) {
            const rgb = args.slice(i + 1, i + 4);
            if (rgb.length === 3 && rgb.every(n => n >= 0 && n <= 255)) s[key] = 'rgb(' + rgb.join(',') + ')';
            i += 3;
          }
        }
      }
      this.style = s;
    }
    csi(op, raw) {
      const params = raw.replace(/^\?/, '').split(';').map(n => Number(n) || 0);
      const first = params[0], n = first || 1;
      if (raw.startsWith('?')) {
        if (op !== 'h' && op !== 'l') return;
        const on = op === 'h';
        for (const p of params) {
          if (p === 1) this.appCursor = on;
          if (p === 25) this.cursor = on;
          if (p === 2004) this.bracketPaste = on;
          if (p === 1049 && on && !this.alternate) {
            this.alternate = {lines:this.lines, x:this.x, y:this.y, base:this.base, style:this.style, saved:this.saved};
            this.lines = []; this.base = this.x = this.y = 0; this.style = {}; this.saved = null;
          } else if (p === 1049 && !on && this.alternate) {
            Object.assign(this, this.alternate); this.alternate = null;
            this.resize(this.cols, this.rows);
          }
        }
        return;
      }
      if (op === 'm') return this.sgr(params);
      const row = this.line(), cells = row.cells;
      switch (op) {
        case 'A': this.move(this.x, this.y - n); break;
        case 'B': this.move(this.x, this.y + n); break;
        case 'C': this.move(this.x + n, this.y); break;
        case 'D': this.move(this.x - n, this.y); break;
        case 'E': this.move(0, this.y + n); break;
        case 'F': this.move(0, this.y - n); break;
        case 'G': this.move(n - 1, this.y); break;
        case 'd': this.move(this.x, n - 1); break;
        case 'f': case 'H': this.move((params[1] || 1) - 1, n - 1); break;
        case 's': this.saved = [this.x, this.y]; break;
        case 'u': if (this.saved) this.move(...this.saved); break;
        case 'J':
          if (first === 3) { this.lines.splice(0, this.base); this.base = 0; break; }
          if (first === 0 || first === 2) this.lines.splice(this.base + this.y + 1);
          if (first === 1 || first === 2) {
            for (let i = this.base; i < this.base + this.y; i++) this.lines[i] = {cells: [], dirty:true};
          }
          // ED includes the corresponding part of the cursor line.
        case 'K':
          if (first === 0) cells.splice(this.x);
          if (first === 1) cells.fill(undefined, 0, this.x + 1);
          if (first === 2) cells.length = 0;
          row.dirty = true; break;
        case 'P': cells.splice(this.x, n); row.dirty = true; break;
        case '@': cells.splice(this.x, 0, ...Array(Math.min(n, this.cols)).fill(undefined)); cells.length = Math.min(cells.length, this.cols); row.dirty = true; break;
        case 'X': cells.fill(undefined, this.x, this.x + n); row.dirty = true; break;
      }
    }
    feed(data) {
      this.line().dirty = true;
      for (const ch of data) {
        if (this.mode === 'string' || this.mode === 'string-esc') {
          if (ch === '\x07' || (this.mode === 'string-esc' && ch === '\\')) this.mode = '';
          else this.mode = ch === '\x1b' ? 'string-esc' : 'string';
        } else if (ch === '\x1b') this.mode = 'escape';
        else if (this.mode === 'escape') {
          this.mode = '';
          if (ch === '[') { this.mode = 'csi'; this.sequence = ''; }
          else if (']PX^_'.includes(ch)) this.mode = 'string';
          else if ('()*+#%'.includes(ch)) this.mode = 'charset';
          else if (ch === '7') this.saved = [this.x, this.y];
          else if (ch === '8' && this.saved) this.move(...this.saved);
          else if (ch === 'c') this.reset();
          else if (ch === 'D') this.down();
          else if (ch === 'M') this.move(this.x, this.y - 1);
        } else if (this.mode === 'csi') {
          if (ch >= '@' && ch <= '~') { this.csi(ch, this.sequence); this.mode = ''; }
          else if (this.sequence.length < 128) this.sequence += ch;
          else this.mode = 'discard-csi';
        } else if (this.mode === 'discard-csi') {
          if (ch >= '@' && ch <= '~') this.mode = '';
        } else if (this.mode === 'charset') this.mode = '';
        else if (ch === '\r') this.x = 0;
        else if (ch === '\n' || ch === '\v' || ch === '\f') this.down();
        else if (ch === '\b') this.x = Math.max(0, this.x - 1);
        else if (ch === '\t') this.x = Math.min(this.cols - 1, (Math.floor(this.x / 8) + 1) * 8);
        else if (ch >= ' ' && !(ch >= '\x7f' && ch <= '\x9f')) this.put(ch);
      }
      this.line().dirty = true;
    }
    paint(host, live) {
      const cursor = this.cursor && live ? this.base + this.y : -1;
      this.lines.forEach((row, i) => {
        if (!row.el) row.el = node('div', 'apt-line');
        if (row.dirty || row.hadCursor || i === cursor) {
          row.el.replaceChildren();
          const pos = i === cursor ? Math.min(this.x, this.cols - 1) : -1;
          let last, run, text = '', at = 0;
          for (let j = 0; j < Math.max(row.cells.length, pos + 1); j++) {
            const cell = row.cells[j], style = cell?.style;
            if (!run || style !== last || j === pos || at === pos) {
              if (run) run.textContent = text;
              run = node('span'); text = ''; at = j; last = style;
              if (style) {
                const {fg, bg, bold, dim, underline, inverse} = style;
                if (fg || inverse) run.style.color = inverse ? bg || 'var(--apt-bg)' : fg;
                if (bg || inverse) run.style.backgroundColor = inverse ? fg || 'var(--apt-fg)' : bg;
                if (bold) run.classList.add('apt-bold');
                if (dim) run.classList.add('apt-dim');
                if (underline) run.classList.add('apt-underline');
              }
              if (j === pos) run.classList.add('apt-cursor');
              row.el.append(run);
            }
            text += cell?.ch ?? ' ';
          }
          if (run) run.textContent = text;
          row.hadCursor = i === cursor;
          row.dirty = false;
        }
        if (host.children[i] !== row.el) host.insertBefore(row.el, host.children[i] || null);
      });
      while (host.children.length > this.lines.length) host.lastChild.remove();
    }
  }

  function keyBytes(e, screen) {
    if (e.metaKey || e.isComposing || e.key === 'Process') return null;
    if (e.ctrlKey && !e.altKey && e.key.length === 1) {
      const n = e.key.toUpperCase().charCodeAt(0);
      if (n >= 64 && n <= 95) return String.fromCharCode(n - 64);
      if (e.key === ' ') return '\x00';
    }
    // Shift+Tab leaves the terminal by keyboard; Tab completes the shell token.
    if (e.key === 'Tab' && e.shiftKey) return null;
    const basic = {Enter:'\r', Backspace:'\x7f', Tab:'\t', Escape:'\x1b', Delete:'\x1b[3~',
      PageUp:'\x1b[5~', PageDown:'\x1b[6~', Insert:'\x1b[2~'};
    if (basic[e.key]) return basic[e.key];
    const cursorKey = {ArrowUp:'A', ArrowDown:'B', ArrowRight:'C', ArrowLeft:'D', Home:'H', End:'F'}[e.key];
    if (cursorKey) return '\x1b' + (screen.appCursor ? 'O' : '[') + cursorKey;
    if (e.altKey && !e.ctrlKey && e.key.length === 1) return '\x1b' + e.key;
    return null;
  }

  let mounted, awaitingPanel;
  function mount(container, options = {}) {
    if (!container?.append) throw new TypeError('A terminal container is required.');
    if (mounted?.container === container) return api;
    mounted?.dispose();
    awaitingPanel?.disconnect(); awaitingPanel = null;
    const tauri = window.__TAURI__;
    const invoke = options.invoke || tauri?.core?.invoke;
    const listen = options.listen || tauri?.event?.listen;
    const panel = container.closest('#athena-side-view #sv-terminal');
    const drawer = panel?.closest('#athena-side-view');
    const host = drawer?.closest('#athena-codex');
    const terminal = node('div', 'apt');
    const bar = node('div', 'apt-bar'), tabs = node('div', 'apt-tabs');
    tabs.setAttribute('role','tablist'); tabs.setAttribute('aria-label','Shell sessions');
    const actions = node('div', 'apt-actions');
    const box = node('div', 'apt-box'), screen = node('div','apt-screen');
    screen.setAttribute('role','log'); screen.setAttribute('aria-label','Shell output');
    screen.setAttribute('aria-live','off');
    const measure = node('span', 'apt-measure', 'M');
    measure.setAttribute('aria-hidden','true');
    const input = node('textarea','apt-input');
    input.setAttribute('aria-label','Terminal input'); input.spellcheck = false;
    input.setAttribute('autocapitalize','off'); input.setAttribute('autocomplete','off');
    const status = node('div','apt-status');
    status.setAttribute('role','status');
    const agent = node('div', 'apt-agent');
    agent.setAttribute('role','log'); agent.setAttribute('aria-label','Agent output');
    bar.append(tabs, actions); box.append(screen, input, measure);
    terminal.append(bar, box, status, agent); container.append(terminal);
    container.classList.add('apt-host');
    const legacyLog = panel?.querySelector('#sv-log');
    if (legacyLog) legacyLog.setAttribute('aria-label','Agent command output');

    const sessions = new Set(), byId = new Map(), early = new Map(), off = [];
    const lastTab = new Map(), started = new Set(), toolRows = new Map();
    let active, scope, currentProject, currentSession, cwd, scopeRevision = 0, ordinal = 0, disposed = false;
    let frame, subscriptions, spawning = 0, cols = 80, rows = 24;
    const visible = () => !panel || (!panel.hidden && drawer.dataset.open === 'true');
    const canStart = !!(invoke && listen);
    function button(text, title, action) {
      const b = node('button','',text);
      b.type = 'button'; b.title = title;
      b.addEventListener('click', action); actions.append(b); return b;
    }
    const add = button('+ New','Open a shell', () => { void createTab().catch(() => {}); });
    const clear = button('Clear','Clear terminal output', () => {
      if (!active) return;
      const view = active.screen;
      view.lines = []; view.x = view.y = view.base = 0; view.line();
      schedule();
      input.focus();
    });
    const interrupt = button('Ctrl+C','Interrupt the foreground command', () => { write('\x03'); input.focus(); });
    const close = button('×','Close terminal', () => { if (active) void closeSession(active).catch(() => {}); });
    close.setAttribute('aria-label','Close terminal');
    add.disabled = !canStart;
    function controls() {
      for (const s of sessions) {
        const selected = s === active;
        s.tab.hidden = s.scope !== scope;
        s.tab.tabIndex = selected ? 0 : -1;
        s.tab.setAttribute('aria-selected', String(selected));
      }
      clear.disabled = !active; close.disabled = !active;
      interrupt.disabled = input.disabled = !active?.live;
      status.textContent = active?.note || (active ? '' : canStart ? 'No open shells.' : 'Open Athena desktop to start a local shell.');
      status.hidden = !status.textContent;
      box.hidden = !active;
    }
    function select(s, focus) {
      active = s; lastTab.set(scope, s);
      screen.replaceChildren();
      controls();
      if (s) {
        size();
        s.screen.paint(screen, s.live);
        screen.scrollTop = screen.scrollHeight;
        if (focus && s.live) input.focus({preventScroll:true});
      }
    }
    tabs.addEventListener('keydown', e => {
      const all = [...sessions].filter(s => s.scope === scope), index = all.indexOf(active);
      const step = {ArrowLeft:-1, ArrowRight:1}[e.key];
      if (step && all.length) {
        e.preventDefault();
        const s = all[(index + step + all.length) % all.length];
        select(s, false); s.tab.focus();
      } else if (e.key === 'ArrowDown' && active?.live) { e.preventDefault(); input.focus(); }
    });
    function schedule() {
      if (!frame && !disposed && visible()) frame = requestAnimationFrame(() => {
        frame = 0;
        if (!active || !visible()) return;
        const bottom = screen.scrollHeight - screen.scrollTop - screen.clientHeight < 24;
        active.screen.paint(screen, active.live);
        if (bottom) screen.scrollTop = screen.scrollHeight;
      });
    }
    function enqueue(s, operation) {
      // Serialize keystrokes, pastes and resizes even when IPC completion is delayed.
      s.queue = s.queue.then(() => {
        if (s.live && !s.closing && sessions.has(s)) return operation();
      }).catch(error => { s.note = String(error); if (s === active) controls(); });
    }
    function sendSize(s, cols, rows) {
      s.nativeCols = cols; s.nativeRows = rows;
      enqueue(s, async () => {
        try { await invoke('pty_resize', {sessionId:s.id, cols, rows}); }
        catch (err) { s.nativeCols = s.nativeRows = null; throw err; }
      });
    }
    function write(data) {
      const s = active;
      if (s?.live && data) enqueue(s, async () => {
        // Keep IPC writes below the native message limit, including four-byte scalars.
        for (let offset = 0; offset < data.length;) {
          let end = Math.min(offset + 16384, data.length);
          if (end < data.length && /[\uD800-\uDBFF]/.test(data[end - 1])) end--;
          if (!s.live || s.closing) break;
          await invoke('pty_write', {sessionId:s.id, data:data.slice(offset, end)});
          offset = end;
        }
      });
    }
    input.addEventListener('keydown', e => {
      if (!active?.live) return;
      const data = keyBytes(e, active.screen);
      if (data != null) { e.preventDefault(); e.stopPropagation(); write(data); }
    });
    // The outer workbench closes on Escape during document capture. Editors need that key.
    function shellEscape(e) {
      if (e.target === input && e.key === 'Escape' && active?.live && !e.isComposing) {
        e.preventDefault(); e.stopPropagation(); write('\x1b');
      }
    }
    if (panel) window.addEventListener('keydown', shellEscape, true);
    function flushInput() { if (input.value) { write(input.value); input.value = ''; } }
    input.addEventListener('input', e => { if (!e.isComposing) flushInput(); });
    input.addEventListener('compositionend', () => queueMicrotask(flushInput));
    input.addEventListener('paste', e => {
      if (!active?.live || !e.clipboardData) return;
      e.preventDefault();
      const paste = e.clipboardData.getData('text/plain').replace(/\r\n?/g,'\n');
      write(active.screen.bracketPaste ? '\x1b[200~' + paste.replace(/\x1b/g,'') + '\x1b[201~' : paste.replace(/\n/g,'\r'));
    });
    box.addEventListener('click', () => {
      if (active?.live && !window.getSelection()?.toString()) input.focus({preventScroll:true});
    });
    function size() {
      const cell = measure.getBoundingClientRect();
      if (!visible() || !cell.width || !cell.height || !screen.clientWidth || !screen.clientHeight) return;
      cols = Math.max(2, Math.min(512, Math.floor(screen.clientWidth / cell.width)));
      rows = Math.max(1, Math.min(256, Math.floor(screen.clientHeight / cell.height)));
      if (!active) return;
      if (active.screen.cols !== cols || active.screen.rows !== rows) {
        active.screen.resize(cols, rows);
        schedule();
      }
      if (active.live && (active.nativeCols !== cols || active.nativeRows !== rows)) sendSize(active, cols, rows);
    }
    const resize = typeof ResizeObserver === 'function' ? new ResizeObserver(size) : { observe() {}, disconnect() {} }; resize.observe(screen);

    function deliver(type, payload) {
      if (disposed || !payload?.sessionId) return;
      const s = byId.get(payload.sessionId);
      if (!s) {
        // A prompt or exit can arrive between native spawn and its IPC response.
        if (spawning) {
          let buffer = early.get(payload.sessionId);
          if (!buffer) early.set(payload.sessionId, buffer = new Screen(cols, rows));
          if (type === 'output' && typeof payload.data === 'string') buffer.feed(payload.data);
          if (type === 'exit') buffer.exitCode = payload.code;
        }
        return;
      }
      if (!s.live) return;
      if (type === 'output' && typeof payload.data === 'string') s.screen.feed(payload.data);
      if (type === 'exit') {
        s.live = false; s.note = 'Shell exited (' + payload.code + ').';
        if (s === active) controls();
      }
      if (s === active) schedule();
    }
    function subscribe() {
      if (!subscriptions) subscriptions = (async () => {
        const installed = [];
        try {
          for (const type of ['output','exit']) {
            const stop = await listen('athena:pty-' + type, e => deliver(type, e.payload),
              {target:{kind:'WebviewWindow', label:'native'}});
            if (stop) installed.push(stop);
          }
          if (disposed) installed.forEach(fn => fn()); else off.push(...installed);
        } catch (err) { installed.forEach(fn => fn()); subscriptions = null; throw err; }
      })();
      return subscriptions;
    }
    async function createTab(dir = cwd) {
      if (!canStart || disposed) throw Error('Local PTY unavailable.');
      const number = ++ordinal, tab = node('button','','Shell ' + number);
      const revision = scopeRevision;
      const staleCwd = () => dir == null && revision !== scopeRevision;
      tab.type = 'button'; tab.setAttribute('role','tab');
      const s = {scope, tab, screen:new Screen(cols, rows), note:'Starting shell…', queue:Promise.resolve(), live:false};
      tabs.append(tab); sessions.add(s); started.add(scope);
      tab.addEventListener('click', () => select(s, true));
      select(s, false); spawning++;
      try {
        await subscribe();
        if (disposed || !sessions.has(s)) return null;
        if (staleCwd()) throw Error('The selected workspace changed during startup.');
        const initial = {cols, rows};
        const info = await invoke('pty_spawn', {cwd:dir ?? null, ...initial});
        if (!info?.sessionId) throw Error('The host returned no PTY session ID.');
        if (disposed || !sessions.has(s)) { await invoke('pty_kill', {sessionId:info.sessionId}); return null; }
        if (staleCwd()) {
          await invoke('pty_kill', {sessionId:info.sessionId});
          throw Error('The selected workspace changed during startup.');
        }
        s.id = info.sessionId; s.live = true; s.note = ''; byId.set(s.id, s);
        s.nativeCols = initial.cols; s.nativeRows = initial.rows;
        s.tab.textContent = (info.shell?.split('/').pop() || 'shell') + ' ' + number;
        s.tab.title = info.cwd || '';
        const buffer = early.get(s.id);
        if (buffer) {
          s.screen = buffer; early.delete(s.id);
          if (buffer.exitCode != null) deliver('exit', {sessionId:s.id, code:buffer.exitCode});
        }
        if (s === active) {
          controls(); size(); schedule();
          if (visible() && (!panel || panel.contains(document.activeElement) || document.activeElement?.id === 'sv-tab-terminal'))
            input.focus({preventScroll:true});
        }
        return s.id;
      } catch (err) {
        s.note = 'Could not open shell. ' + String(err?.message || err);
        if (s === active) controls();
        throw err;
      } finally { if (!--spawning) early.clear(); }
    }
    async function closeSession(s) {
      if (s.closing) return;
      s.closing = true;
      if (s.live) {
        try { await invoke('pty_kill', {sessionId:s.id}); }
        catch (err) {
          if (s.live) { s.closing = false; s.note = 'Could not close shell. ' + String(err); if (s === active) controls(); throw err; }
        }
      }
      sessions.delete(s); byId.delete(s.id); s.tab.remove();
      if (lastTab.get(s.scope) === s) lastTab.delete(s.scope);
      if (s === active) select([...sessions].filter(other => other.scope === scope).at(-1), true);
    }
    function appendAgentOutput(entry) {
      if (entry == null || (entry.projectId && entry.projectId !== currentProject) ||
          (entry.sessionId && entry.sessionId !== currentSession)) return;
      const record = (stream, text) => {
        if (typeof text !== 'string' || !text.length) return;
        if (legacyLog && window.AthenaSideView?.pushTerminalEntry) {
          window.AthenaSideView.pushTerminalEntry({stream, text});
        } else agentRow(stream).textContent = text;
      };
      const text = typeof entry === 'string' ? entry : entry.text ?? entry.data ?? entry.message;
      if (text != null) record(entry.stream || 'stdout', text);
      else {
        record('command', entry.command);
        record('stdout', entry.stdout ?? entry.output);
        record('stderr', entry.stderr);
      }
      agent.scrollTop = agent.scrollHeight;
    }
    function agentRow(stream) {
      const row = node('div','apt-record');
      row.dataset.stream = stream; agent.append(row);
      if (agent.children.length > 500) agent.firstChild.remove();
      return row;
    }
    const matches = t => (!t.projectId || t.projectId === currentProject) && (!t.sessionId || t.sessionId === currentSession);
    function refresh() {
      const app = window.AthenaApp?.getState?.() || {}, w = app.workspace || app;
      currentProject = Object.hasOwn(w,'projectId') ? w.projectId : host?.dataset.projectId;
      currentSession = Object.hasOwn(w,'sessionId') ? w.sessionId : host?.dataset.sessionId;
      const next = JSON.stringify([currentProject,currentSession]);
      const pi = app.piRuntime?.session;
      const project = w.projects?.find(p => p.id === currentProject);
      cwd = options.cwd ?? project?.folder?.path ?? w.cwd ??
        (pi && currentSession && (pi.sessionId || pi.id) === currentSession ? pi.cwd : null);
      if (scope !== next) {
        scope = next; scopeRevision++; toolRows.clear(); agent.replaceChildren();
        select(lastTab.get(scope) || [...sessions].find(s => s.scope === scope), false);
      }
      if (!visible()) return;
      if (canStart && !started.has(scope)) void createTab().catch(() => {});
      // The workbench log owns process/receipt records. Pi exposes agent bash output as growing tool snapshots.
      if (w.mode !== 'preview') for (const t of w.tools || []) {
        if (!t.id || !matches(t) || (t.sdkToolName || t.name) !== 'bash') continue;
        let row = toolRows.get(t.id);
        if (!row) {
          row = agentRow('stdout'); toolRows.set(t.id, row);
          if (toolRows.size > 500) toolRows.delete(toolRows.keys().next().value);
        }
        const value = [t.command || t.args?.command, t.output ?? t.logs?.at(-1)?.text].filter(Boolean).join('\n');
        if (row.textContent !== value) { row.textContent = value; agent.scrollTop = agent.scrollHeight; }
      }
      size(); schedule();
    }
    const observer = typeof MutationObserver === 'function' ? new MutationObserver(refresh) : { observe() {}, disconnect() {} };
    if (panel) {
      observer.observe(panel, {attributes:true, attributeFilter:['hidden']});
      observer.observe(drawer, {attributes:true, attributeFilter:['data-open']});
      if (host) observer.observe(host, {attributes:true, attributeFilter:['data-project-id','data-session-id','data-session-bound']});
    }
    function dispose() {
      disposed = true; observer.disconnect(); resize.disconnect();
      if (panel) window.removeEventListener('keydown', shellEscape, true);
      if (frame) cancelAnimationFrame(frame);
      for (const s of sessions) if (s.live) void invoke('pty_kill', {sessionId:s.id}).catch(() => {});
      sessions.clear(); byId.clear(); early.clear(); off.splice(0).forEach(fn => fn());
      terminal.remove(); container.classList.remove('apt-host');
      if (legacyLog) legacyLog.setAttribute('aria-label','Terminal output');
      mounted = null;
    }
    mounted = {container, createTab, closeTab: id => { const s = byId.get(id); return s ? closeSession(s) : Promise.resolve(); },
      appendAgentOutput, dispose};
    refresh(); return api;
  }

  function attach() {
    if (mounted) return;
    const panel = document.querySelector('#athena-side-view #sv-terminal');
    if (panel) mount(panel);
    else if (!awaitingPanel && typeof MutationObserver === 'function') {
      awaitingPanel = new MutationObserver(attach);
      awaitingPanel.observe(document.documentElement, {childList:true, subtree:true});
    }
  }
  const api = Object.freeze({mount,
    createTab: cwd => { attach(); return mounted ? mounted.createTab(cwd) : Promise.reject(Error('Mount a terminal first.')); },
    closeTab: id => mounted?.closeTab(id),
    appendAgentOutput: entry => { attach(); if (mounted) mounted.appendAgentOutput(entry); else window.AthenaSideView?.pushTerminalEntry(entry); }});
  window.AthenaPtyTerminal = api;
  window.addEventListener('athena:ready', attach);
  window.addEventListener('athena:open-side-view', () => Promise.resolve().then(attach), true);
  window.addEventListener('pagehide', e => { if (!e.persisted) mounted?.dispose(); });
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', () => Promise.resolve().then(attach), {once:true});
  else Promise.resolve().then(attach);
})();
