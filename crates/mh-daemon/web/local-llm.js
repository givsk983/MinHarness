// === Zero-Bloat External Local Inference Engine Manager (llama-server / .gguf) ===
let llmModelsCache = [];

function openLocalLlmModal() {
  const modal = document.getElementById('local-llm-modal');
  if (!modal) return;
  modal.classList.add('open');
  refreshLocalLlm(false);
}

function closeLocalLlmModal() {
  const modal = document.getElementById('local-llm-modal');
  if (modal) modal.classList.remove('open');
}

function formatLlmBytes(bytes) {
  const n = Number(bytes || 0);
  if (n >= 1073741824) return (n / 1073741824).toFixed(2) + ' GiB';
  if (n >= 1048576) return (n / 1048576).toFixed(1) + ' MiB';
  if (n >= 1024) return (n / 1024).toFixed(1) + ' KiB';
  return n + ' B';
}

function fillLocalLlmForm(cfg) {
  if (!cfg) return;
  document.getElementById('llm-bin').value = cfg.binary_path || '';
  document.getElementById('llm-models-dir').value = cfg.models_dir || '';
  document.getElementById('llm-selected-model').value = cfg.selected_model || '';
  document.getElementById('llm-host').value = cfg.host || '127.0.0.1';
  document.getElementById('llm-port').value = cfg.port || 8080;
  document.getElementById('llm-ctx').value = cfg.ctx_size || 4096;
  document.getElementById('llm-threads').value = (cfg.threads != null) ? cfg.threads : 4;
  document.getElementById('llm-ngl').value = (cfg.gpu_layers != null) ? cfg.gpu_layers : 0;
  document.getElementById('llm-batch').value = cfg.batch_size || 512;
  document.getElementById('llm-extra-args').value = (cfg.extra_args || []).join(' ');
  const keyEl = document.getElementById('llm-api-key');
  keyEl.value = '';
  keyEl.placeholder = cfg.has_api_key ? '已配置密钥（留空保持不变）' : '可选 Bearer 密钥（经 LLAMA_API_KEY 注入）';
  document.getElementById('llm-allow-non-loopback').checked = !!cfg.allow_non_loopback;
  document.getElementById('llm-auto-sync').checked = cfg.auto_sync_fallback !== false;
}

function renderLocalLlmStatus(st) {
  const banner = document.getElementById('llm-status-banner');
  const hint = document.getElementById('llm-install-hint');
  const btnStart = document.getElementById('llm-btn-start');
  const btnStop = document.getElementById('llm-btn-stop');
  if (!banner || !st) return;

  const runningBadge = st.running
    ? `<span class="badge ok">运行中 · PID ${esc(st.pid)}</span>`
    : `<span class="badge">已停止</span>`;
  const binBadge = st.binary_detected
    ? `<span class="badge ok">二进制就绪</span>`
    : `<span class="badge warn">未检测到引擎</span>`;
  let healthText = '未探测';
  if (st.health) {
    healthText = st.health.healthy
      ? `✅ 健康 (${st.health.latency_ms}ms${st.health.cached ? ' · 缓存' : ''})`
      : `❌ ${esc(st.health.error || '不可达')}`;
  }
  const activeModel = st.active_model || st.config?.selected_model || '(未选择)';
  const errLine = st.last_error
    ? `<div style="color:var(--danger);margin-top:4px;">最近错误：${esc(st.last_error)}</div>`
    : '';
  const binErrLine = (!st.binary_detected && st.binary_error)
    ? `<div style="color:var(--warn);margin-top:4px;">${esc(st.binary_error)}</div>`
    : '';

  banner.innerHTML =
    `<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;margin-bottom:4px;">` +
      `${runningBadge}${binBadge}<span class="muted">${esc(st.endpoint_url)}</span>` +
    `</div>` +
    `<div class="muted">当前模型：<code>${esc(activeModel)}</code> · 二进制：<code>${esc(st.binary_path || '未发现')}</code> · 探针：${healthText}</div>` +
    `<div class="muted">模型目录：<code>${esc(st.models_dir)}</code>（${st.models_count || 0} 个 .gguf）</div>` +
    binErrLine + errLine;

  if (hint && st.install_hint) hint.textContent = st.install_hint;
  if (btnStart) btnStart.disabled = !!st.running;
  if (btnStop) btnStop.disabled = !st.running;
}

function renderLocalLlmModels(scan) {
  const box = document.getElementById('llm-models-list');
  if (!box) return;
  const models = scan?.models || [];
  llmModelsCache = models;
  if (!scan?.exists) {
    box.innerHTML = `<div class="muted">模型目录暂不存在：<code>${esc(scan?.models_dir || '')}</code></div>`;
    return;
  }
  if (!models.length) {
    const skipped = scan.skipped_invalid ? `（已跳过 ${scan.skipped_invalid} 个软链/无效项）` : '';
    box.innerHTML = `<div class="muted">目录中暂无 .gguf 模型 ${skipped}</div>`;
    return;
  }
  box.innerHTML = '';
  for (const m of models) {
    const card = document.createElement('div');
    card.className = 'list-card' + (m.active ? ' active' : '');
    const info = document.createElement('div');
    info.style.flex = '1';
    const magicBadge = m.gguf_magic_ok
      ? '<span class="badge ok">GGUF</span>'
      : '<span class="badge warn">头异常</span>';
    const activeBadge = m.active ? ' <span class="badge purple">运行中</span>' : '';
    info.innerHTML =
      `<div><b>${esc(m.relative_path)}</b> ${magicBadge}${activeBadge}</div>` +
      `<div class="muted">${formatLlmBytes(m.size_bytes)}</div>`;
    card.onclick = () => {
      document.getElementById('llm-selected-model').value = m.relative_path;
    };

    const btns = document.createElement('div');
    btns.style.display = 'flex';
    btns.style.gap = '6px';
    const useBtn = document.createElement('button');
    useBtn.className = 'secondary sm';
    useBtn.textContent = '选用';
    useBtn.onclick = (e) => {
      e.stopPropagation();
      document.getElementById('llm-selected-model').value = m.relative_path;
    };
    const delBtn = document.createElement('button');
    delBtn.className = 'danger sm';
    delBtn.textContent = '删';
    delBtn.disabled = !!m.active;
    delBtn.onclick = (e) => {
      e.stopPropagation();
      deleteLocalLlmModel(m.relative_path);
    };
    btns.appendChild(useBtn);
    btns.appendChild(delBtn);
    card.appendChild(info);
    card.appendChild(btns);
    box.appendChild(card);
  }
}

async function refreshLocalLlm(fillForm = false) {
  try {
    const [stRes, modelsRes] = await Promise.all([
      apiFetch('/api/local-llm/status').then(x => x.json()),
      apiFetch('/api/local-llm/models').then(x => x.json()),
    ]);
    if (stRes.ok && stRes.status) {
      renderLocalLlmStatus(stRes.status);
      if (fillForm || !document.getElementById('llm-host').dataset.loaded) {
        fillLocalLlmForm(stRes.status.config);
        document.getElementById('llm-host').dataset.loaded = '1';
      }
    }
    if (modelsRes.ok) {
      renderLocalLlmModels(modelsRes);
    }
  } catch (e) {
    const banner = document.getElementById('llm-status-banner');
    if (banner) banner.textContent = '读取本地引擎状态失败: ' + (e?.message || e);
  }
}

async function probeLocalLlm(force = true) {
  try {
    const r = await apiFetch('/api/local-llm/probe', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ force: !!force })
    }).then(x => x.json());
    if (!r.ok) return alert('探针失败: ' + (r.error || 'unknown'));
    const h = r.health;
    alert(h.healthy
      ? `✅ 探针连通：${h.endpoint_url} (${h.latency_ms}ms)\n模型：${(h.models || []).join(', ') || '(未返回列表)'}`
      : `❌ 探针未连通：${h.endpoint_url}\n${h.error || 'unavailable'}`);
    refreshLocalLlm(false);
  } catch (e) {
    alert('探针请求失败: ' + (e?.message || e));
  }
}

function parseExtraArgsInput(raw) {
  const trimmed = (raw || '').trim();
  if (!trimmed) return [];
  return trimmed.split(/\s+/).map(s => s.trim()).filter(Boolean);
}

async function saveLocalLlmConfig() {
  const port = parseInt(document.getElementById('llm-port').value, 10);
  const ctx = parseInt(document.getElementById('llm-ctx').value, 10);
  const threads = parseInt(document.getElementById('llm-threads').value, 10);
  const ngl = parseInt(document.getElementById('llm-ngl').value, 10);
  const batch = parseInt(document.getElementById('llm-batch').value, 10);
  const body = {
    binary_path: document.getElementById('llm-bin').value.trim(),
    models_dir: document.getElementById('llm-models-dir').value.trim(),
    selected_model: document.getElementById('llm-selected-model').value.trim(),
    host: document.getElementById('llm-host').value.trim() || '127.0.0.1',
    port: Number.isFinite(port) ? port : 8080,
    ctx_size: Number.isFinite(ctx) ? ctx : 4096,
    threads: Number.isFinite(threads) ? threads : 4,
    gpu_layers: Number.isFinite(ngl) ? ngl : 0,
    batch_size: Number.isFinite(batch) ? batch : 512,
    extra_args: parseExtraArgsInput(document.getElementById('llm-extra-args').value),
    allow_non_loopback: document.getElementById('llm-allow-non-loopback').checked,
    auto_sync_fallback: document.getElementById('llm-auto-sync').checked,
  };
  const key = document.getElementById('llm-api-key').value.trim();
  if (key) body.api_key = key;

  const r = await apiFetch('/api/local-llm/config', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body)
  }).then(x => x.json());
  if (!r.ok) return alert('保存失败: ' + (r.error || 'unknown'));
  fillLocalLlmForm(r.config);
  await refreshLocalLlm(false);
  alert('本地引擎配置已保存并校验通过');
}

async function startLocalLlm() {
  const model = document.getElementById('llm-selected-model').value.trim();
  const body = model ? { model } : {};
  const r = await apiFetch('/api/local-llm/start', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body)
  }).then(x => x.json());
  if (!r.ok) return alert('启动失败: ' + (r.error || 'unknown'));
  await refreshLocalLlm(true);
  alert(`已启动本地引擎 (PID ${r.status?.pid || '-'}) -> ${r.status?.endpoint_url || ''}`);
}

async function stopLocalLlm() {
  const r = await apiFetch('/api/local-llm/stop', { method: 'POST' }).then(x => x.json());
  if (!r.ok) return alert('停止失败: ' + (r.error || 'unknown'));
  await refreshLocalLlm(false);
  alert(r.stopped ? `已停止本地引擎 (PID ${r.pid || '-'})` : '当前未运行受管本地引擎');
}

async function deleteLocalLlmModel(relPath) {
  if (!confirm(`确认永久删除模型文件 "${relPath}"？`)) return;
  const encoded = relPath.split('/').map(encodeURIComponent).join('/');
  const r = await apiFetch('/api/local-llm/models/' + encoded, { method: 'DELETE' }).then(x => x.json());
  if (!r.ok) return alert('删除失败: ' + (r.error || 'unknown'));
  if (document.getElementById('llm-selected-model').value.trim() === relPath) {
    document.getElementById('llm-selected-model').value = '';
  }
  refreshLocalLlm(false);
}

async function loadLocalLlmLogs() {
  const out = document.getElementById('llm-logs-output');
  if (!out) return;
  out.style.display = 'block';
  out.textContent = '正在读取引擎日志...';
  try {
    const r = await apiFetch('/api/local-llm/logs?bytes=8192').then(x => x.json());
    out.textContent = r.ok ? (r.log || '(暂无日志输出)') : ('读取失败: ' + (r.error || 'unknown'));
  } catch (e) {
    out.textContent = '请求失败: ' + (e?.message || e);
  }
}
