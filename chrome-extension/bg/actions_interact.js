import { checkUrlAllowed } from './config.js';
import { encodeImageToWebpBase64, ensureDebuggerAttached, resolveTargetTab, showAgentOverlay, waitForTabLoad } from './tab_helpers.js';

export async function execActAction(params, cfg, agentName) {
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

export async function execWaitAction(params, cfg) {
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

export async function execScreenshotAction(params, cfg, agentName) {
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

export async function execReadPageAction(params, cfg, agentName) {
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

export async function execEvalAction(params, cfg, agentName) {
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

