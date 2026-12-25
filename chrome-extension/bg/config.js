let getWsState = () => 'disconnected';
export function setWsStateReader(fn) {
  getWsState = fn;
}

export const STORAGE_KEY = 'ragentsBrowserBridgeConfig';
export const WATCHDOG_ALARM = 'ragents_ws_watchdog';
export const EXT_VERSION = '0.1.0';

export const DEFAULT_CONFIG = {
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

export const HARD_BLOCKED_HOSTS = new Set([
  '169.254.169.254',
  'metadata.google.internal',
  'metadata',
]);

export const attachedDebuggerTabs = new Set();

export async function getConfig() {
  const res = await chrome.storage.local.get(STORAGE_KEY);
  return { ...DEFAULT_CONFIG, ...(res[STORAGE_KEY] || {}) };
}

export async function saveConfig(patch) {
  const cur = await getConfig();
  const next = { ...cur, ...patch };
  await chrome.storage.local.set({ [STORAGE_KEY]: next });
  await updateBadge(next);
  return next;
}

export async function appendLog(entry) {
  const cur = await getConfig();
  const logs = Array.isArray(cur.recentLogs) ? cur.recentLogs : [];
  logs.unshift({
    ts: new Date().toISOString(),
    ...entry,
  });
  if (logs.length > 30) logs.length = 30;
  await saveConfig({ recentLogs: logs });
}

export async function updateBadge(cfgOpt) {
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
  if (getWsState() === 'connected') {
    await chrome.action.setBadgeText({ text: 'ON' });
    await chrome.action.setBadgeBackgroundColor({ color: '#059669' });
  } else if (getWsState() === 'connecting') {
    await chrome.action.setBadgeText({ text: '...' });
    await chrome.action.setBadgeBackgroundColor({ color: '#0284c7' });
  } else {
    await chrome.action.setBadgeText({ text: 'OFF' });
    await chrome.action.setBadgeBackgroundColor({ color: '#dc2626' });
  }
}

export function normalizeServerOrigin(raw) {
  const trimmed = String(raw || '').trim().replace(/\/+$/, '');
  if (!trimmed) return '';
  if (!/^https?:\/\//i.test(trimmed)) {
    return `https://${trimmed}`;
  }
  return trimmed;
}

export function toWsUrl(serverUrl, deviceToken) {
  const origin = normalizeServerOrigin(serverUrl);
  const wsBase = origin.replace(/^http:\/\//i, 'ws://').replace(/^https:\/\//i, 'wss://');
  return `${wsBase}/api/v1/ext/browser_bridge/client/ws?token=${encodeURIComponent(deviceToken)}`;
}

export function matchDomain(pattern, hostname) {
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

export function isLocalhostHost(hostname) {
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

export function checkUrlAllowed(rawUrl, cfg) {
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

export function summarizeTab(t) {
  return {
    tab_id: t.id,
    window_id: t.windowId,
    title: t.title || '',
    url: t.url || '',
    active: Boolean(t.active),
  };
}

export async function getTabsSnapshot() {
  const all = await chrome.tabs.query({});
  const normalTabs = all.filter((t) => typeof t.id === 'number');
  const activeFocused = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  const activeTab = activeFocused[0] || normalTabs.find((t) => t.active) || normalTabs[0] || null;
  return {
    active_tab: activeTab ? summarizeTab(activeTab) : null,
    tabs: normalTabs.slice(0, 50).map(summarizeTab),
  };
}

