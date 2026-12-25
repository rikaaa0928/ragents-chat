import {
  EXT_VERSION,
  WATCHDOG_ALARM,
  appendLog,
  getConfig,
  getTabsSnapshot,
  normalizeServerOrigin,
  saveConfig,
  setWsStateReader,
  toWsUrl,
  updateBadge,
} from './bg/config.js';
import { detachAllDebuggers } from './bg/tab_helpers.js';
import { execNavigateAction, execSnapshotAction, execTabsAction } from './bg/actions_nav.js';
import {
  execActAction,
  execEvalAction,
  execReadPageAction,
  execScreenshotAction,
  execWaitAction,
} from './bg/actions_interact.js';

let ws = null;
let wsState = 'disconnected'; // 'disconnected' | 'connecting' | 'connected'
let lastError = '';
let pingTimer = null;
let reconnectTimer = null;
let reconnectAttempt = 0;
let tabSyncTimer = null;

setWsStateReader(() => wsState);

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
