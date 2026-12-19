const activeControllers = new WeakMap();

export async function mount(container, ctx) {
  const prev = activeControllers.get(container);
  if (prev) prev.abort();
  const abortCtrl = new AbortController();
  activeControllers.set(container, abortCtrl);
  const { signal } = abortCtrl;

  const room = ctx.room;
  if (!room) {
    container.innerHTML = `<div class="p-6 text-center text-xs text-[var(--text-muted)]">请先选择一个聊天室</div>`;
    return;
  }

  let state = { my_devices: [], bindings: [], audit_logs: [] };
  let pairingInfo = null;
  let pairingTimer = null;
  let loading = true;
  let busy = false;
  let selectedAllowedAgents = null;

  container.innerHTML = `
    <style>
      .brw-btn-sky { background-color: #0284c7; color: #ffffff; }
      .brw-btn-sky:hover { background-color: #0ea5e9; }
      .brw-pair-card { background-color: rgba(14, 165, 233, 0.10); border: 1px solid rgba(14, 165, 233, 0.30); }
      .brw-scope-active { background-color: rgba(14, 165, 233, 0.15); border-color: rgba(14, 165, 233, 0.45); color: #0284c7; font-weight: 600; }
      [data-theme="dark"] .brw-scope-active { color: #38bdf8; }
      .brw-dot-offline { background-color: #94a3b8; }
      .brw-danger-btn:hover { background-color: rgba(244, 63, 94, 0.10); }
      .brw-audit-scroll { max-height: 18rem; }
    </style>
    <div class="flex flex-col h-full text-xs text-[var(--text-primary)] select-text">
      ${
        ctx.embedded
          ? ''
          : `<div class="h-[52px] px-3.5 border-b border-[var(--border-subtle)] flex items-center justify-between gap-2 shrink-0 bg-[var(--bg-main)]">
              <div class="flex items-center gap-1.5 min-w-0">
                <span>🌐</span>
                <span class="font-semibold text-[13px] truncate">浏览器托管 (${escapeHtml(room.name)})</span>
              </div>
              <button id="brw-close-col" type="button" class="w-6 h-6 rounded-md flex items-center justify-center text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] cursor-pointer">✕</button>
            </div>`
      }
      <div id="brw-root" class="flex-1 min-h-0 overflow-y-auto p-3 space-y-3"></div>
    </div>
  `;

  container.querySelector('#brw-close-col')?.addEventListener('click', () => ctx.close());
  const rootEl = container.querySelector('#brw-root');

  async function refreshState() {
    if (signal.aborted || !container.isConnected) return;
    try {
      const data = await ctx.extFetch(`/rooms/${encodeURIComponent(room.room_id)}/state`);
      if (signal.aborted || !container.isConnected) return;
      state = {
        my_devices: Array.isArray(data?.my_devices) ? data.my_devices : [],
        bindings: Array.isArray(data?.bindings) ? data.bindings : [],
        audit_logs: Array.isArray(data?.audit_logs) ? data.audit_logs : [],
      };
      const mine = state.bindings.find((b) => b.is_mine);
      selectedAllowedAgents =
        mine && Array.isArray(mine.allowed_agent_ids) ? [...mine.allowed_agent_ids] : [];
      loading = false;
      render();
    } catch (err) {
      if (!signal.aborted && container.isConnected) {
        loading = false;
        render(err instanceof Error ? err.message : String(err));
      }
    }
  }

  async function startEventStream() {
    const tok = localStorage.getItem('ragents_chat_token') || '';
    const headers = {};
    if (tok) headers['Authorization'] = `Bearer ${tok}`;

    while (!signal.aborted && container.isConnected) {
      try {
        const res = await fetch(
          `/api/v1/ext/browser_bridge/rooms/${encodeURIComponent(room.room_id)}/events`,
          { headers, credentials: 'same-origin', signal }
        );
        if (!res.ok || !res.body) {
          await sleep(4000, signal);
          continue;
        }
        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        let buf = '';
        while (!signal.aborted && container.isConnected) {
          const { value, done } = await reader.read();
          if (done) break;
          buf += decoder.decode(value, { stream: true });
          const frames = buf.split('\n\n');
          buf = frames.pop() || '';
          for (const frame of frames) {
            if (frame.includes('event: state_changed')) {
              refreshState();
            }
          }
        }
      } catch (_) {
        if (signal.aborted || !container.isConnected) return;
        await sleep(3500, signal);
      }
    }
  }

  async function generatePairingCode() {
    if (busy) return;
    busy = true;
    render();
    try {
      const res = await ctx.extFetch('/pairing-codes', {
        method: 'POST',
        body: JSON.stringify({ room_id: room.room_id }),
      });
      const serverOrigin = window.location.origin;
      pairingInfo = {
        code: res.code,
        server_url: serverOrigin,
        room_id: room.room_id,
        room_name: room.name,
        expires_at_ms: Date.now() + (res.expires_in_secs || 300) * 1000,
      };
      if (pairingTimer) clearInterval(pairingTimer);
      pairingTimer = setInterval(() => {
        if (signal.aborted || !container.isConnected) {
          clearInterval(pairingTimer);
          return;
        }
        if (pairingInfo && Date.now() >= pairingInfo.expires_at_ms) {
          pairingInfo = null;
          clearInterval(pairingTimer);
        }
        const countdownEl = rootEl?.querySelector('#brw-pair-ttl');
        if (countdownEl && pairingInfo) {
          const left = Math.max(0, Math.ceil((pairingInfo.expires_at_ms - Date.now()) / 1000));
          countdownEl.textContent = `${left}s`;
        } else if (!pairingInfo) {
          render();
        }
      }, 1000);
    } catch (err) {
      ctx.showError(err instanceof Error ? err.message : String(err));
    } finally {
      busy = false;
      render();
    }
  }

  async function upsertBinding(browserId, mode, allowedAgentIds) {
    if (busy) return;
    busy = true;
    render();
    try {
      await ctx.extFetch(`/rooms/${encodeURIComponent(room.room_id)}/binding`, {
        method: 'PUT',
        body: JSON.stringify({
          browser_id: browserId,
          mode,
          allowed_agent_ids: allowedAgentIds,
        }),
      });
      selectedAllowedAgents = [...allowedAgentIds];
      await refreshState();
    } catch (err) {
      ctx.showError(err instanceof Error ? err.message : String(err));
    } finally {
      busy = false;
      render();
    }
  }

  async function removeBinding() {
    if (busy) return;
    busy = true;
    render();
    try {
      await ctx.extFetch(`/rooms/${encodeURIComponent(room.room_id)}/binding`, {
        method: 'DELETE',
      });
      selectedAllowedAgents = [];
      await refreshState();
    } catch (err) {
      ctx.showError(err instanceof Error ? err.message : String(err));
    } finally {
      busy = false;
      render();
    }
  }

  async function deleteDevice(browserId) {
    if (busy) return;
    busy = true;
    render();
    try {
      await ctx.extFetch(`/devices/${encodeURIComponent(browserId)}`, {
        method: 'DELETE',
      });
      await refreshState();
    } catch (err) {
      ctx.showError(err instanceof Error ? err.message : String(err));
    } finally {
      busy = false;
      render();
    }
  }

  function render(errorMsg = '') {
    if (!rootEl || signal.aborted) return;
    if (loading) {
      rootEl.innerHTML = `<div class="p-6 text-center text-[var(--text-muted)]">正在加载浏览器挂载状态...</div>`;
      return;
    }

    const myBinding = state.bindings.find((b) => b.is_mine) || null;
    const otherBindings = state.bindings.filter((b) => !b.is_mine);
    const roomAgents = (ctx.agents || []).filter((a) => !a.agent_kind || a.agent_kind === 'standard');
    const currentAllowed = Array.isArray(selectedAllowedAgents)
      ? selectedAllowedAgents
      : myBinding?.allowed_agent_ids || [];

    const pairBundleText = pairingInfo
      ? JSON.stringify({ server_url: pairingInfo.server_url, code: pairingInfo.code })
      : '';
    const pairTtlLeft = pairingInfo
      ? Math.max(0, Math.ceil((pairingInfo.expires_at_ms - Date.now()) / 1000))
      : 0;

    rootEl.innerHTML = `
      ${
        errorMsg
          ? `<div class="p-2.5 rounded-lg bg-rose-500/10 border border-rose-500/30 text-rose-500 text-[11px]">${escapeHtml(errorMsg)}</div>`
          : ''
      }

      <!-- 1. Active Room Binding Card -->
      <section class="rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] p-3 space-y-2.5">
        <div class="flex items-center justify-between gap-2">
          <div class="flex items-center gap-1.5 min-w-0">
            <span class="text-sm">🌐</span>
            <span class="font-semibold text-[12px]">本房间浏览器托管</span>
          </div>
          <button id="brw-refresh-btn" type="button" class="px-2 py-0.5 rounded-md border border-[var(--border-subtle)] hover:bg-[var(--bg-hover)] text-[10.5px] text-[var(--text-secondary)] cursor-pointer">
            刷新
          </button>
        </div>

        ${
          myBinding
            ? `
          <div class="p-2.5 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] space-y-2">
            <div class="flex items-center justify-between gap-2">
              <div class="flex items-center gap-2 min-w-0">
                <span class="w-2 h-2 rounded-full shrink-0 ${
                  !myBinding.online
                    ? 'brw-dot-offline'
                    : myBinding.mode === 'paused' || myBinding.paused
                    ? 'bg-amber-500'
                    : 'bg-emerald-500'
                }"></span>
                <span class="font-semibold truncate">${escapeHtml(myBinding.device_name)}</span>
                <span class="px-1.5 py-0.5 rounded bg-[var(--bg-hover)] font-mono-code text-[10px] text-[var(--text-muted)] uppercase">${escapeHtml(
                  myBinding.engine_mode || 'dom'
                )}</span>
              </div>
              <span class="text-[10.5px] font-medium shrink-0 ${
                !myBinding.online
                  ? 'text-[var(--text-muted)]'
                  : myBinding.mode === 'paused' || myBinding.paused
                  ? 'text-amber-500'
                  : 'text-emerald-500'
              }">
                ${
                  !myBinding.online
                    ? '扩展离线'
                    : myBinding.paused
                    ? '扩展端已暂停'
                    : myBinding.mode === 'paused'
                    ? '房间已暂停'
                    : '接管就绪'
                }
              </span>
            </div>

            ${
              myBinding.active_tab
                ? `<div class="px-2 py-1.5 rounded bg-[var(--bg-main)] border border-[var(--border-subtle)] space-y-0.5">
                    <div class="text-[11px] font-medium truncate">${escapeHtml(
                      myBinding.active_tab.title || '无标题标签页'
                    )}</div>
                    <div class="text-[10px] font-mono-code text-[var(--text-muted)] truncate">${escapeHtml(
                      myBinding.active_tab.url || ''
                    )}</div>
                  </div>`
                : `<div class="text-[10.5px] text-[var(--text-muted)]">等待浏览器上报当前标签页（打开任意网页即实时同步）</div>`
            }

            <!-- Agent Scope -->
            <div class="space-y-1 pt-1">
              <div class="text-[10.5px] text-[var(--text-secondary)] font-medium">允许操作该浏览器的 Agent：</div>
              <div class="flex flex-wrap gap-1.5">
                <button type="button" data-scope-all="1" class="px-2 py-1 rounded-md text-[10.5px] border cursor-pointer ${
                  currentAllowed.length === 0
                    ? 'brw-scope-active'
                    : 'border-[var(--border-subtle)] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]'
                }">
                  全部成员
                </button>
                ${roomAgents
                  .map((a) => {
                    const checked = currentAllowed.includes(a.agent_id);
                    return `<button type="button" data-scope-agent="${escapeHtml(
                      a.agent_id
                    )}" class="px-2 py-1 rounded-md text-[10.5px] border cursor-pointer ${
                      checked
                        ? 'brw-scope-active'
                        : 'border-[var(--border-subtle)] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]'
                    }">@${escapeHtml(a.name)}</button>`;
                  })
                  .join('')}
              </div>
            </div>

            <!-- Controls -->
            <div class="flex items-center gap-1.5 pt-1">
              ${
                myBinding.mode === 'active'
                  ? `<button id="brw-pause-btn" type="button" class="flex-1 py-1.5 px-2.5 rounded-lg bg-amber-500/15 hover:bg-amber-500/25 border border-amber-500/30 text-amber-600 dark:text-amber-300 font-semibold cursor-pointer">
                      ⏸ 暂停接管
                    </button>`
                  : `<button id="brw-resume-btn" type="button" class="flex-1 py-1.5 px-2.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white font-semibold cursor-pointer">
                      ▶ 恢复接管
                    </button>`
              }
              <button id="brw-unbind-btn" type="button" class="brw-danger-btn py-1.5 px-2.5 rounded-lg border border-rose-500/30 text-rose-500 font-medium cursor-pointer">
                解绑
              </button>
            </div>
          </div>
        `
            : `<div class="p-2.5 rounded-lg bg-[var(--bg-surface)] border border-dashed border-[var(--border-subtle)] text-[11px] text-[var(--text-muted)] leading-relaxed">
                当前房间未挂载您的浏览器。请在下方配对 Chrome MV3 扩展，或将已有设备挂载到此房间；挂载后本房间 Agent 将自动获得 <code class="font-mono-code">browser_*</code> 工具。
              </div>`
        }

        ${
          otherBindings.length > 0
            ? `<div class="pt-1 space-y-1">
                <div class="text-[10.5px] text-[var(--text-muted)]">房间内其他成员挂载的浏览器：</div>
                ${otherBindings
                  .map(
                    (b) => `
                  <div class="px-2 py-1.5 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] flex items-center justify-between gap-2 text-[11px]">
                    <span class="truncate">${escapeHtml(b.owner_display_name)} · ${escapeHtml(b.device_name)}</span>
                    <span class="font-mono-code text-[10px] ${
                      b.online && b.mode === 'active' && !b.paused ? 'text-emerald-500' : 'text-[var(--text-muted)]'
                    }">${b.online ? (b.paused || b.mode !== 'active' ? '已暂停' : '在线') : '离线'}</span>
                  </div>`
                  )
                  .join('')}
              </div>`
            : ''
        }
      </section>

      <!-- 2. Pairing Section -->
      <section class="rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] p-3 space-y-2.5">
        <div class="flex items-center justify-between gap-2">
          <span class="font-semibold text-[12px]">配对 Chrome 扩展</span>
          <button id="brw-gen-code-btn" type="button" class="brw-btn-sky px-2.5 py-1 rounded-lg font-semibold text-[11px] cursor-pointer ${
            busy ? 'opacity-60 pointer-events-none' : ''
          }">
            ${pairingInfo ? '重新生成' : '+ 生成配对码'}
          </button>
        </div>

        ${
          pairingInfo
            ? `<div class="brw-pair-card p-2.5 rounded-lg space-y-2">
                <div class="flex items-center justify-between">
                  <span class="text-[10.5px] text-[var(--text-secondary)]">一次性配对码（配对后自动挂载到当前房间）</span>
                  <span id="brw-pair-ttl" class="font-mono-code text-[10.5px] text-sky-600 dark:text-sky-400">${pairTtlLeft}s</span>
                </div>
                <div class="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-md bg-[var(--bg-main)] border border-[var(--border-subtle)]">
                  <code class="font-mono-code text-sm font-bold tracking-wider text-[var(--text-primary)]">${escapeHtml(
                    pairingInfo.code
                  )}</code>
                  <button id="brw-copy-bundle-btn" type="button" class="brw-btn-sky px-2 py-0.5 rounded text-[10.5px] font-medium cursor-pointer">
                    复制配置 JSON
                  </button>
                </div>
                <div class="text-[10px] text-[var(--text-muted)] leading-relaxed">
                  打开 Chrome 扩展弹窗 → 粘贴配置 JSON（或填入服务地址 <code class="font-mono-code">${escapeHtml(
                    pairingInfo.server_url
                  )}</code> 与配对码）即可完成连接。
                </div>
              </div>`
            : `<div class="text-[10.5px] text-[var(--text-muted)] leading-relaxed">
                Chrome 加载仓库内 <code class="font-mono-code">chrome-extension/</code>（开发者模式 → 加载已解压的扩展程序），点击上方按钮获取一次性配对码即可原地接管当前已登录浏览器。
              </div>`
        }
      </section>

      <!-- 3. My Paired Devices -->
      <section class="rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] p-3 space-y-2">
        <div class="font-semibold text-[12px]">我的已配对设备 (${state.my_devices.length})</div>
        ${
          state.my_devices.length === 0
            ? `<div class="text-[11px] text-[var(--text-muted)]">暂无已配对浏览器设备</div>`
            : `<div class="space-y-1.5">
                ${state.my_devices
                  .map((d) => {
                    const isBoundHere = myBinding?.browser_id === d.browser_id;
                    return `
                    <div class="p-2 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] flex items-center justify-between gap-2">
                      <div class="min-w-0 space-y-0.5">
                        <div class="flex items-center gap-1.5">
                          <span class="w-1.5 h-1.5 rounded-full shrink-0 ${
                            d.online ? (d.paused ? 'bg-amber-500' : 'bg-emerald-500') : 'brw-dot-offline'
                          }"></span>
                          <span class="font-medium truncate">${escapeHtml(d.device_name)}</span>
                          <span class="text-[10px] font-mono-code text-[var(--text-muted)]">${
                            d.online ? `${d.tabs_count || 0} tabs` : '离线'
                          }</span>
                        </div>
                        <div class="text-[10px] font-mono-code text-[var(--text-muted)] truncate">${escapeHtml(
                          d.browser_id
                        )}</div>
                      </div>
                      <div class="flex items-center gap-1 shrink-0">
                        ${
                          isBoundHere
                            ? `<span class="px-2 py-0.5 rounded bg-emerald-500/15 text-emerald-600 dark:text-emerald-400 text-[10px] font-semibold">当前挂载</span>`
                            : `<button type="button" data-mount-device="${escapeHtml(
                                d.browser_id
                              )}" class="px-2 py-1 rounded-md bg-[var(--bg-main)] border border-[var(--border-subtle)] hover:bg-[var(--bg-hover)] text-[10.5px] font-medium cursor-pointer">挂载</button>`
                        }
                        <button type="button" data-delete-device="${escapeHtml(
                          d.browser_id
                        )}" class="brw-danger-btn px-1.5 py-1 rounded-md text-rose-500 text-[10.5px] cursor-pointer" title="吊销设备">🗑</button>
                      </div>
                    </div>`;
                  })
                  .join('')}
              </div>`
        }
      </section>

      <!-- 4. Audit Logs -->
      <section class="rounded-xl bg-[var(--bg-main)] border border-[var(--border-subtle)] p-3 space-y-2">
        <div class="font-semibold text-[12px]">最近操作审计 (${state.audit_logs.length})</div>
        ${
          state.audit_logs.length === 0
            ? `<div class="text-[11px] text-[var(--text-muted)]">尚无 Agent 浏览器操作记录</div>`
            : `<div class="brw-audit-scroll space-y-1.5 overflow-y-auto pr-0.5">
                ${state.audit_logs
                  .map(
                    (log) => `
                  <div class="p-2 rounded-lg bg-[var(--bg-surface)] border border-[var(--border-subtle)] space-y-0.5">
                    <div class="flex items-center justify-between gap-2">
                      <div class="flex items-center gap-1.5 min-w-0">
                        <span class="${log.ok ? 'text-emerald-500' : 'text-rose-500'}">${
                      log.ok ? '✓' : '✗'
                    }</span>
                        <span class="font-semibold truncate">@${escapeHtml(log.agent_name)}</span>
                        <code class="font-mono-code text-[10px] px-1 rounded bg-[var(--bg-main)]">${escapeHtml(
                          log.action
                        )}</code>
                      </div>
                      <span class="text-[10px] font-mono-code text-[var(--text-muted)] shrink-0">${
                        log.duration_ms
                      }ms</span>
                    </div>
                    <div class="text-[10.5px] text-[var(--text-secondary)] break-all">${escapeHtml(
                      log.summary
                    )}</div>
                    ${
                      log.target_url
                        ? `<div class="text-[10px] font-mono-code text-[var(--text-muted)] truncate">${escapeHtml(
                            log.target_url
                          )}</div>`
                        : ''
                    }
                  </div>`
                  )
                  .join('')}
              </div>`
        }
      </section>
    `;

    rootEl.querySelector('#brw-refresh-btn')?.addEventListener('click', () => refreshState());
    rootEl.querySelector('#brw-gen-code-btn')?.addEventListener('click', () => generatePairingCode());
    rootEl.querySelector('#brw-copy-bundle-btn')?.addEventListener('click', async () => {
      if (!pairBundleText) return;
      try {
        await navigator.clipboard.writeText(pairBundleText);
        const btn = rootEl.querySelector('#brw-copy-bundle-btn');
        if (btn) {
          btn.textContent = '已复制 ✓';
          setTimeout(() => {
            if (btn.isConnected) btn.textContent = '复制配置 JSON';
          }, 1500);
        }
      } catch (e) {
        ctx.showError('复制失败，请手动复制配对码');
      }
    });

    if (myBinding) {
      rootEl.querySelector('#brw-pause-btn')?.addEventListener('click', () =>
        upsertBinding(myBinding.browser_id, 'paused', currentAllowed)
      );
      rootEl.querySelector('#brw-resume-btn')?.addEventListener('click', () =>
        upsertBinding(myBinding.browser_id, 'active', currentAllowed)
      );
      rootEl.querySelector('#brw-unbind-btn')?.addEventListener('click', () => removeBinding());

      rootEl.querySelector('[data-scope-all]')?.addEventListener('click', () => {
        upsertBinding(myBinding.browser_id, myBinding.mode, []);
      });
      rootEl.querySelectorAll('[data-scope-agent]').forEach((btn) => {
        btn.addEventListener('click', () => {
          const aid = btn.getAttribute('data-scope-agent');
          if (!aid) return;
          const next = currentAllowed.includes(aid)
            ? currentAllowed.filter((x) => x !== aid)
            : [...currentAllowed, aid];
          upsertBinding(myBinding.browser_id, myBinding.mode, next);
        });
      });
    }

    rootEl.querySelectorAll('[data-mount-device]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const bid = btn.getAttribute('data-mount-device');
        if (bid) upsertBinding(bid, 'active', []);
      });
    });

    rootEl.querySelectorAll('[data-delete-device]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const bid = btn.getAttribute('data-delete-device');
        if (bid) deleteDevice(bid);
      });
    });
  }

  await refreshState();
  startEventStream();
}

function sleep(ms, signal) {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    signal?.addEventListener(
      'abort',
      () => {
        clearTimeout(t);
        resolve();
      },
      { once: true }
    );
  });
}

function escapeHtml(str) {
  return String(str ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}
