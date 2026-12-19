const $ = (id) => document.getElementById(id);

function sendBg(msg) {
  return new Promise((resolve) => chrome.runtime.sendMessage(msg, resolve));
}

function escapeHtml(s) {
  return String(s ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
}

async function render() {
  const res = await sendBg({ type: 'get_popup_state' });
  if (!res?.ok) return;
  const { config, wsState, lastError } = res;

  const paired = Boolean(config.deviceToken && config.serverUrl);
  $('pair-view').classList.toggle('hidden', paired);
  $('main-view').classList.toggle('hidden', !paired);

  const dot = $('status-dot');
  dot.className = 'dot';
  if (!paired) {
    dot.classList.add('dot-off');
    $('sub-status').textContent = '未配对';
    return;
  }

  if (config.paused) {
    dot.classList.add('dot-warn');
    $('sub-status').textContent = '已暂停接管';
  } else if (wsState === 'connected') {
    dot.classList.add('dot-on');
    $('sub-status').textContent = '已连接 · 等待指令';
  } else if (wsState === 'connecting') {
    dot.classList.add('dot-warn');
    $('sub-status').textContent = '正在连接...';
  } else {
    dot.classList.add('dot-err');
    $('sub-status').textContent = '连接断开';
  }

  $('dev-name-label').textContent = config.deviceName || 'Chrome Browser';
  $('dev-id-label').textContent = `${config.browserId} · ${config.serverUrl}`;

  const errEl = $('conn-error');
  if (lastError) {
    errEl.textContent = lastError;
    errEl.classList.remove('hidden');
  } else {
    errEl.classList.add('hidden');
  }

  const pauseBtn = $('pause-btn');
  if (config.paused) {
    pauseBtn.textContent = '▶ 恢复接管';
    pauseBtn.className = 'btn btn-ok flex-1';
  } else {
    pauseBtn.textContent = '⏸ 暂停接管';
    pauseBtn.className = 'btn btn-warn flex-1';
  }

  $('engine-mode').value = config.engineMode || 'dom';
  $('policy-mode').value = config.urlPolicyMode || 'blacklist';
  syncDomainLabel();
  const list =
    config.urlPolicyMode === 'whitelist'
      ? config.whitelistDomains || []
      : config.blacklistDomains || [];
  $('domain-list').value = list.join('\n');
  $('allow-localhost').checked = Boolean(config.allowLocalhost);
  $('allow-eval').checked = Boolean(config.allowEval);

  const logs = Array.isArray(config.recentLogs) ? config.recentLogs : [];
  $('logs-list').innerHTML = logs.length
    ? logs
        .slice(0, 10)
        .map(
          (l) => `
      <div class="log-item">
        <div class="row-between">
          <span>${l.ok ? '✓' : '✗'} <b>@${escapeHtml(l.agent_name)}</b> · <code>${escapeHtml(
            l.action
          )}</code></span>
          <span class="muted">${new Date(l.ts).toLocaleTimeString()}</span>
        </div>
        ${l.target_url ? `<div class="log-url">${escapeHtml(l.target_url)}</div>` : ''}
        ${l.error ? `<div style="color:#ef4444">${escapeHtml(l.error)}</div>` : ''}
      </div>`
        )
        .join('')
    : `<div class="muted">暂无操作记录</div>`;
}

function syncDomainLabel() {
  $('domain-list-label').textContent =
    $('policy-mode').value === 'whitelist'
      ? '白名单域名（每行一条，支持 *.example.com）'
      : '黑名单域名（每行一条，支持 *.example.com）';
}

$('paste-json').addEventListener('input', () => {
  try {
    const obj = JSON.parse($('paste-json').value.trim());
    if (obj.server_url) $('server-url').value = obj.server_url;
    if (obj.code) $('pair-code').value = obj.code;
  } catch {}
});

$('pair-btn').addEventListener('click', async () => {
  const errEl = $('pair-error');
  errEl.classList.add('hidden');
  const res = await sendBg({
    type: 'pair_device',
    serverUrl: $('server-url').value,
    code: $('pair-code').value,
    deviceName: $('device-name').value,
  });
  if (!res?.ok) {
    errEl.textContent = res?.error || '配对失败';
    errEl.classList.remove('hidden');
    return;
  }
  await render();
});

$('pause-btn').addEventListener('click', async () => {
  const cur = await sendBg({ type: 'get_popup_state' });
  const paused = !cur?.config?.paused;
  await sendBg({ type: 'update_settings', patch: { paused } });
  await render();
});

$('reconnect-btn').addEventListener('click', async () => {
  await sendBg({ type: 'reconnect' });
  setTimeout(render, 400);
});

$('unpair-btn').addEventListener('click', async () => {
  await sendBg({ type: 'unpair' });
  await render();
});

$('policy-mode').addEventListener('change', async () => {
  syncDomainLabel();
  const cur = await sendBg({ type: 'get_popup_state' });
  const mode = $('policy-mode').value;
  const list =
    mode === 'whitelist'
      ? cur?.config?.whitelistDomains || []
      : cur?.config?.blacklistDomains || [];
  $('domain-list').value = list.join('\n');
});

$('save-policy-btn').addEventListener('click', async () => {
  const mode = $('policy-mode').value;
  const domains = $('domain-list')
    .value.split(/\r?\n/)
    .map((s) => s.trim())
    .filter(Boolean);
  const patch = {
    engineMode: $('engine-mode').value,
    urlPolicyMode: mode,
    allowLocalhost: $('allow-localhost').checked,
    allowEval: $('allow-eval').checked,
  };
  if (mode === 'whitelist') patch.whitelistDomains = domains;
  else patch.blacklistDomains = domains;
  await sendBg({ type: 'update_settings', patch });
  const btn = $('save-policy-btn');
  btn.textContent = '已保存 ✓';
  setTimeout(() => {
    btn.textContent = '保存本地策略';
  }, 1200);
});

render();
