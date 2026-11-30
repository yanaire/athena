/* Athena MCP Apps Host — Independent Untrusted Sandbox Boundary (SEP-1865 / io.modelcontextprotocol/ui).
 * Implements official 2026-01-26 JSON-RPC 2.0 over postMessage lifecycle without
 * ever granting same-origin host access or arbitrarily serializing external app memory. */
(() => {
  'use strict';

  const PROTOCOL_EXTENSION = 'io.modelcontextprotocol/ui';
  const SPEC_VERSION = '2026-01-26';
  const SUPPORTED_MIME = 'text/html;profile=mcp-app';
  const SAFE_ORIGIN_RE = /^https:\/\/[a-z0-9.-]+(?::\d{1,5})?$/i;

  function esc(value) {
    return String(value ?? '').replace(/[&<>"']/g, ch => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch]));
  }

  function advertiseCapabilities() {
    return Object.freeze({
      extensions: Object.freeze({
        [PROTOCOL_EXTENSION]: Object.freeze({
          mimeTypes: Object.freeze([SUPPORTED_MIME]),
          specVersion: SPEC_VERSION
        })
      })
    });
  }

  /**
   * Resolves SEP-1865 tool metadata (_meta.ui.resourceUri) with strict validation.
   */
  function resolveUiResource(toolDef) {
    const uiMeta = toolDef?._meta?.ui;
    const uri = typeof uiMeta?.resourceUri === 'string' ? uiMeta.resourceUri.trim() : null;
    if (!uri || !uri.startsWith('ui://')) return null;
    const csp = uiMeta.csp && typeof uiMeta.csp === 'object' ? uiMeta.csp : {};
    const connectDomains = Array.isArray(csp.connectDomains) ? csp.connectDomains.filter(d => typeof d === 'string' && SAFE_ORIGIN_RE.test(d)) : [];
    const resourceDomains = Array.isArray(csp.resourceDomains) ? csp.resourceDomains.filter(d => typeof d === 'string' && SAFE_ORIGIN_RE.test(d)) : [];
    return Object.freeze({
      resourceUri: uri,
      mimeType: SUPPORTED_MIME,
      csp: Object.freeze({
        connectDomains: Object.freeze(connectDomains),
        resourceDomains: Object.freeze(resourceDomains)
      })
    });
  }

  /**
   * Builds restrictive default CSP for sandboxed MCP App iframes per SEP-1865.
   * Blocks all network egress unless explicitly declared in approved _meta.ui.csp.
   */
  function buildContentSecurityPolicy(csp = {}) {
    const connect = Array.isArray(csp.connectDomains) && csp.connectDomains.length
      ? csp.connectDomains.filter(d => SAFE_ORIGIN_RE.test(d)).join(' ')
      : "'none'";
    const resources = Array.isArray(csp.resourceDomains) && csp.resourceDomains.length
      ? "'unsafe-inline' " + csp.resourceDomains.filter(d => SAFE_ORIGIN_RE.test(d)).join(' ')
      : "'unsafe-inline'";
    const imgSrc = Array.isArray(csp.resourceDomains) && csp.resourceDomains.length
      ? "data: " + csp.resourceDomains.filter(d => SAFE_ORIGIN_RE.test(d)).join(' ')
      : "data:";
    return [
      "default-src 'none'",
      "script-src 'unsafe-inline'",
      "style-src " + resources,
      "img-src " + imgSrc,
      "connect-src " + connect,
      "form-action 'none'",
      "base-uri 'none'",
      "frame-ancestors 'none'"
    ].join('; ');
  }

  /**
   * Injects CSP <meta> header into an HTML UI resource template without executing it in host DOM.
   */
  function wrapSandboxedHtml(rawHtml, csp) {
    const policy = buildContentSecurityPolicy(csp);
    const metaTag = '<meta http-equiv="Content-Security-Policy" content="' + esc(policy) + '">';
    const html = String(rawHtml || '');
    if (/<head[^>]*>/i.test(html)) {
      return html.replace(/<head[^>]*>/i, match => match + metaTag);
    }
    return '<!doctype html><html><head><meta charset="utf-8">' + metaTag + '<' + '/head><body>' + html + '<' + '/body><' + '/html>';
  }

  /**
   * Mounts an isolated SEP-1865 MCP App instance inside a sandboxed iframe.
   * Trust boundary guarantees:
   * - sandbox="allow-scripts" ONLY (no allow-same-origin, no allow-top-navigation)
   * - Auditable JSON-RPC 2.0 over postMessage
   * - All tools/call requests pass through host policy & approval gate
   * - Ephemeral instance: never serializes or clones unsupported external app state.
   */
  function mount(container, instance, options = {}) {
    if (!container || instance?.kind !== 'external_app_instance') {
      throw new TypeError('AthenaMcpAppHost.mount requires a container and an ExternalAppInstance.');
    }
    const controller = new AbortController();
    const { signal } = controller;
    let destroyed = false;
    let initialized = false;
    let frame = null;
    const auditLog = [];

    const shell = document.createElement('section');
    shell.className = 'asw-mcp-host';
    shell.dataset.trustBoundary = 'mcp_apps_host';
    shell.dataset.instanceId = instance.instanceId;
    shell.dataset.statePersistence = instance.statePersistence;

    const banner = document.createElement('div');
    banner.className = 'asw-mcp-boundary-bar';
    banner.innerHTML = '<span class="asw-boundary-badge">Sandboxed MCP App · SEP-1865</span>'
      + '<span class="asw-boundary-meta">' + esc(instance.server) + ' · ' + esc(instance.resourceUri) + ' · Ephemeral (unserialized)</span>';
    shell.append(banner);

    if (options.restoredWithoutLiveHtml) {
      const notice = document.createElement('div');
      notice.className = 'asw-mcp-ephemeral-notice';
      notice.innerHTML = '<h4>External MCP App state is not serialized across restarts</h4>'
        + '<p>Per SEP-1865 trust boundaries, Athena does not snapshot or clone third-party iframe memory. Re-invoke <code>'
        + esc(instance.tool || instance.resourceUri) + '</code> through the host policy gate to start a fresh instance.</p>';
      shell.append(notice);
      container.replaceChildren(shell);
      return Object.freeze({
        instance,
        isInitialized: () => false,
        getAuditLog: () => [...auditLog],
        sendToolInput: () => false,
        sendToolResult: () => false,
        destroy() { destroyed = true; controller.abort(); shell.remove(); }
      });
    }

    frame = document.createElement('iframe');
    frame.className = 'asw-mcp-iframe';
    frame.setAttribute('sandbox', 'allow-scripts');
    frame.setAttribute('referrerpolicy', 'no-referrer');
    frame.setAttribute('title', instance.title + ' (Sandboxed MCP App)');
    frame.style.width = '100%';
    frame.style.minHeight = '260px';
    frame.style.border = '0';
    frame.srcdoc = wrapSandboxedHtml(options.html || '<p>No UI resource HTML loaded.</p>', instance.cspPolicy);
    shell.append(frame);
    container.replaceChildren(shell);

    function postToView(message) {
      if (destroyed || !frame?.contentWindow) return false;
      frame.contentWindow.postMessage(message, '*');
      auditLog.push({ direction: 'host->view', method: message.method || 'response', id: message.id ?? null });
      return true;
    }

    function sendToolInput(args) {
      if (!initialized) return false;
      return postToView({
        jsonrpc: '2.0',
        method: 'ui/notifications/tool-input',
        params: { arguments: args && typeof args === 'object' ? args : {} }
      });
    }

    function sendToolResult(result) {
      if (!initialized) return false;
      return postToView({
        jsonrpc: '2.0',
        method: 'ui/notifications/tool-result',
        params: {
          content: Array.isArray(result?.content) ? result.content : [],
          ...(result?.structuredContent && typeof result.structuredContent === 'object' ? { structuredContent: result.structuredContent } : {}),
          isError: Boolean(result?.isError)
        }
      });
    }

    async function handleMessage(event) {
      if (destroyed || !frame || event.source !== frame.contentWindow) return;
      const msg = event.data;
      if (!msg || typeof msg !== 'object' || msg.jsonrpc !== '2.0' || typeof msg.method !== 'string') return;
      auditLog.push({ direction: 'view->host', method: msg.method, id: msg.id ?? null });

      const respond = (result) => {
        if (msg.id !== undefined) postToView({ jsonrpc: '2.0', id: msg.id, result });
      };
      const respondError = (code, message) => {
        if (msg.id !== undefined) postToView({ jsonrpc: '2.0', id: msg.id, error: { code, message } });
      };

      if (msg.method === 'ui/initialize') {
        respond({
          protocolVersion: SPEC_VERSION,
          hostInfo: { name: 'Athena Desktop', version: '0.2.0' },
          hostCapabilities: {
            openLinks: {},
            serverTools: { listChanged: false },
            logging: {}
          },
          hostContext: {
            theme: options.getTheme?.() || 'light',
            displayMode: options.displayMode || 'inline',
            availableDisplayModes: ['inline', 'fullscreen'],
            locale: 'en-US'
          }
        });
        return;
      }

      if (msg.method === 'ui/notifications/initialized') {
        initialized = true;
        if (options.initialToolInput) sendToolInput(options.initialToolInput);
        if (options.initialToolResult) sendToolResult(options.initialToolResult);
        options.onInitialized?.(instance);
        return;
      }

      if (!initialized) {
        respondError(-32002, 'MCP App must complete ui/initialize and ui/notifications/initialized before invoking host methods.');
        return;
      }

      if (msg.method === 'ui/notifications/size-changed') {
        const height = Number(msg.params?.height);
        if (Number.isFinite(height) && height >= 120 && height <= 2400) {
          frame.style.height = Math.round(height) + 'px';
        }
        return;
      }

      if (msg.method === 'tools/call') {
        const policy = window.AthenaSurfaceContract?.classifyAction('invoke_mcp_tool');
        if (!options.onToolCall || !policy?.requiresHostPolicy) {
          respondError(-32601, 'Tool calls require an active host policy and approval handler.');
          return;
        }
        try {
          const result = await options.onToolCall({
            instance,
            name: String(msg.params?.name || ''),
            arguments: msg.params?.arguments && typeof msg.params.arguments === 'object' ? msg.params.arguments : {}
          });
          respond(result);
        } catch (err) {
          respondError(-32001, err?.message || 'Host policy denied or failed tool call.');
        }
        return;
      }

      if (msg.method === 'ui/message') {
        if (!options.onUiMessage) { respondError(-32601, 'Host message bridge unavailable.'); return; }
        try {
          const res = await options.onUiMessage({ instance, params: msg.params || {} });
          respond(res || { accepted: true });
        } catch (err) {
          respondError(-32001, err?.message || 'Message rejected.');
        }
        return;
      }

      if (msg.method === 'ui/update-model-context') {
        options.onModelContext?.({ instance, params: msg.params || {} });
        respond({});
        return;
      }

      if (msg.method === 'ui/open-link') {
        const url = String(msg.params?.url || '');
        if (!/^https?:\/\//i.test(url)) {
          respondError(-32602, 'Only http(s) URLs may be opened via ui/open-link.');
          return;
        }
        if (options.onOpenLink) {
          await options.onOpenLink(url, instance);
          respond({});
        } else {
          respondError(-32601, 'Host link opener unavailable.');
        }
        return;
      }

      respondError(-32601, 'Unsupported SEP-1865 method: ' + msg.method);
    }

    window.addEventListener('message', handleMessage, { signal });

    return Object.freeze({
      instance,
      isInitialized: () => initialized,
      getAuditLog: () => [...auditLog],
      sendToolInput,
      sendToolResult,
      destroy() {
        if (destroyed) return;
        if (initialized && frame?.contentWindow) {
          try {
            frame.contentWindow.postMessage({ jsonrpc: '2.0', method: 'ui/resource-teardown', params: {} }, '*');
          } catch (_) { /* ignore */ }
        }
        destroyed = true;
        controller.abort();
        shell.remove();
      }
    });
  }

  window.AthenaMcpAppHost = Object.freeze({
    PROTOCOL_EXTENSION,
    SPEC_VERSION,
    SUPPORTED_MIME,
    advertiseCapabilities,
    resolveUiResource,
    buildContentSecurityPolicy,
    wrapSandboxedHtml,
    mount
  });
})();
