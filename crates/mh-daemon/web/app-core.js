let currentApprovalId = null;
let sessionInfoCache = null;
let appBootstrapped = false;
window.mhAuthed = false;

let continueSessionId = null;

let promptSum = 0, cacheSum = 0, compSum = 0;
let providersCache = [];
let activeProviderId = 'deepseek';
let skillsCache = [];
let sessionsCache = [];
let selectedSkillDetailId = null;

function consumeFragmentPairCode() {
  const hash = location.hash || '';
  if (!hash.includes('pair=')) return '';
  const m = hash.match(/pair=([A-Za-z0-9\-]+)/);
  history.replaceState({}, '', location.pathname + location.search);
  return m ? m[1] : '';
}

function consumeLegacyQueryToken() {
  const params = new URLSearchParams(location.search);
  const urlTok = params.get('token');
  if (!urlTok) return '';
  params.delete('token');
  const cleanUrl = location.pathname + (params.toString() ? '?' + params.toString() : '') + (location.hash || '');
  history.replaceState({}, '', cleanUrl);
  return urlTok;
}

function apiFetch(url, opts = {}) {
  const headers = Object.assign({}, opts.headers || {});
  const merged = Object.assign({ credentials: 'same-origin' }, opts, { headers });
  return fetch(url, merged).then(resp => {
    if (resp.status === 401 && url !== '/api/pair/me' && url !== '/api/pair/redeem' && url !== '/api/pair/session-from-token') {
      window.mhAuthed = false;
      if (typeof disconnectWs === 'function') disconnectWs();
      showPairLogin('会话已过期或被吊销，请重新配对登录。');
    }
    return resp;
  });
}

function clearPairQrUi() {
  const qrBox = document.getElementById('pair-qr-box');
  const qrHint = document.getElementById('pair-qr-hint');
  const createdBox = document.getElementById('pair-created-box');
  const createdText = document.getElementById('pair-created-text');
  if (qrBox) qrBox.replaceChildren();
  if (qrHint) qrHint.textContent = '';
  if (createdText) createdText.textContent = '';
  if (createdBox) createdBox.style.display = 'none';
}

function showPairLogin(errMsg) {
  clearPairQrUi();
  document.getElementById('pair-login-pane').style.display = 'block';
  document.getElementById('pair-status-pane').style.display = 'none';
  document.getElementById('pair-close-btn').style.display = window.mhAuthed ? 'inline-block' : 'none';
  const errEl = document.getElementById('pair-login-error');
  if (errMsg) {
    errEl.textContent = errMsg;
    errEl.style.display = 'block';
  } else {
    errEl.style.display = 'none';
  }
  document.getElementById('pair-modal').classList.add('open');
}

function closePairModal() {
  if (!window.mhAuthed) return;
  document.getElementById('pair-modal').classList.remove('open');
}

async function openPairModal() {
  if (!window.mhAuthed) {
    showPairLogin('');
    return;
  }
  document.getElementById('pair-login-pane').style.display = 'none';
  document.getElementById('pair-status-pane').style.display = 'block';
  document.getElementById('pair-close-btn').style.display = 'inline-block';
  document.getElementById('pair-modal').classList.add('open');
  await refreshPairStatusModal();
}

async function refreshPairStatusModal() {
  const sumEl = document.getElementById('pair-status-summary');
  const masterBox = document.getElementById('pair-master-actions');
  try {
    const r = await apiFetch('/api/pair/me').then(x => x.json());
    if (!r.ok) {
      sumEl.textContent = '获取会话信息失败: ' + (r.error || 'unknown');
      return;
    }
    sessionInfoCache = r;
    const isMaster = r.principal === 'master';
    const tlsText = r.tls_enabled
      ? `✅ 已启用 HTTPS/WSS (${r.tls_self_signed ? '离线自签名' : '自定义 PEM'})`
      : 'HTTP 明文（仅建议本机 loopback 使用）';
    const fpText = r.tls_fingerprint_sha256 ? `\nTLS SHA-256 指纹：${r.tls_fingerprint_sha256}` : '';
    const sessText = r.session
      ? `\n设备备注：${r.session.label} · 到期：${r.session.expires_at}`
      : '';
    const originFlags = [
      r.allow_lan_origins ? 'LAN' : null,
      r.allow_tailscale_origins ? 'Tailscale' : null,
      r.allow_wireguard_origins ? 'WireGuard' : null,
    ].filter(Boolean);
    const originText = originFlags.length ? originFlags.join(' / ') : '仅 Localhost';
    sumEl.style.whiteSpace = 'pre-wrap';
    sumEl.textContent =
      `凭证类型：${isMaster ? '主控凭证 (Master)' : '短期配对会话 (HttpOnly Cookie)'}${sessText}\n` +
      `传输加密：${tlsText}${fpText}\n` +
      `Origin 白名单：${originText} · 活跃配对会话：${r.active_sessions || 0} 个 · 旧版 ?token=：${r.allow_legacy_query_token ? '开启(已废弃)' : '已禁用'}`;

    if (isMaster) {
      masterBox.style.display = 'block';
      await loadPairedSessionsList();
    } else {
      masterBox.style.display = 'none';
    }
  } catch (e) {
    sumEl.textContent = '查询失败: ' + (e?.message || e);
  }
}

async function loadPairedSessionsList() {
  const el = document.getElementById('pair-sessions-list');
  const r = await apiFetch('/api/pair/sessions').then(x => x.json());
  if (!r.ok) return;
  const list = r.sessions || [];
  if (!list.length) {
    el.innerHTML = '<div class="muted">当前无其他活跃配对会话</div>';
    return;
  }
  el.innerHTML = list.map(s =>
    `<div style="display:flex;justify-content:space-between;align-items:center;padding:6px 0;border-bottom:1px solid var(--border,#273244);">` +
    `<div><b>${esc(s.label)}</b> <span class="muted">${esc(s.client_ip)} · 至 ${esc(s.expires_at)}</span></div>` +
    `<button class="danger sm" onclick="revokePairedSessionFromWeb('${esc(s.session_id)}')">吊销</button></div>`
  ).join('');
}

async function createPairCodeFromWeb() {
  const r = await apiFetch('/api/pair/create', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ ttl_secs: 120, session_ttl_secs: 3600, label: 'Web 签发' })
  }).then(x => x.json());
  if (!r.ok) return alert('生成失败: ' + (r.error || 'unknown'));
  const box = document.getElementById('pair-created-box');
  const textEl = document.getElementById('pair-created-text');
  const qrBox = document.getElementById('pair-qr-box');
  const qrHint = document.getElementById('pair-qr-hint');
  box.style.display = 'block';
  textEl.textContent = `配对码：${r.code}（${r.ttl_secs} 秒内单次有效）\n链接：${r.pair_url}`;
  qrBox.replaceChildren();
  qrHint.textContent = '';
  if (r.pair_url && window.QrRender && typeof window.QrRender.encodeAuto === 'function') {
    try {
      const qr = window.QrRender.encodeAuto(r.pair_url);
      const svg = window.QrRender.renderMatrixSvgElement(qr, { pixelSize: 208 });
      qrBox.appendChild(svg);
      qrHint.textContent = `V${qr.version} · ECC-${qr.ecc} · 扫码打开 #pair= 配对（含 4 模块静区）`;
    } catch (e) {
      qrHint.textContent = '无法生成二维码：' + (e?.message || e);
    }
  } else {
    qrHint.textContent = '二维码组件未加载，请直接复制配对码或链接';
  }
}

async function revokePairedSessionFromWeb(id) {
  await apiFetch('/api/pair/sessions/' + encodeURIComponent(id), { method: 'DELETE' });
  await refreshPairStatusModal();
}

async function revokeAllPairedSessionsFromWeb() {
  if (!confirm('确认吊销全部活跃配对会话？')) return;
  await apiFetch('/api/pair/sessions/revoke-all', { method: 'POST' });
  await refreshPairStatusModal();
}

async function submitPairingCode() {
  const code = (document.getElementById('pair-code-input').value || '').trim();
  const label = (document.getElementById('pair-label-input').value || '').trim() || 'Web Browser';
  if (!code) return showPairLogin('请输入 12 位一次性配对码');
  const r = await fetch('/api/pair/redeem', {
    method: 'POST',
    credentials: 'same-origin',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ code, label, delivery: 'cookie' })
  }).then(x => x.json()).catch(e => ({ ok: false, error: e?.message || '网络错误' }));
  if (!r.ok) return showPairLogin(r.error || '配对码无效或已过期');
  document.getElementById('pair-code-input').value = '';
  window.mhAuthed = true;
  document.getElementById('pair-modal').classList.remove('open');
  bootstrapApp();
}

async function submitMasterTokenExchange() {
  const tok = (document.getElementById('pair-master-input').value || '').trim();
  if (!tok) return showPairLogin('请填写主 Auth Token');
  const ok = await exchangeMasterTokenForCookie(tok);
  document.getElementById('pair-master-input').value = '';
  if (!ok) return showPairLogin('主 Auth Token 无效或已被拒绝');
  window.mhAuthed = true;
  document.getElementById('pair-modal').classList.remove('open');
  bootstrapApp();
}

async function exchangeMasterTokenForCookie(masterToken) {
  try {
    const r = await fetch('/api/pair/session-from-token', {
      method: 'POST',
      credentials: 'same-origin',
      headers: {
        'Content-Type': 'application/json',
        'Authorization': 'Bearer ' + masterToken
      },
      body: JSON.stringify({ label: 'Web Master Exchange' })
    });
    return r.ok;
  } catch {
    return false;
  }
}

async function logoutPairSession() {
  await apiFetch('/api/pair/logout', { method: 'POST' }).catch(() => {});
  window.mhAuthed = false;
  clearPairQrUi();
  if (typeof disconnectWs === 'function') disconnectWs();
  showPairLogin('已退出当前配对会话。');
}

function bootstrapApp() {
  if (appBootstrapped) {
    fetchDevice();
    loadProviders().then(fetchStatus);
    loadSkills();
    loadSessions();
    connectWs();
    return;
  }
  appBootstrapped = true;
  fetchDevice();
  loadProviders().then(fetchStatus);
  loadSkills();
  loadSessions();
  connectWs();
}

async function initAuthAndBoot() {
  // Always strip legacy ?token= and fragment #pair= immediately from address bar.
  const pairFromHash = consumeFragmentPairCode();
  const legacyTok = consumeLegacyQueryToken();
  sessionStorage.removeItem('mh_token');

  if (pairFromHash) {
    const r = await fetch('/api/pair/redeem', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: pairFromHash, label: 'Quick Pair Link', delivery: 'cookie' })
    }).then(x => x.json()).catch(() => ({ ok: false }));
    if (r.ok) {
      window.mhAuthed = true;
      bootstrapApp();
      return;
    }
    showPairLogin('链接中的配对码无效、已使用或已过期，请重新输入。');
    return;
  }

  if (legacyTok) {
    showPairLogin('出于安全策略，已禁用 URL ?token= 自动登录（参数已从地址栏清除）。请使用一次性配对码，或在下方高级选项中手动粘贴主 Token。');
    return;
  }

  const probe = await fetch('/api/pair/me', { credentials: 'same-origin' }).catch(() => null);
  if (probe && probe.ok) {
    sessionInfoCache = await probe.json().catch(() => null);
    window.mhAuthed = true;
    bootstrapApp();
  } else {
    showPairLogin('');
  }
}

function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
}

function setContinueSession(sid) {
  continueSessionId = sid;
  document.getElementById('continue-badge').style.display = sid ? 'inline-block' : 'none';
}
function clearContinue() { setContinueSession(null); }

function switchToLiveView() {
  setReplay(null);
  fetchStatus(false);
  document.getElementById('timeline-title').textContent = '实时轨迹流 (Trajectory)';
  document.getElementById('btn-live-view').style.display = 'none';
  document.getElementById('timeline').innerHTML = '';
}

async function fetchDevice() {
  const pill = document.getElementById('device-pill');
  try {
    const r = await apiFetch('/api/device').then(x => x.json());
    if (r.ok && r.device) {
      const d = r.device;
      const bridgeTag = d.dex_bridge_active ? ' · Bridge' : '';
      pill.textContent = `${d.model} · Android ${d.android_version} · ${d.is_root_available ? 'ROOT' : 'Shell'}${bridgeTag} (${d.transport})`;
      pill.className = 'pill ok';
      const aboutEl = document.getElementById('about-device');
      if (aboutEl) {
        const scr = d.screen ? `${d.screen.width}×${d.screen.height}` : '';
        aboutEl.innerHTML = `MinHarness · Multi-AI & Skill Harness<br/>本机：${esc(d.model)} · Android ${esc(d.android_version)} (SDK ${d.sdk_int}) · ${esc(d.abi)} ${esc(scr)}`;
      }
    } else {
      pill.textContent = '设备未连接: ' + (r.error || 'unknown');
      pill.className = 'pill err';
    }
  } catch {
    pill.textContent = '设备查询失败';
    pill.className = 'pill err';
  }
}

async function loadProviders() {
  try {
    const r = await apiFetch('/api/providers').then(x => x.json());
    if (!r.ok) return;
    providersCache = r.providers || [];
    activeProviderId = r.active_provider || (providersCache[0]?.id || 'deepseek');

    const sel = document.getElementById('provider-select');
    sel.innerHTML = providersCache.map(p =>
      `<option value="${esc(p.id)}" ${p.id === activeProviderId ? 'selected' : ''}>${p.has_credentials ? '● ' : '○ '}${esc(p.name)}</option>`
    ).join('');

    syncModelDatalistForProvider(activeProviderId, r.active_model);
    if (r.reasoning_effort) document.getElementById('effort-select').value = r.reasoning_effort;

    const hint = document.getElementById('codex-detect-hint');
    if (hint) {
      hint.textContent = r.codex_auth_path
        ? `已检测到本机 Codex 凭证：${r.codex_auth_path}`
        : '未检测到本机 ~/.codex/auth.json，可在下方直接粘贴内容导入';
    }
    renderProviderModalList();
  } catch {}
}

function syncModelDatalistForProvider(pid, preferModel) {
  const p = providersCache.find(x => x.id === pid);
  const dl = document.getElementById('model-presets');
  const inp = document.getElementById('model-input');
  if (!p) return;
  const models = p.models || [];
  dl.innerHTML = models.map(m => `<option value="${esc(m)}">${esc(p.name)} · ${esc(m)}</option>`).join('');
  inp.value = preferModel || p.default_model || models[0] || '';
}

async function onProviderQuickSwitch() {
  const pid = document.getElementById('provider-select').value;
  activeProviderId = pid;
  const p = providersCache.find(x => x.id === pid);
  const nextModel = p ? p.default_model : '';
  syncModelDatalistForProvider(pid, nextModel);
  await apiFetch('/api/providers/active', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ provider_id: pid, model: nextModel })
  });
}

async function onModelQuickChange() {
  const pid = document.getElementById('provider-select').value;
  const model = document.getElementById('model-input').value.trim();
  if (!pid || !model) return;
  await apiFetch('/api/providers/active', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ provider_id: pid, model })
  });
}

async function quickRefreshActiveProviderModels() {
  const pid = document.getElementById('provider-select').value;
  const btn = document.getElementById('btn-quick-refresh-models');
  if (!pid || !btn) return;
  btn.disabled = true;
  const oldText = btn.textContent;
  btn.textContent = '…';
  try {
    const r = await apiFetch('/api/providers/' + encodeURIComponent(pid) + '/models', { method: 'POST' }).then(x => x.json());
    if (!r.ok) {
      alert('刷新模型失败: ' + (r.error || '未知错误'));
      return;
    }
    const curVal = document.getElementById('model-input').value.trim();
    await loadProviders();
    if (curVal) document.getElementById('model-input').value = curVal;
    btn.textContent = '✓';
    setTimeout(() => { btn.textContent = oldText; }, 1200);
  } catch (e) {
    alert('刷新模型失败: ' + (e?.message || e));
  } finally {
    btn.disabled = false;
    if (btn.textContent === '…') btn.textContent = oldText;
  }
}

function showStreamDelta(ev) {
  const box = document.getElementById('stream-box');
  const pre = document.getElementById('stream-text');
  box.classList.add('visible');
  if (ev.reasoning_delta) pre.textContent += ev.reasoning_delta;
  if (ev.content_delta) pre.textContent += ev.content_delta;
  pre.scrollTop = pre.scrollHeight;
}
function hideStreamBox() {
  document.getElementById('stream-box').classList.remove('visible');
  document.getElementById('stream-text').textContent = '';
}

async function startTask(overrideTask, practiceSkillId, overrideMaxSteps) {
  const task = (overrideTask ?? document.getElementById('task-input').value).trim();
  if (!task) return alert('请先输入任务描述');
  setReplay(null);
  document.getElementById('timeline-title').textContent = '实时轨迹流 (Trajectory)';
  document.getElementById('btn-live-view').style.display = 'none';
  if (!continueSessionId) {
    promptSum = 0; cacheSum = 0; compSum = 0;
    updateStats(0);
    document.getElementById('timeline').innerHTML = '';
  }
  const chosenSkill = document.getElementById('skill-select').value;
  const chosenProfile = document.getElementById('profile-select')?.value || '';
  const payload = {
    task,
    provider_id: document.getElementById('provider-select').value,
    mode: document.getElementById('mode-select').value,
    model: document.getElementById('model-input').value.trim(),
    reasoning_effort: document.getElementById('effort-select').value,
    skill_ids: chosenSkill ? [chosenSkill] : [],
    virtual_display: !!document.getElementById('chk-vdisplay')?.checked
  };
  if (chosenProfile) payload.profile = chosenProfile;
  if (practiceSkillId) payload.practice_skill_id = practiceSkillId;
  if (continueSessionId) payload.session_id = continueSessionId;
  if (overrideMaxSteps !== undefined && overrideMaxSteps !== null) payload.max_steps = overrideMaxSteps;
  if (await launchTask(payload) && !overrideTask) document.getElementById('task-input').value = '';
}

function continueFromMaxSteps(sid, overrideMaxSteps) {
  if (document.getElementById('btn-start').disabled) {
    return alert('已有任务正在运行，请先停止');
  }
  if (sid) setContinueSession(sid);
  const prompt = overrideMaxSteps === 0
    ? '继续执行（不限步数），请接着当前进度完成未完成的任务'
    : '继续执行，请接着当前进度完成未完成的任务';
  startTask(prompt, null, overrideMaxSteps);
}

async function observeNow() {
  setReplay(null);
  const tl = document.getElementById('timeline');
  tl.innerHTML = '<div class="muted">正在抓取手机界面...</div>';
  const r = await apiFetch('/api/observe').then(x => x.json());
  if (!r.ok) {
    tl.innerHTML = `<div class="event"><span class="badge fail">ERROR</span><pre>${esc(r.error)}</pre></div>`;
    return;
  }
  const mime = r.screenshot_mime || 'image/png';
  const imgHtml = r.screenshot_b64 ? `<img class="thumb" src="data:${esc(mime)};base64,${r.screenshot_b64}" />` : '';
  tl.innerHTML = `
    <div class="event">
      <div class="event-head">
        <span class="badge ok">LIVE OBSERVE · ${r.capture_ms}ms</span>
        <span class="muted">${esc(r.foreground_package)} (${r.node_count} nodes)</span>
      </div>
      ${imgHtml}
      <pre>${esc(r.ui_text)}</pre>
    </div>`;
}

function showApproval(req) {
  currentApprovalId = req.request_id;
  const riskMap = {
    low: ' [低危·只读]',
    medium: ' [中危]',
    high: ' [高危]',
    critical: ' [极高危]'
  };
  const riskKey = req.risk ? String(req.risk).toLowerCase() : '';
  const riskTag = riskMap[riskKey] || (req.risk ? ` [${req.risk.toUpperCase()}]` : '');
  const reasonEl = document.getElementById('approval-reason');
  reasonEl.style.whiteSpace = 'pre-wrap';
  reasonEl.style.lineHeight = '1.5';
  reasonEl.textContent = `第 ${req.step} 步${riskTag}：${req.reason}`;
  const act = req.action;
  if (act && act.action === 'shell') {
    const prefix = act.as_root ? '[ROOT] $ ' : '$ ';
    document.getElementById('approval-action').textContent = prefix + (act.command || '');
  } else {
    document.getElementById('approval-action').textContent = JSON.stringify(act, null, 2);
  }
  const optBox = document.getElementById('approval-options');
  if (optBox) {
    optBox.innerHTML = '';
    const opts = Array.isArray(req.options) ? req.options.filter(Boolean) : [];
    if (opts.length > 0) {
      optBox.style.display = 'flex';
      for (const opt of opts) {
        const chip = document.createElement('button');
        chip.type = 'button';
        chip.className = 'chip';
        chip.textContent = String(opt);
        chip.addEventListener('click', () => sendApproval(true, false, String(opt)));
        optBox.appendChild(chip);
      }
    } else {
      optBox.style.display = 'none';
    }
  }
  const scopeBtn = document.getElementById('btn-approve-scope');
  if (scopeBtn) {
    scopeBtn.style.display = req.scope_key ? 'inline-block' : 'none';
  }
  document.getElementById('approval-note').value = '';
  document.getElementById('approval-box').classList.add('visible');
}

async function sendApproval(approved, allowSessionScope = false, overrideNote = null) {
  if (!currentApprovalId) return;
  const inputVal = document.getElementById('approval-note').value.trim();
  const note = overrideNote !== null ? overrideNote : (inputVal || null);
  await apiFetch('/api/approvals/' + encodeURIComponent(currentApprovalId), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ approved, note, allow_session_scope: !!allowSessionScope })
  });
  currentApprovalId = null;
  document.getElementById('approval-box').classList.remove('visible');
}

function updateStats(step) {
  if (step !== undefined) document.getElementById('st-steps').textContent = step;
  const pct = promptSum > 0 ? Math.round((cacheSum / promptSum) * 100) : 0;
  document.getElementById('st-cache').textContent = `${promptSum} / ${pct}%`;
  document.getElementById('st-comp').textContent = compSum;
}

function renderEvent(ev, sessionId, isReplay) {
  const tl = document.getElementById('timeline');
  const t = ev.type;
  if (t === 'action_starting') return;
  if (t === 'model_delta') {
    if (!isReplay) showStreamDelta(ev);
    return;
  }

  const div = document.createElement('div');
  div.className = 'event';

  if (t === 'session_started') {
    if (!isReplay) setContinueSession(sessionId);
    div.innerHTML = `<div class="event-head"><span class="badge ok">START</span><span class="muted">${esc(ev.model)} · ${esc(ev.mode)}</span></div><div><b>${esc(ev.task)}</b></div>`;
  } else if (t === 'turn_started') {
    div.innerHTML = `<div class="event-head"><span class="badge ok">TURN #${ev.turn_index}</span></div><div><b>${esc(ev.task)}</b></div>`;
  } else if (t === 'skill_activated') {
    div.innerHTML = `<div class="event-head"><span class="badge purple">SKILL ACTIVE #${ev.step}</span><span class="muted">${esc(ev.skill_id)}</span></div><div>已载入技能：<b>${esc(ev.skill_name)}</b></div>`;
  } else if (t === 'skill_cultivated') {
    if (!isReplay) loadSkills();
    div.innerHTML = `<div class="event-head"><span class="badge purple">SKILL ${esc(ev.action).toUpperCase()}</span><span class="muted">v${ev.version}</span></div><div>🌱 技能 <b>${esc(ev.skill_name)}</b> (<code>${esc(ev.skill_id)}</code>) 已更新！</div>`;
  } else if (t === 'macro_started') {
    div.innerHTML = `<div class="event-head"><span class="badge ok">⚡ MACRO</span><span class="muted">${ev.total_steps} steps · ${ev.auto_complete ? '零 Token 直出' : '收集后交 LLM'}</span></div><div>开始确定性执行技能宏 <b>${esc(ev.skill_name)}</b></div>`;
  } else if (t === 'macro_completed') {
    div.innerHTML = `<div class="event-head"><span class="badge ok">⚡ MACRO DONE</span><span class="muted">${ev.executed_steps}/${ev.total_steps} · ${ev.duration_ms}ms</span></div><div>确定性宏 <code>${esc(ev.skill_id)}</code> 执行完成</div>`;
  } else if (t === 'macro_fallback') {
    div.innerHTML = `<div class="event-head"><span class="badge warn">⚠️ MACRO FALLBACK → LLM</span><span class="muted">step ${ev.failed_step}/${ev.total_steps}</span></div><div>${esc(ev.reason)}</div>`;
  } else if (t === 'step_observed') {
    const img = ev.screenshot_file
      ? `<img class="thumb" src="/api/sessions/${encodeURIComponent(sessionId)}/screenshots/${encodeURIComponent(ev.screenshot_file)}" loading="lazy" />`
      : '';
    div.innerHTML = `
      <div class="event-head">
        <span class="badge">OBSERVE #${ev.step}</span>
        <span class="muted">${esc(ev.foreground_package)} · ${ev.node_count} nodes · ${ev.capture_ms}ms</span>
      </div>
      ${img}
      <details><summary>展开精简 UI 树 (${ev.node_count} 节点)</summary><pre>${esc(ev.ui_text)}</pre></details>`;
  } else if (t === 'model_responded') {
    if (!isReplay) hideStreamBox();
    if (ev.usage) {
      promptSum += ev.usage.prompt_tokens || 0;
      cacheSum += ev.usage.prompt_cache_hit_tokens || 0;
      compSum += ev.usage.completion_tokens || 0;
      updateStats(ev.step);
    }
    const calls = (ev.tool_calls || []).map(c => `${c.function.name}(${c.function.arguments})`).join('\n');
    const reasonHtml = ev.reasoning ? `<details><summary>思考过程</summary><pre>${esc(ev.reasoning)}</pre></details>` : '';
    const contentHtml = ev.content ? `<div style="margin-top:4px;">${esc(ev.content)}</div>` : '';
    const roleLabelMap = { planner: '规划脑', executor: '执行脑', vision: '视觉眼', primary: '主模型' };
    const roleBadge = (ev.model_role && ev.model_role !== 'primary')
      ? `<span class="badge purple">${esc(roleLabelMap[ev.model_role] || ev.model_role)} · ${esc(ev.model || '')}</span>`
      : (ev.model ? `<span class="muted">${esc(ev.model)}</span>` : '');
    div.innerHTML = `
      <div class="event-head">
        <span class="badge">MODEL #${ev.step}</span>
        ${roleBadge}
        <span class="muted">${ev.latency_ms}ms · cache_hit=${ev.usage?.prompt_cache_hit_tokens ?? 0}</span>
      </div>
      ${reasonHtml}${contentHtml}
      ${calls ? `<pre>${esc(calls)}</pre>` : ''}`;
  } else if (t === 'action_executed') {
    div.innerHTML = `
      <div class="event-head">
        <span class="badge ${ev.ok ? 'ok' : 'fail'}">ACTION #${ev.step} · ${ev.ok ? 'OK' : 'ERR'}</span>
        <span class="muted">${ev.duration_ms}ms</span>
      </div>
      <div style="white-space:pre-wrap;">${esc(ev.output)}</div>`;
  } else if (t === 'approval_requested') {
    if (!isReplay) showApproval({ ...ev, session_id: sessionId });
    div.innerHTML = `<div class="event-head"><span class="badge warn">APPROVAL #${ev.step}</span></div><div>${esc(ev.reason)}</div>`;
  } else if (t === 'retry_notice') {
    div.innerHTML = `<div class="event-head"><span class="badge warn">RETRY #${ev.attempt}</span></div><div>${esc(ev.reason)}（${ev.wait_ms}ms 后重试）</div>`;
  } else if (t === 'context_compacted') {
    const meta = [ev.strategy, ev.compaction_id].filter(Boolean).join(' · ');
    div.innerHTML = `<div class="event-head"><span class="badge">COMPACT #${ev.step}</span><span class="muted">${esc(meta)}</span></div><div>已压缩 ${ev.compacted_messages} 条历史消息，释放 ${ev.saved_chars} 字符（保留前缀 KV 缓存兼容边界）</div>`;
  } else if (t === 'output_spilled') {
    div.innerHTML = `<div class="event-head"><span class="badge">SPILL #${ev.step}</span><span class="muted">${esc(ev.tool_name)} · id=${esc(ev.spill_id)}</span></div><div>长输出已溢写至磁盘（${ev.total_lines} 行 / ${ev.total_chars} 字 -> 内联 ${ev.inline_chars} 字），模型可按需分段检索</div>`;
  } else if (t === 'memory_updated') {
    div.innerHTML = `<div class="event-head"><span class="badge purple">MEMORY ${esc(ev.action).toUpperCase()}</span><span class="muted">[${esc(ev.category)}] ${esc(ev.memory_id)}</span></div><div>🧠 小本本记忆 <b>${esc(ev.key)}</b></div>`;
  } else if (t === 'session_forked') {
    div.innerHTML = `<div class="event-head"><span class="badge ok">FORK</span><span class="muted">from ${esc(ev.parent_session_id)} @ step ${ev.forked_from_step}</span></div><div>🔀 已从父会话第 ${ev.forked_from_step} 步检查点分叉</div>`;
  } else if (t === 'todo_updated') {
    const total = Number(ev.total || 0);
    const completed = Number(ev.completed || 0);
    const pct = total > 0 ? Math.min(100, Math.round((completed * 100) / total)) : 0;
    const rows = (Array.isArray(ev.items) ? ev.items : []).map(it => {
      const st = String(it.status || 'pending').toLowerCase();
      const icon = st === 'completed' ? '✅' : (st === 'in_progress' ? '🔄' : (st === 'failed' || st === 'cancelled' ? '❌' : '⬜'));
      return `<div style="font-size:12px;margin:2px 0;">${icon} ${esc(it.title)}</div>`;
    }).join('');
    div.innerHTML = `
      <div class="event-head">
        <span class="badge ok">TODO ${completed}/${total}</span>
        <span class="muted">${esc(ev.active_title || ('step #' + ev.step))}</span>
      </div>
      <div class="xp-bar" style="margin-bottom:6px;"><div class="xp-fill" style="width:${pct}%"></div></div>
      ${rows}`;
  } else if (t === 'job_updated') {
    const st = String(ev.status || '').toLowerCase();
    const cls = st === 'completed' ? 'ok' : (st === 'failed' || st === 'cancelled' ? 'fail' : 'warn');
    div.innerHTML = `
      <div class="event-head">
        <span class="badge ${cls}">JOB · ${esc(st.toUpperCase())}</span>
        <span class="muted">${esc(ev.kind)} · ${esc(ev.job_id)}</span>
      </div>
      <div><b>${esc(ev.label)}</b></div>
      ${ev.output_preview ? `<pre>${esc(ev.output_preview)}</pre>` : ''}`;
    if (!isReplay && st === 'running' && ev.job_id) {
      const row = document.createElement('div');
      row.className = 'row';
      row.style.marginTop = '8px';
      const cancelBtn = document.createElement('button');
      cancelBtn.className = 'danger sm';
      cancelBtn.textContent = '⏹ 取消后台任务';
      cancelBtn.addEventListener('click', () => cancelBackgroundJob(ev.job_id, cancelBtn));
      row.appendChild(cancelBtn);
      div.appendChild(row);
    }
  } else if (t === 'subagent_event') {
    const vdTag = ev.virtual_display ? ' · 虚拟屏隔离' : '';
    div.innerHTML = `
      <div class="event-head">
        <span class="badge purple">SUBAGENT #${ev.step}</span>
        <span class="muted">${esc(ev.model)} · ${esc(ev.profile)}${vdTag} · ${esc(ev.status)}</span>
      </div>
      <div style="white-space:pre-wrap;">${esc(ev.summary)}</div>`;
  } else if (t === 'user_steered' || t === 'steer_undelivered') {
    div.innerHTML = `
      <div class="event-head">
        <span class="badge warn">插话 ${esc(ev.steer_id || "")}</span>
        <span class="muted">${t === 'user_steered' ? '已应用' : '未送达'}</span>
      </div>
      <div style="white-space:pre-wrap;">${esc(ev.text)}</div>`;
  } else if (t === 'stuck_warning') {
    div.innerHTML = `<div class="event-head"><span class="badge warn">STUCK #${ev.step}</span></div><div>检测到界面停滞/循环（count=${ev.identical_count}），已自动注入策略切换提示</div>`;
  } else if (t === 'session_finished') {
    if (!isReplay) { loadSessions(); loadSkills(); }
    const statusMap = {
      completed: '已完成',
      max_steps_reached: '已达步数上限',
      cancelled: '已取消',
      failed: '执行失败'
    };
    const isMaxSteps = ev.status === 'max_steps_reached';
    const badgeCls = ev.status === 'completed' ? 'ok' : (isMaxSteps || ev.status === 'cancelled' ? 'warn' : 'fail');
    const statusLabel = statusMap[ev.status] || ev.status;
    let summaryText = ev.summary || '';
    if (isMaxSteps && (!summaryText || summaryText.startsWith('reached max_steps'))) {
      summaryText = `已达到单次任务步数上限（已执行 ${ev.total_steps || 0} 步），任务已暂停。点击下方按钮可接着当前进度继续运行。`;
    }
    const continueBtns = isMaxSteps
      ? `<button class="success sm" onclick="continueFromMaxSteps('${esc(sessionId)}', null)">▶ 继续执行</button>
         <button class="secondary sm" onclick="continueFromMaxSteps('${esc(sessionId)}', 0)">∞ 无限制继续</button>`
      : '';
    div.innerHTML = `
      <div class="event-head">
        <span class="badge ${badgeCls}">任务结束 · ${esc(statusLabel)}</span>
        <span class="muted">steps=${ev.total_steps}</span>
      </div>
      <div style="white-space:pre-wrap;"><b>${esc(summaryText)}</b></div>
      <div class="row" style="margin-top:8px;">
        ${continueBtns}
        <button class="purple sm" onclick="openCultivateFromSession('${esc(sessionId)}')">🌱 从本次轨迹提炼培养 Skill</button>
      </div>`;
    const cards = Array.isArray(ev.action_cards) ? ev.action_cards : [];
    if (cards.length > 0) {
      const cardRow = document.createElement('div');
      cardRow.className = 'chip-row';
      cardRow.style.marginTop = '8px';
      for (const c of cards) {
        if (!c || !c.label || !c.prompt) continue;
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'chip';
        btn.textContent = '✨ ' + String(c.label);
        btn.title = String(c.prompt);
        btn.addEventListener('click', () => runActionCard(String(c.prompt), sessionId));
        cardRow.appendChild(btn);
      }
      div.appendChild(cardRow);
    }
  } else {
    div.innerHTML = `<pre>${esc(JSON.stringify(ev, null, 2))}</pre>`;
  }

  tl.appendChild(div);
  if (!isReplay) div.scrollIntoView({ behavior: 'smooth', block: 'end' });
}

