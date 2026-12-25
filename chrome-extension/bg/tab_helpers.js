import { attachedDebuggerTabs } from './config.js';

export async function resolveTargetTab(tabIdOpt) {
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

export async function waitForTabLoad(tabId, waitUntil = 'load', timeoutMs = 30000) {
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

export async function ensureDebuggerAttached(tabId) {
  if (attachedDebuggerTabs.has(tabId)) return;
  await chrome.debugger.attach({ tabId }, '1.3');
  attachedDebuggerTabs.add(tabId);
}

export async function detachAllDebuggers() {
  for (const tid of Array.from(attachedDebuggerTabs)) {
    attachedDebuggerTabs.delete(tid);
    try {
      await chrome.debugger.detach({ tabId: tid });
    } catch {}
  }
}

export async function showAgentOverlay(tabId, agentName) {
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

export async function encodeImageToWebpBase64(blob, detail) {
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

