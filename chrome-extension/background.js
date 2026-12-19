const STORAGE_KEY = 'ragentsBrowserBridgeConfig';
const WATCHDOG_ALARM = 'ragents_ws_watchdog';
const EXT_VERSION = '0.1.0';

const DEFAULT_CONFIG = {
  serverUrl: '',
  browserId: '',
  deviceToken: '',
  deviceName: 'Chrome Browser',
  paused: false,
  engineMode: 'dom', // 'dom' | 'cdp'
  urlPolicyMode: 'blacklist', // 'blacklist' | 'whitelist'
  blacklistDomains: ['1password.com', '*.1password.com', 'bitwarden.com', '*.bitwarden.com'],
  whitelistDomains: [],
  allowLocalhost: false,
  allowEval: false,
  recentLogs: [],
};

const HARD_BLOCKED_HOSTS = new Set([
  '169.254.169.254',
  'metadata.google.internal',
  'metadata',
]);

let ws = null;
let wsState = 'disconnected'; // 'disconnected' | 'connecting' | 'connected'
let lastError = '';
let pingTimer = null;
let reconnectTimer = null;
let reconnectAttempt = 0;
let tabSyncTimer = null;
const attachedDebuggerTabs = new Set();

async function getConfig() {
  const res = await chrome.storage.local.get(STORAGE_KEY);
  return { ...DEFAULT_CONFIG, ...(res[STORAGE_KEY] || {}) };
}

async function saveConfig(patch) {
  const cur = await getConfig();
  const next = { ...cur, ...patch };
  await chrome.storage.local.set({ [STORAGE_KEY]: next });
  await updateBadge(next);
  return next;
}

async function appendLog(entry) {
  const cur = await getConfig();
  const logs = Array.isArray(cur.recentLogs) ? cur.recentLogs : [];
  logs.unshift({
    ts: new Date().toISOString(),
    ...entry,
  });
  if (logs.length > 30) logs.length = 30;
  await saveConfig({ recentLogs: logs });
}

async function updateBadge(cfgOpt) {
  const cfg = cfgOpt || (await getConfig());
  if (!cfg.deviceToken || !cfg.serverUrl) {
    await chrome.action.setBadgeText({ text: '' });
    return;
  }
  if (cfg.paused) {
    await chrome.action.setBadgeText({ text: 'PAUSE' });
    await chrome.action.setBadgeBackgroundColor({ color: '#d97706' });
    return;
  }
  if (wsState === 'connected') {
    await chrome.action.setBadgeText({ text: 'ON' });
    await chrome.action.setBadgeBackgroundColor({ color: '#059669' });
  } else if (wsState === 'connecting') {
    await chrome.action.setBadgeText({ text: '...' });
    await chrome.action.setBadgeBackgroundColor({ color: '#0284c7' });
  } else {
    await chrome.action.setBadgeText({ text: 'OFF' });
    await chrome.action.setBadgeBackgroundColor({ color: '#dc2626' });
  }
}

function normalizeServerOrigin(raw) {
  const trimmed = String(raw || '').trim().replace(/\/+$/, '');
  if (!trimmed) return '';
  if (!/^https?:\/\//i.test(trimmed)) {
    return `https://${trimmed}`;
  }
  return trimmed;
}

function toWsUrl(serverUrl, deviceToken) {
  const origin = normalizeServerOrigin(serverUrl);
  const wsBase = origin.replace(/^http:\/\//i, 'ws://').replace(/^https:\/\//i, 'wss://');
  return `${wsBase}/api/v1/ext/browser_bridge/client/ws?token=${encodeURIComponent(deviceToken)}`;
}

function matchDomain(pattern, hostname) {
  const p = String(pattern || '').trim().toLowerCase();
  const h = String(hostname || '').trim().toLowerCase();
  if (!p || !h) return false;
  if (p === '*') return true;
  if (p.startsWith('*.')) {
    const suffix = p.slice(2);
    return h === suffix || h.endsWith(`.${suffix}`);
  }
  return h === p;
}

function isLocalhostHost(hostname) {
  const h = String(hostname || '').toLowerCase();
  return (
    h === 'localhost' ||
    h === '127.0.0.1' ||
    h === '[::1]' ||
    h === '::1' ||
    h === '0.0.0.0' ||
    h.endsWith('.local')
  );
}

function checkUrlAllowed(rawUrl, cfg) {
  if (!rawUrl || typeof rawUrl !== 'string') {
    return { allowed: false, reason: 'Empty URL' };
  }
  let parsed;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return { allowed: false, reason: `Invalid URL: ${rawUrl}` };
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    return {
      allowed: false,
      reason: `Blocked restricted URL scheme '${parsed.protocol}'`,
    };
  }
  const host = parsed.hostname.toLowerCase();
  if (HARD_BLOCKED_HOSTS.has(host)) {
    return { allowed: false, reason: `Blocked restricted metadata host '${host}'` };
  }
  if (isLocalhostHost(host) && !cfg.allowLocalhost) {
    return {
      allowed: false,
      reason: `Localhost access ('${host}') is disabled in extension security settings`,
    };
  }

  if (cfg.urlPolicyMode === 'whitelist') {
    const list = Array.isArray(cfg.whitelistDomains) ? cfg.whitelistDomains : [];
    const ok = list.some((rule) => matchDomain(rule, host));
    if (!ok) {
      return {
        allowed: false,
        reason: `Domain '${host}' is not in your extension whitelist`,
      };
    }
  } else {
    const list = Array.isArray(cfg.blacklistDomains) ? cfg.blacklistDomains : [];
    if (list.some((rule) => matchDomain(rule, host))) {
      return {
        allowed: false,
        reason: `Domain '${host}' is blocked by your extension blacklist`,
      };
    }
  }
  return { allowed: true };
}

function summarizeTab(t) {
  return {
    tab_id: t.id,
    window_id: t.windowId,
    title: t.title || '',
    url: t.url || '',
    active: Boolean(t.active),
  };
}

async function getTabsSnapshot() {
  const all = await chrome.tabs.query({});
  const normalTabs = all.filter((t) => typeof t.id === 'number');
  const activeFocused = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  const activeTab = activeFocused[0] || normalTabs.find((t) => t.active) || normalTabs[0] || null;
  return {
    active_tab: activeTab ? summarizeTab(activeTab) : null,
    tabs: normalTabs.slice(0, 50).map(summarizeTab),
  };
}

function sendWs(obj) {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify(obj));
    return true;
  }
  return false;
}

async function pushStateUpdate() {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  const cfg = await getConfig();
  const snap = await getTabsSnapshot();
  sendWs({
    type: 'state_update',
    paused: cfg.paused,
    engine_mode: cfg.engineMode,
    active_tab: snap.active_tab,
    tabs: snap.tabs,
  });
}

function scheduleTabSync() {
  if (tabSyncTimer) clearTimeout(tabSyncTimer);
  tabSyncTimer = setTimeout(() => {
    tabSyncTimer = null;
    pushStateUpdate().catch(() => {});
  }, 250);
}

function cleanupSocketTimers() {
  if (pingTimer) {
    clearInterval(pingTimer);
    pingTimer = null;
  }
  if (reconnectTimer) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
}

function scheduleReconnect() {
  if (reconnectTimer) return;
  const delay = Math.min(15000, 1000 * Math.pow(2, Math.min(reconnectAttempt, 4)));
  reconnectAttempt += 1;
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    ensureConnected().catch(() => {});
  }, delay);
}

async function ensureConnected(forceRestart = false) {
  const cfg = await getConfig();
  if (!cfg.serverUrl || !cfg.deviceToken) {
    wsState = 'disconnected';
    await updateBadge(cfg);
    return;
  }
  if (!forceRestart && ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) {
    return;
  }
  if (ws) {
    try {
      ws.close();
    } catch {}
    ws = null;
  }
  cleanupSocketTimers();

  wsState = 'connecting';
  lastError = '';
  await updateBadge(cfg);

  const url = toWsUrl(cfg.serverUrl, cfg.deviceToken);
  let sock;
  try {
    sock = new WebSocket(url);
  } catch (err) {
    wsState = 'disconnected';
    lastError = err?.message || String(err);
    await updateBadge(cfg);
    scheduleReconnect();
    return;
  }
  ws = sock;

  sock.addEventListener('open', async () => {
    if (ws !== sock) return;
    wsState = 'connected';
    reconnectAttempt = 0;
    lastError = '';
    const latestCfg = await getConfig();
    await updateBadge(latestCfg);
    const snap = await getTabsSnapshot();
    sendWs({
      type: 'hello',
      device_name: latestCfg.deviceName,
      driver_type: 'chrome_extension',
      engine_mode: latestCfg.engineMode,
      paused: latestCfg.paused,
      version: EXT_VERSION,
      active_tab: snap.active_tab,
      tabs: snap.tabs,
    });
    pingTimer = setInterval(() => {
      sendWs({ type: 'ping', ts: Date.now() });
    }, 20000);
  });

  sock.addEventListener('message', async (ev) => {
    if (ws !== sock) return;
    let msg;
    try {
      msg = JSON.parse(String(ev.data));
    } catch {
      return;
    }
    if (msg.type === 'exec_command') {
      await handleExecCommand(msg);
    }
  });

  sock.addEventListener('close', async (ev) => {
    if (ws !== sock) return;
    ws = null;
    wsState = 'disconnected';
    cleanupSocketTimers();
    if (ev.code === 1008 || ev.code === 4401) {
      lastError = 'Device token rejected; please re-pair.';
    } else if (ev.reason) {
      lastError = ev.reason;
    }
    await updateBadge();
    const cur = await getConfig();
    if (cur.deviceToken && cur.serverUrl) {
      scheduleReconnect();
    }
  });

  sock.addEventListener('error', async () => {
    if (ws !== sock) return;
    lastError = 'WebSocket connection error';
    await updateBadge();
  });
}

async function resolveTargetTab(tabIdOpt) {
  if (tabIdOpt !== undefined && tabIdOpt !== null) {
    const id = Number(tabIdOpt);
    if (!Number.isInteger(id)) throw new Error(`Invalid tab_id: ${tabIdOpt}`);
    return await chrome.tabs.get(id);
  }
  const activeFocused = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  if (activeFocused[0]) return activeFocused[0];
  const anyActive = await chrome.tabs.query({ active: true });
  if (anyActive[0]) return anyActive[0];
  throw new Error('No open Chrome tab found');
}

async function waitForTabLoad(tabId, waitUntil = 'load', timeoutMs = 30000) {
  const desired = waitUntil === 'interactive' ? 'loading' : 'complete';
  const cur = await chrome.tabs.get(tabId);
  if (cur.status === 'complete') return cur;

  return await new Promise((resolve) => {
    let settled = false;
    const done = async () => {
      if (settled) return;
      settled = true;
      chrome.tabs.onUpdated.removeListener(listener);
      clearTimeout(timer);
      try {
        resolve(await chrome.tabs.get(tabId));
      } catch {
        resolve(cur);
      }
    };
    const listener = (updatedId, info) => {
      if (updatedId === tabId && (info.status === 'complete' || (desired === 'loading' && info.status === 'loading'))) {
        done();
      }
    };
    chrome.tabs.onUpdated.addListener(listener);
    const timer = setTimeout(done, Math.min(timeoutMs, 30000));
  });
}

async function ensureDebuggerAttached(tabId) {
  if (attachedDebuggerTabs.has(tabId)) return;
  await chrome.debugger.attach({ tabId }, '1.3');
  attachedDebuggerTabs.add(tabId);
}

async function detachAllDebuggers() {
  for (const tid of Array.from(attachedDebuggerTabs)) {
    attachedDebuggerTabs.delete(tid);
    try {
      await chrome.debugger.detach({ tabId: tid });
    } catch {}
  }
}

async function showAgentOverlay(tabId, agentName) {
  try {
    await chrome.scripting.executeScript({
      target: { tabId },
      func: (label) => {
        const HOST_ID = '__ragents_browser_overlay_host';
        let host = document.getElementById(HOST_ID);
        if (!host) {
          host = document.createElement('div');
          host.id = HOST_ID;
          host.setAttribute('data-ragents-overlay', '1');
          host.style.cssText = 'position:fixed;top:12px;right:12px;z-index:2147483647;pointer-events:auto;';
          const shadow = host.attachShadow({ mode: 'open' });
          shadow.innerHTML = `
            <style>
              .pill{display:flex;align-items:center;gap:8px;padding:6px 10px;border-radius:999px;background:rgba(15,23,42,0.88);color:#f8fafc;font:500 12px/1.2 -apple-system,BlinkMacSystemFont,sans-serif;box-shadow:0 4px 16px rgba(0,0,0,0.25);backdrop-filter:blur(8px);border:1px solid rgba(255,255,255,0.14)}
              .dot{width:7px;height:7px;border-radius:50%;background:#10b981}
              button{border:none;background:rgba(245,158,11,0.22);color:#fcd34d;border-radius:999px;padding:3px 8px;font:600 11px/1.2 -apple-system,sans-serif;cursor:pointer}
              button:hover{background:rgba(245,158,11,0.38)}
            </style>
            <div class="pill">
              <span class="dot"></span>
              <span id="msg"></span>
              <button id="pause" type="button">暂停</button>
            </div>
          `;
          shadow.getElementById('pause').addEventListener('click', () => {
            chrome.runtime.sendMessage({ type: 'pause_from_page' }).catch(() => {});
            host.remove();
          });
          (document.documentElement || document.body).appendChild(host);
        }
        const msgEl = host.shadowRoot?.getElementById('msg');
        if (msgEl) msgEl.textContent = `@${label} 正在操作此页`;
        clearTimeout(window.__ragentsOverlayTimer);
        window.__ragentsOverlayTimer = setTimeout(() => {
          document.getElementById(HOST_ID)?.remove();
        }, 12000);
      },
      args: [agentName || 'Agent'],
    });
  } catch {
    // Best-effort visual pill only
  }
}

async function encodeImageToWebpBase64(blob, detail) {
  const tierMap = {
    thumbnail: { maxDim: 512, quality: 0.65 },
    preview: { maxDim: 1280, quality: 0.78 },
    detailed: { maxDim: 2048, quality: 0.90 },
    original: { maxDim: 0, quality: 0.95 },
  };
  const tier = tierMap[detail] || tierMap.preview;
  const bitmap = await createImageBitmap(blob);
  try {
    let w = bitmap.width;
    let h = bitmap.height;
    if (tier.maxDim > 0 && Math.max(w, h) > tier.maxDim) {
      const scale = tier.maxDim / Math.max(w, h);
      w = Math.max(1, Math.round(w * scale));
      h = Math.max(1, Math.round(h * scale));
    }
    const canvas = new OffscreenCanvas(w, h);
    const ctx = canvas.getContext('2d');
    ctx.drawImage(bitmap, 0, 0, w, h);
    const webpBlob = await canvas.convertToBlob({ type: 'image/webp', quality: tier.quality });
    const ab = await webpBlob.arrayBuffer();
    const bytes = new Uint8Array(ab);
    let binary = '';
    const chunkSize = 0x8000;
    for (let i = 0; i < bytes.length; i += chunkSize) {
      binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
    }
    return {
      mime_type: 'image/webp',
      data_base64: btoa(binary),
      width: w,
      height: h,
      byte_len: bytes.length,
    };
  } finally {
    bitmap.close();
  }
}

async function execTabsAction(params, cfg) {
  const action = params.action || 'list';
  if (action === 'list') {
    const snap = await getTabsSnapshot();
    return snap;
  }
  if (action === 'open') {
    const url = params.url || 'https://www.google.com';
    const check = checkUrlAllowed(url, cfg);
    if (!check.allowed) throw new Error(check.reason);
    const tab = await chrome.tabs.create({ url, active: true });
    await waitForTabLoad(tab.id, 'load', 20000);
    const fresh = await chrome.tabs.get(tab.id);
    return { tab: summarizeTab(fresh) };
  }
  if (action === 'switch') {
    const tab = await resolveTargetTab(params.tab_id);
    await chrome.tabs.update(tab.id, { active: true });
    await chrome.windows.update(tab.windowId, { focused: true });
    return { tab: summarizeTab(await chrome.tabs.get(tab.id)) };
  }
  if (action === 'close') {
    const tab = await resolveTargetTab(params.tab_id);
    await chrome.tabs.remove(tab.id);
    attachedDebuggerTabs.delete(tab.id);
    return { closed_tab_id: tab.id };
  }
  throw new Error(`Unsupported tabs action: ${action}`);
}

async function execNavigateAction(params, cfg, agentName) {
  const action = params.action || 'goto';
  const waitUntil = params.wait_until || 'load';
  const tab = await resolveTargetTab(params.tab_id);

  let waitPromise = null;
  let cancelWait = null;
  const setupWait = () => {
    let settled = false;
    let timer = null;
    let listener = null;
    waitPromise = new Promise((resolve) => {
      const done = async () => {
        if (settled) return;
        settled = true;
        if (listener) chrome.tabs.onUpdated.removeListener(listener);
        if (timer) clearTimeout(timer);
        try {
          resolve(await chrome.tabs.get(tab.id));
        } catch {
          resolve(tab);
        }
      };
      cancelWait = done;
      listener = (updatedId, info) => {
        if (
          updatedId === tab.id &&
          (info.status === 'complete' || (waitUntil === 'interactive' && info.status === 'loading'))
        ) {
          done();
        }
      };
      chrome.tabs.onUpdated.addListener(listener);
      timer = setTimeout(done, 25000);
    });
  };

  if (action === 'goto') {
    const url = params.url;
    const check = checkUrlAllowed(url, cfg);
    if (!check.allowed) throw new Error(check.reason);
    setupWait();
    try {
      await chrome.tabs.update(tab.id, { url });
    } catch (e) {
      cancelWait?.();
      throw e;
    }
  } else {
    const check = checkUrlAllowed(tab.url, cfg);
    if (!check.allowed) throw new Error(check.reason);
    setupWait();
    try {
      if (action === 'back') await chrome.tabs.goBack(tab.id);
      else if (action === 'forward') await chrome.tabs.goForward(tab.id);
      else if (action === 'reload') await chrome.tabs.reload(tab.id);
      else throw new Error(`Unsupported navigate action: ${action}`);
    } catch (e) {
      cancelWait?.();
      throw e;
    }
  }

  // Fallback for hash-only / instant same-document navigation that never fires status='complete'
  const quickCheck = await chrome.tabs.get(tab.id).catch(() => tab);
  if (action === 'goto' && quickCheck.url === params.url && quickCheck.status === 'complete') {
    cancelWait?.();
  }

  const fresh = await waitPromise;
  const postCheck = checkUrlAllowed(fresh.url, cfg);
  if (postCheck.allowed) {
    await showAgentOverlay(fresh.id, agentName);
  }
  return {
    tab_id: fresh.id,
    url: fresh.url || '',
    title: fresh.title || '',
    status: fresh.status || 'complete',
  };
}

async function execSnapshotAction(params, cfg, agentName) {
  const tab = await resolveTargetTab(params.tab_id);
  const check = checkUrlAllowed(tab.url, cfg);
  if (!check.allowed) throw new Error(check.reason);
  await showAgentOverlay(tab.id, agentName);

  const interactiveOnly = Boolean(params.interactive_only);
  const scopeSelector = params.scope_selector || '';
  const maxChars = Math.min(Math.max(Number(params.max_chars) || 16000, 1000), 64000);

  const [{ result }] = await chrome.scripting.executeScript({
    target: { tabId: tab.id },
    func: (opts) => {
      const refs = new Map();
      window.__ragentsBrowserRefs = refs;

      const rootEl = opts.scopeSelector
        ? document.querySelector(opts.scopeSelector)
        : document.body || document.documentElement;
      if (!rootEl) {
        return { ok: false, error: `scope_selector not found: ${opts.scopeSelector}` };
      }

      const isVisible = (el) => {
        if (!el || el.nodeType !== 1) return false;
        if (el.getAttribute('data-ragents-overlay') === '1') return false;
        const style = window.getComputedStyle(el);
        if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') {
          return false;
        }
        const rect = el.getBoundingClientRect();
        if (rect.width === 0 && rect.height === 0 && el.tagName !== 'OPTION') {
          return false;
        }
        return true;
      };

      const INTERACTIVE_TAGS = new Set(['A', 'BUTTON', 'INPUT', 'TEXTAREA', 'SELECT', 'SUMMARY']);
      const INTERACTIVE_ROLES = new Set([
        'button', 'link', 'textbox', 'searchbox', 'checkbox', 'radio',
        'combobox', 'listbox', 'option', 'menuitem', 'tab', 'switch',
      ]);

      const isInteractive = (el) => {
        const tag = el.tagName;
        if (INTERACTIVE_TAGS.has(tag)) {
          if (tag === 'INPUT' && el.type === 'hidden') return false;
          if (tag === 'A' && !el.hasAttribute('href') && !el.onclick) return false;
          return true;
        }
        const role = (el.getAttribute('role') || '').toLowerCase();
        if (INTERACTIVE_ROLES.has(role)) return true;
        if (el.isContentEditable) return true;
        const ti = el.getAttribute('tabindex');
        if (ti !== null && ti !== '-1') return true;
        return false;
      };

      const getLabel = (el) => {
        const aria = el.getAttribute('aria-label');
        if (aria && aria.trim()) return aria.trim();
        if (el.id) {
          const lbl = document.querySelector(`label[for="${CSS.escape(el.id)}"]`);
          if (lbl && lbl.innerText.trim()) return lbl.innerText.trim();
        }
        const ph = el.getAttribute('placeholder');
        if (ph && ph.trim()) return ph.trim();
        const title = el.getAttribute('title');
        if (title && title.trim()) return title.trim();
        const alt = el.getAttribute('alt');
        if (alt && alt.trim()) return alt.trim();
        const txt = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
        return txt.slice(0, 80);
      };

      const items = [];
      let seq = 0;

      const walk = (node) => {
        if (!node || node.nodeType !== 1) return;
        if (!isVisible(node)) return;

        if (isInteractive(node) && items.length < 350) {
          seq += 1;
          const ref = `@e${seq}`;
          refs.set(ref, node);
          const tag = node.tagName.toLowerCase();
          const role = (node.getAttribute('role') || '').toLowerCase();
          const kind =
            role ||
            (tag === 'a'
              ? 'link'
              : tag === 'input'
              ? `input:${(node.type || 'text').toLowerCase()}`
              : tag);
          const label = getLabel(node);
          const attrs = [];
          if (node.disabled) attrs.push('disabled');
          if (tag === 'input' || tag === 'textarea' || tag === 'select') {
            if (node.type === 'password') {
              attrs.push('value="***"');
            } else if (node.type === 'checkbox' || node.type === 'radio') {
              attrs.push(`checked=${Boolean(node.checked)}`);
            } else if (node.value) {
              attrs.push(`value="${String(node.value).slice(0, 60).replace(/"/g, '\\"')}"`);
            }
          }
          if (tag === 'a' && node.href) {
            attrs.push(`href="${String(node.href).slice(0, 100)}"`);
          }
          items.push(`${ref} [${kind}] "${label.replace(/"/g, '\\"')}"${attrs.length ? ' ' + attrs.join(' ') : ''}`);
        }

        if (node.shadowRoot) {
          for (const ch of node.shadowRoot.children) walk(ch);
        }
        for (const ch of node.children) walk(ch);
      };

      walk(rootEl);

      let header = `URL: ${location.href}\nTitle: ${document.title}\n\n[Interactive Elements (${items.length})]\n${items.join('\n')}`;
      if (!opts.interactiveOnly && header.length < opts.maxChars) {
        const rawText = (rootEl.innerText || '')
          .replace(/\n{3,}/g, '\n\n')
          .trim();
        const remain = Math.max(0, opts.maxChars - header.length - 40);
        if (remain > 100 && rawText) {
          const excerpt = rawText.length > remain ? rawText.slice(0, remain) + '\n...(truncated)' : rawText;
          header += `\n\n[Page Text Excerpt]\n${excerpt}`;
        }
      }
      if (header.length > opts.maxChars) {
        header = header.slice(0, opts.maxChars) + '\n...(truncated)';
      }
      return {
        ok: true,
        url: location.href,
        title: document.title,
        element_count: items.length,
        snapshot_text: header,
      };
    },
    args: [{ interactiveOnly, scopeSelector, maxChars }],
  });

  if (!result || !result.ok) {
    throw new Error(result?.error || 'Snapshot failed');
  }
  return result;
}

async function execActAction(params, cfg, agentName) {
  const tab = await resolveTargetTab(params.tab_id);
  const check = checkUrlAllowed(tab.url, cfg);
  if (!check.allowed) throw new Error(check.reason);
  await showAgentOverlay(tab.id, agentName);

  const action = params.action;
  if (!action) throw new Error('act requires action');

  if (cfg.engineMode === 'cdp') {
    await ensureDebuggerAttached(tab.id);
    if (action === 'scroll') {
      const dy = Number(params.delta_y ?? 500);
      await chrome.scripting.executeScript({
        target: { tabId: tab.id },
        func: (delta) => window.scrollBy({ top: delta, behavior: 'instant' }),
        args: [dy],
      });
      return { action: 'scroll', delta_y: dy, url: tab.url };
    }
    if (action === 'press') {
      const key = params.key || 'Enter';
      await chrome.debugger.sendCommand({ tabId: tab.id }, 'Input.dispatchKeyEvent', {
        type: 'keyDown',
        key,
      });
      await chrome.debugger.sendCommand({ tabId: tab.id }, 'Input.dispatchKeyEvent', {
        type: 'keyUp',
        key,
      });
      return { action: 'press', key, engine: 'cdp', url: tab.url };
    }

    const [{ result: locate }] = await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      func: (refArg, selArg) => {
        let el = null;
        if (refArg) {
          const norm = refArg.startsWith('@') ? refArg : `@${refArg}`;
          el = window.__ragentsBrowserRefs?.get(norm) || null;
        } else if (selArg) {
          el = document.querySelector(selArg);
        }
        if (!el || !el.isConnected) {
          return { ok: false, error: `Element not found or detached (${refArg || selArg})` };
        }
        el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
        const rect = el.getBoundingClientRect();
        return {
          ok: true,
          x: rect.left + rect.width / 2,
          y: rect.top + rect.height / 2,
          tag: el.tagName.toLowerCase(),
          type: (el.type || '').toLowerCase(),
        };
      },
      args: [params.ref || null, params.selector || null],
    });
    if (!locate || !locate.ok) throw new Error(locate?.error || 'Target element not found');

    if (action === 'hover' || action === 'click' || action === 'fill' || action === 'type') {
      await chrome.debugger.sendCommand({ tabId: tab.id }, 'Input.dispatchMouseEvent', {
        type: 'mouseMoved',
        x: locate.x,
        y: locate.y,
      });
    }
    if (action === 'click' || action === 'fill' || action === 'type') {
      await chrome.debugger.sendCommand({ tabId: tab.id }, 'Input.dispatchMouseEvent', {
        type: 'mousePressed',
        x: locate.x,
        y: locate.y,
        button: 'left',
        clickCount: 1,
      });
      await chrome.debugger.sendCommand({ tabId: tab.id }, 'Input.dispatchMouseEvent', {
        type: 'mouseReleased',
        x: locate.x,
        y: locate.y,
        button: 'left',
        clickCount: 1,
      });
    }
    if (action === 'fill') {
      await chrome.scripting.executeScript({
        target: { tabId: tab.id },
        func: (refArg, selArg) => {
          const norm = refArg ? (refArg.startsWith('@') ? refArg : `@${refArg}`) : null;
          const el = norm ? window.__ragentsBrowserRefs?.get(norm) : document.querySelector(selArg);
          if (el && 'value' in el) el.value = '';
          else if (el && el.isContentEditable) el.textContent = '';
        },
        args: [params.ref || null, params.selector || null],
      });
      await chrome.debugger.sendCommand({ tabId: tab.id }, 'Input.insertText', {
        text: String(params.value ?? ''),
      });
    } else if (action === 'type') {
      await chrome.debugger.sendCommand({ tabId: tab.id }, 'Input.insertText', {
        text: String(params.value ?? ''),
      });
    } else if (action === 'select') {
      await chrome.scripting.executeScript({
        target: { tabId: tab.id },
        func: (refArg, selArg, val) => {
          const norm = refArg ? (refArg.startsWith('@') ? refArg : `@${refArg}`) : null;
          const el = norm ? window.__ragentsBrowserRefs?.get(norm) : document.querySelector(selArg);
          if (!el) throw new Error('Select element not found');
          el.value = val;
          el.dispatchEvent(new Event('input', { bubbles: true }));
          el.dispatchEvent(new Event('change', { bubbles: true }));
        },
        args: [params.ref || null, params.selector || null, String(params.value ?? '')],
      });
    }

    await new Promise((r) => setTimeout(r, 150));
    const afterTab = await chrome.tabs.get(tab.id);
    return {
      ok: true,
      action,
      engine: 'cdp',
      url: afterTab.url || '',
      title: afterTab.title || '',
    };
  }

  // Lightweight DOM Scripting Mode
  const [{ result }] = await chrome.scripting.executeScript({
    target: { tabId: tab.id },
    func: (p) => {
      if (p.action === 'scroll') {
        const dy = Number(p.delta_y ?? 500);
        if (p.ref || p.selector) {
          const norm = p.ref ? (p.ref.startsWith('@') ? p.ref : `@${p.ref}`) : null;
          const el = norm ? window.__ragentsBrowserRefs?.get(norm) : document.querySelector(p.selector);
          if (el && el.isConnected) {
            el.scrollBy({ top: dy, behavior: 'instant' });
            return { ok: true, action: 'scroll', delta_y: dy };
          }
        }
        window.scrollBy({ top: dy, behavior: 'instant' });
        return { ok: true, action: 'scroll', delta_y: dy };
      }

      if (p.action === 'press') {
        const target = document.activeElement || document.body;
        const key = p.key || 'Enter';
        for (const type of ['keydown', 'keypress', 'keyup']) {
          target.dispatchEvent(new KeyboardEvent(type, { key, bubbles: true, cancelable: true }));
        }
        if (key === 'Enter' && target.form && typeof target.form.requestSubmit === 'function') {
          target.form.requestSubmit();
        }
        return { ok: true, action: 'press', key };
      }

      let el = null;
      if (p.ref) {
        const norm = p.ref.startsWith('@') ? p.ref : `@${p.ref}`;
        el = window.__ragentsBrowserRefs?.get(norm) || null;
      } else if (p.selector) {
        el = document.querySelector(p.selector);
      }
      if (!el || !el.isConnected) {
        return {
          ok: false,
          error: `Element not found or detached (${p.ref || p.selector}); call browser_snapshot again`,
        };
      }

      el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
      const rect = el.getBoundingClientRect();
      const cx = rect.left + rect.width / 2;
      const cy = rect.top + rect.height / 2;

      if (p.action === 'hover') {
        el.dispatchEvent(new MouseEvent('mouseover', { bubbles: true, clientX: cx, clientY: cy }));
        el.dispatchEvent(new MouseEvent('mouseenter', { bubbles: false, clientX: cx, clientY: cy }));
        return { ok: true, action: 'hover' };
      }

      if (p.action === 'click') {
        el.focus?.();
        el.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true, clientX: cx, clientY: cy }));
        el.dispatchEvent(new MouseEvent('mouseup', { bubbles: true, cancelable: true, clientX: cx, clientY: cy }));
        el.click();
        return { ok: true, action: 'click', tag: el.tagName.toLowerCase() };
      }

      if (p.action === 'fill' || p.action === 'type') {
        const val = String(p.value ?? '');
        el.focus?.();
        if (el.isContentEditable) {
          el.textContent = p.action === 'fill' ? val : (el.textContent || '') + val;
          el.dispatchEvent(new InputEvent('input', { bubbles: true, data: val }));
        } else {
          const nextVal = p.action === 'fill' ? val : String(el.value || '') + val;
          const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
          const desc = Object.getOwnPropertyDescriptor(proto, 'value');
          if (desc?.set) desc.set.call(el, nextVal);
          else el.value = nextVal;
          el.dispatchEvent(new Event('input', { bubbles: true }));
          el.dispatchEvent(new Event('change', { bubbles: true }));
        }
        return { ok: true, action: p.action };
      }

      if (p.action === 'select') {
        const val = String(p.value ?? '');
        el.value = val;
        el.dispatchEvent(new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        return { ok: true, action: 'select', value: val };
      }

      return { ok: false, error: `Unsupported act action: ${p.action}` };
    },
    args: [params],
  });

  if (!result || !result.ok) {
    throw new Error(result?.error || 'act failed');
  }
  await new Promise((r) => setTimeout(r, 150));
  const afterTab = await chrome.tabs.get(tab.id);
  return {
    ...result,
    engine: 'dom',
    url: afterTab.url || '',
    title: afterTab.title || '',
  };
}

async function execWaitAction(params, cfg) {
  const tab = await resolveTargetTab(params.tab_id);
  const check = checkUrlAllowed(tab.url, cfg);
  if (!check.allowed) throw new Error(check.reason);

  const condition = params.condition || 'idle';
  const value = String(params.value || '');
  const timeoutMs = Math.min(Math.max(Number(params.timeout_ms) || 10000, 200), 60000);

  if (condition === 'idle') {
    await new Promise((r) => setTimeout(r, Math.min(timeoutMs, 10000)));
    const fresh = await chrome.tabs.get(tab.id);
    return { matched: true, condition, url: fresh.url || '' };
  }

  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const fresh = await chrome.tabs.get(tab.id);
    if (condition === 'url_contains') {
      if ((fresh.url || '').includes(value)) {
        return { matched: true, condition, url: fresh.url || '' };
      }
    } else {
      const [{ result }] = await chrome.scripting.executeScript({
        target: { tabId: tab.id },
        func: (cond, val) => {
          if (cond === 'selector') return Boolean(document.querySelector(val));
          if (cond === 'text') return (document.body?.innerText || '').includes(val);
          return false;
        },
        args: [condition, value],
      });
      if (result) {
        return { matched: true, condition, value, url: fresh.url || '' };
      }
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`wait(${condition}=${value}) timed out after ${timeoutMs}ms`);
}

async function execScreenshotAction(params, cfg, agentName) {
  const tab = await resolveTargetTab(params.tab_id);
  const check = checkUrlAllowed(tab.url, cfg);
  if (!check.allowed) throw new Error(check.reason);
  await showAgentOverlay(tab.id, agentName);

  const detail = params.detail || 'preview';
  let pngBlob;

  if (cfg.engineMode === 'cdp') {
    await ensureDebuggerAttached(tab.id);
    const shot = await chrome.debugger.sendCommand({ tabId: tab.id }, 'Page.captureScreenshot', {
      format: 'png',
      captureBeyondViewport: Boolean(params.full_page),
    });
    const binStr = atob(shot.data);
    const bytes = new Uint8Array(binStr.length);
    for (let i = 0; i < binStr.length; i++) bytes[i] = binStr.charCodeAt(i);
    pngBlob = new Blob([bytes], { type: 'image/png' });
  } else {
    if (!tab.active) {
      await chrome.tabs.update(tab.id, { active: true });
      await new Promise((r) => setTimeout(r, 120));
    }
    const dataUrl = await chrome.tabs.captureVisibleTab(tab.windowId, { format: 'png' });
    const resp = await fetch(dataUrl);
    pngBlob = await resp.blob();
  }

  const encoded = await encodeImageToWebpBase64(pngBlob, detail);
  return {
    ...encoded,
    detail,
    url: tab.url || '',
    title: tab.title || '',
  };
}

async function execReadPageAction(params, cfg, agentName) {
  const tab = await resolveTargetTab(params.tab_id);
  const check = checkUrlAllowed(tab.url, cfg);
  if (!check.allowed) throw new Error(check.reason);
  await showAgentOverlay(tab.id, agentName);

  const offset = Math.max(0, Number(params.offset) || 0);
  const maxChars = Math.min(Math.max(Number(params.max_chars) || 16000, 500), 64000);

  const [{ result }] = await chrome.scripting.executeScript({
    target: { tabId: tab.id },
    func: (off, lim) => {
      const full = (document.body?.innerText || '').trim();
      const slice = full.slice(off, off + lim);
      return {
        url: location.href,
        title: document.title,
        offset: off,
        total_chars: full.length,
        has_more: off + slice.length < full.length,
        text: slice,
      };
    },
    args: [offset, maxChars],
  });
  return result;
}

async function execEvalAction(params, cfg, agentName) {
  if (!cfg.allowEval) {
    throw new Error('browser_eval is disabled in your local Chrome extension security settings');
  }
  const tab = await resolveTargetTab(params.tab_id);
  const check = checkUrlAllowed(tab.url, cfg);
  if (!check.allowed) throw new Error(check.reason);
  await showAgentOverlay(tab.id, agentName);

  const script = String(params.script || '');
  if (!script.trim()) throw new Error('script is required');

  const [{ result }] = await chrome.scripting.executeScript({
    target: { tabId: tab.id },
    world: 'MAIN',
    func: (code) => {
      try {
        const out = (0, eval)(code);
        return { ok: true, value: out === undefined ? null : JSON.parse(JSON.stringify(out)) };
      } catch (err) {
        return { ok: false, error: err?.message || String(err) };
      }
    },
    args: [script],
  });
  if (!result?.ok) throw new Error(result?.error || 'eval failed');
  return { value: result.value, url: tab.url || '' };
}

async function handleExecCommand(msg) {
  const { cmd_id, agent_name, action, params = {} } = msg;
  const cfg = await getConfig();

  if (cfg.paused) {
    sendWs({
      type: 'command_result',
      cmd_id,
      ok: false,
      error: 'BrowserPausedByUser: 用户已在 Chrome 扩展中暂停接管',
    });
    return;
  }

  let ok = false;
  let result = null;
  let error = null;
  let targetUrl = params.url || null;

  try {
    switch (action) {
      case 'tabs':
        result = await execTabsAction(params, cfg);
        break;
      case 'navigate':
        result = await execNavigateAction(params, cfg, agent_name);
        break;
      case 'snapshot':
        result = await execSnapshotAction(params, cfg, agent_name);
        break;
      case 'act':
        result = await execActAction(params, cfg, agent_name);
        break;
      case 'wait':
        result = await execWaitAction(params, cfg);
        break;
      case 'screenshot':
        result = await execScreenshotAction(params, cfg, agent_name);
        break;
      case 'read_page':
        result = await execReadPageAction(params, cfg, agent_name);
        break;
      case 'eval':
        result = await execEvalAction(params, cfg, agent_name);
        break;
      default:
        throw new Error(`Unsupported browser action: ${action}`);
    }
    ok = true;
    targetUrl = result?.url || targetUrl;
  } catch (err) {
    ok = false;
    error = err?.message || String(err);
  }

  const snap = await getTabsSnapshot().catch(() => ({ active_tab: null, tabs: [] }));
  sendWs({
    type: 'command_result',
    cmd_id,
    ok,
    result,
    error,
    target_url: targetUrl,
    active_tab: snap.active_tab,
    tabs: snap.tabs,
  });

  await appendLog({
    agent_name: agent_name || 'Agent',
    action,
    ok,
    target_url: targetUrl,
    error,
  });
}

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  (async () => {
    if (msg?.type === 'get_popup_state') {
      const cfg = await getConfig();
      sendResponse({
        ok: true,
        config: cfg,
        wsState,
        lastError,
      });
      return;
    }

    if (msg?.type === 'pair_device') {
      const serverUrl = normalizeServerOrigin(msg.serverUrl);
      const code = String(msg.code || '').trim();
      const deviceName = String(msg.deviceName || 'Chrome Browser').trim() || 'Chrome Browser';
      if (!serverUrl || !code) {
        sendResponse({ ok: false, error: '请输入服务地址和配对码' });
        return;
      }
      const resp = await fetch(`${serverUrl}/api/v1/ext/browser_bridge/client/pair`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          code,
          device_name: deviceName,
          driver_type: 'chrome_extension',
          capabilities: { engine_mode: msg.engineMode || 'dom' },
        }),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok || !data.ok) {
        sendResponse({ ok: false, error: data.error || data.message || `HTTP ${resp.status}` });
        return;
      }
      await saveConfig({
        serverUrl,
        browserId: data.browser_id,
        deviceToken: data.device_token,
        deviceName: data.device_name || deviceName,
        paused: false,
      });
      await ensureConnected(true);
      sendResponse({ ok: true, data });
      return;
    }

    if (msg?.type === 'update_settings') {
      const prev = await getConfig();
      const next = await saveConfig(msg.patch || {});
      if (prev.engineMode === 'cdp' && next.engineMode !== 'cdp') {
        await detachAllDebuggers();
      }
      await pushStateUpdate();
      sendResponse({ ok: true, config: next });
      return;
    }

    if (msg?.type === 'pause_from_page') {
      await saveConfig({ paused: true });
      await pushStateUpdate();
      sendResponse({ ok: true });
      return;
    }

    if (msg?.type === 'reconnect') {
      await ensureConnected(true);
      sendResponse({ ok: true });
      return;
    }

    if (msg?.type === 'unpair') {
      await detachAllDebuggers();
      if (ws) {
        try {
          ws.close(1000, 'user unpaired');
        } catch {}
        ws = null;
      }
      cleanupSocketTimers();
      wsState = 'disconnected';
      lastError = '';
      await saveConfig({
        browserId: '',
        deviceToken: '',
        recentLogs: [],
      });
      sendResponse({ ok: true });
      return;
    }

    sendResponse({ ok: false, error: 'Unknown message type' });
  })().catch((err) => {
    sendResponse({ ok: false, error: err?.message || String(err) });
  });
  return true;
});

chrome.debugger.onDetach.addListener((source) => {
  if (typeof source.tabId === 'number') {
    attachedDebuggerTabs.delete(source.tabId);
  }
});

chrome.tabs.onActivated.addListener(() => scheduleTabSync());
chrome.tabs.onUpdated.addListener((_id, info) => {
  if (info.status === 'complete' || info.title || info.url) scheduleTabSync();
});
chrome.tabs.onRemoved.addListener((tabId) => {
  attachedDebuggerTabs.delete(tabId);
  scheduleTabSync();
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === WATCHDOG_ALARM) {
    ensureConnected().catch(() => {});
  }
});

chrome.runtime.onInstalled.addListener(() => {
  chrome.alarms.create(WATCHDOG_ALARM, { periodInMinutes: 1 });
  ensureConnected().catch(() => {});
});

chrome.runtime.onStartup.addListener(() => {
  chrome.alarms.create(WATCHDOG_ALARM, { periodInMinutes: 1 });
  ensureConnected().catch(() => {});
});

chrome.alarms.create(WATCHDOG_ALARM, { periodInMinutes: 1 });
ensureConnected().catch(() => {});
