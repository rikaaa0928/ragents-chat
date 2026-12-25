import { checkUrlAllowed, summarizeTab } from './config.js';
import { resolveTargetTab, showAgentOverlay, waitForTabLoad } from './tab_helpers.js';

export async function execTabsAction(params, cfg) {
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

export async function execNavigateAction(params, cfg, agentName) {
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

export async function execSnapshotAction(params, cfg, agentName) {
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

