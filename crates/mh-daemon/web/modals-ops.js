// === VirtualDisplay, Forensics & MCP Modals ===
function openVDisplayModal() {
  document.getElementById('vdisplay-modal').classList.add('open');
  refreshVDisplayState();
}
function closeVDisplayModal() {
  document.getElementById('vdisplay-modal').classList.remove('open');
}
async function refreshVDisplayState() {
  const el = document.getElementById('vd-status-line');
  const img = document.getElementById('vd-preview-img');
  try {
    const r = await apiFetch('/api/vdisplay').then(x => x.json());
    if (r.active) {
      el.textContent = `已激活 VirtualDisplay #${r.display_id} (${r.width}×${r.height} @ ${r.dpi}dpi, tier=${r.tier}) · 当前动作路由：${r.routed_to_virtual ? '后台虚拟屏' : '主屏 Display 0'}`;
      img.src = `/api/vdisplay/screenshot?t=${Date.now()}`;
      img.onload = () => { img.style.display = 'block'; };
      img.onerror = () => { img.style.display = 'none'; };
    } else {
      el.textContent = `未创建虚拟屏 · 当前动作路由：主屏 Display ${r.active_display_id || 0}`;
      img.style.display = 'none';
    }
  } catch (e) {
    el.textContent = '查询虚拟屏失败: ' + (e?.message || e);
  }
}
async function controlVDisplay(operation) {
  const r = await apiFetch('/api/vdisplay', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ operation })
  }).then(x => x.json());
  if (!r.ok) return alert('虚拟屏操作失败: ' + r.error);
  refreshVDisplayState();
}

function openForensicsModal() {
  document.getElementById('forensics-modal').classList.add('open');
}
function closeForensicsModal() {
  document.getElementById('forensics-modal').classList.remove('open');
}
async function runForensics() {
  const btn = document.getElementById('btn-run-forensics');
  const out = document.getElementById('forensics-output');
  const focus = document.getElementById('fr-focus').value;
  const pkg = document.getElementById('fr-pkg').value.trim();
  const secs = document.getElementById('fr-secs').value;
  btn.disabled = true;
  btn.textContent = '采样中...';
  out.textContent = '正在执行只读 Root 法医采样，请稍候...';
  try {
    const qs = new URLSearchParams({ focus, sample_secs: secs });
    if (pkg) qs.set('package_name', pkg);
    const r = await apiFetch('/api/forensics?' + qs.toString()).then(x => x.json());
    out.textContent = r.ok ? (r.report || '') : ('诊断失败: ' + (r.error || 'unknown'));
  } catch (e) {
    out.textContent = '请求失败: ' + (e?.message || e);
  } finally {
    btn.disabled = false;
    btn.textContent = '▶ 立即采样诊断';
  }
}

async function openMcpModal() {
  document.getElementById('mcp-modal').classList.add('open');
  loadMcpClients();
  loadSshHosts();
  try {
    const [mcp, dev] = await Promise.all([
      apiFetch('/api/mcp/info').then(x => x.json()),
      apiFetch('/api/dev/status').then(x => x.json()).catch(() => ({}))
    ]);
    if (mcp.ok) {
      document.getElementById('mcp-endpoint').value = mcp.endpoint || '';
      document.getElementById('mcp-adb-cmd').value = mcp.adb_forward_cmd || '';
      document.getElementById('mcp-config-json').value = JSON.stringify(mcp.client_config || {}, null, 2);
    }
    const sdkEl = document.getElementById('mcp-sdk-status');
    if (dev.ok) {
      sdkEl.textContent = `核心编译链：${dev.ready ? '✅ 已就绪' : '⚠️ 未安装'} · Xposed API 82 (LSPosed)：${dev.xposed_ready ? '✅ 已就绪' : '⚠️ 缺失 xposed-api-82.jar'} · 工程数：${(dev.projects || []).length}`;
    } else {
      sdkEl.textContent = '无法获取本地 SDK 状态: ' + (dev.error || 'unknown');
    }
  } catch (e) {
    document.getElementById('mcp-sdk-status').textContent = '加载失败: ' + (e?.message || e);
  }
}
function closeMcpModal() {
  document.getElementById('mcp-modal').classList.remove('open');
}
async function copyMcpConfig() {
  const txt = document.getElementById('mcp-config-json').value;
  if (!txt) return;
  await navigator.clipboard?.writeText(txt);
  alert('已复制 MCP 客户端 JSON 配置到剪贴板');
}

// === Phase 1-3: Memory, Fork/Compact, Jobs, ActionCards & External MCP Clients ===
async function cancelBackgroundJob(jobId, btn) {
  if (!jobId) return;
  if (btn) btn.disabled = true;
  const r = await apiFetch('/api/jobs/' + encodeURIComponent(jobId) + '/cancel', { method: 'POST' }).then(x => x.json());
  if (!r.ok) alert('取消后台任务失败: ' + (r.error || 'unknown'));
}

function runActionCard(prompt, sessionId) {
  if (document.getElementById('btn-start').disabled) return alert('已有任务正在运行，请先停止');
  if (sessionId) setContinueSession(sessionId);
  startTask(prompt);
}

async function forkSessionPrompt(sessionId) {
  let hint = '';
  try {
    const cp = await apiFetch('/api/sessions/' + encodeURIComponent(sessionId) + '/checkpoints').then(x => x.json());
    if (cp.ok && Array.isArray(cp.steps) && cp.steps.length > 0) {
      hint = `可用检查点步数：${cp.steps.join(', ')}\n`;
    }
  } catch {}
  const raw = prompt(`${hint}从第几步检查点分叉新会话？（留空则从最新一步分叉）`, '');
  if (raw === null) return;
  const body = {};
  const trimmed = raw.trim();
  if (trimmed !== '') {
    const step = parseInt(trimmed, 10);
    if (!Number.isFinite(step) || step < 1) return alert('请输入有效正整数步数，或留空');
    body.step = step;
  }
  const r = await apiFetch('/api/sessions/' + encodeURIComponent(sessionId) + '/fork', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body)
  }).then(x => x.json());
  if (!r.ok) return alert('分叉失败: ' + (r.error || 'unknown'));
  const forkedId = r.session?.session_id;
  await loadSessions();
  if (forkedId) replaySession(forkedId);
}

async function compactSessionNow(sessionId) {
  const r = await apiFetch('/api/sessions/' + encodeURIComponent(sessionId) + '/compact', { method: 'POST' }).then(x => x.json());
  if (!r.ok) return alert('压缩失败: ' + (r.error || 'unknown'));
  if (!r.compacted) return alert(r.reason || '当前历史较短，暂无需压缩');
  alert(`压缩成功（策略：${r.strategy}）：压缩 ${r.compacted_messages} 条消息，节省 ${r.saved_chars} 字符！`);
}

function openMemoryModal() {
  document.getElementById('memory-modal').classList.add('open');
  loadMemories();
}
function closeMemoryModal() {
  document.getElementById('memory-modal').classList.remove('open');
}

async function loadMemories() {
  const box = document.getElementById('memory-list');
  const cat = document.getElementById('mem-filter-cat')?.value || '';
  const q = (document.getElementById('mem-filter-q')?.value || '').trim();
  const qs = new URLSearchParams();
  if (cat) qs.set('category', cat);
  if (q) qs.set('q', q);
  try {
    const r = await apiFetch('/api/memories' + (qs.toString() ? '?' + qs.toString() : '')).then(x => x.json());
    if (!r.ok) { box.textContent = '加载失败: ' + (r.error || 'unknown'); return; }
    const list = r.memories || [];
    if (!list.length) { box.innerHTML = '<div class="muted">暂无匹配的记忆条目</div>'; return; }
    box.innerHTML = '';
    for (const m of list) {
      const card = document.createElement('div');
      card.className = 'list-card';
      const info = document.createElement('div');
      info.style.flex = '1';
      const tags = (m.tags || []).length ? ` <span class="muted">(${esc(m.tags.join(', '))})</span>` : '';
      info.innerHTML = `<div><span class="badge purple">${esc(m.category)}</span> <b>${esc(m.key)}</b>${tags}</div><div style="margin-top:4px;white-space:pre-wrap;">${esc(m.content)}</div>`;
      const del = document.createElement('button');
      del.className = 'danger sm';
      del.textContent = '删';
      del.addEventListener('click', (e) => { e.stopPropagation(); deleteMemoryItem(m.id); });
      card.appendChild(info);
      card.appendChild(del);
      box.appendChild(card);
    }
  } catch (e) {
    box.textContent = '加载失败: ' + (e?.message || e);
  }
}

async function saveMemoryForm() {
  const category = document.getElementById('mem-cat').value;
  const key = document.getElementById('mem-key').value.trim();
  const content = document.getElementById('mem-content').value.trim();
  const tags = document.getElementById('mem-tags').value.split(',').map(s => s.trim()).filter(Boolean);
  if (!key || !content) return alert('请填写记忆标题与内容');
  const r = await apiFetch('/api/memories', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ category, key, content, tags })
  }).then(x => x.json());
  if (!r.ok) return alert('保存失败: ' + (r.error || 'unknown'));
  document.getElementById('mem-key').value = '';
  document.getElementById('mem-content').value = '';
  document.getElementById('mem-tags').value = '';
  loadMemories();
}

async function deleteMemoryItem(id) {
  if (!confirm('确认删除该持久记忆？')) return;
  const r = await apiFetch('/api/memories/' + encodeURIComponent(id), { method: 'DELETE' }).then(x => x.json());
  if (!r.ok) return alert('删除失败: ' + (r.error || 'unknown'));
  loadMemories();
}

async function loadMcpClients() {
  const box = document.getElementById('mcp-clients-list');
  if (!box) return;
  try {
    const r = await apiFetch('/api/mcp/clients').then(x => x.json());
    if (!r.ok) { box.textContent = '加载失败: ' + (r.error || 'unknown'); return; }
    const clients = r.clients || [];
    if (!clients.length) { box.innerHTML = '<div class="muted">暂未配置外部 MCP 服务</div>'; return; }
    box.innerHTML = '';
    for (const c of clients) {
      const card = document.createElement('div');
      card.className = 'list-card';
      const info = document.createElement('div');
      info.style.flex = '1';
      const tok = c.has_token ? ` · Token:${esc(c.token_preview)}` : '';
      const grp = c.group ? `[${esc(c.group)}] ` : '';
      const allow = (c.tool_allowlist || []).length ? ` · 白名单:${esc(c.tool_allowlist.join(','))}` : '';
      const cacheInfo = c.cached_tools_count != null ? ` · 缓存:${c.cached_tools_count}工具/${c.last_probe_latency_ms || 0}ms` : '';
      info.innerHTML = `<div><b>${grp}${esc(c.name || c.id)}</b> <code>${esc(c.id)}</code></div><div class="muted">${esc(c.endpoint)}${tok}${allow}${cacheInfo}</div>${c.description ? `<div class="muted">${esc(c.description)}</div>` : ''}`;
      const btns = document.createElement('div');
      btns.style.display = 'flex';
      btns.style.gap = '4px';
      const probeBtn = document.createElement('button');
      probeBtn.className = 'secondary sm';
      probeBtn.textContent = '🔍 探测';
      probeBtn.addEventListener('click', (e) => { e.stopPropagation(); probeMcpClient(c.id); });
      const delBtn = document.createElement('button');
      delBtn.className = 'danger sm';
      delBtn.textContent = '删';
      delBtn.addEventListener('click', (e) => { e.stopPropagation(); deleteMcpClient(c.id); });
      btns.appendChild(probeBtn);
      btns.appendChild(delBtn);
      card.appendChild(info);
      card.appendChild(btns);
      box.appendChild(card);
    }
  } catch (e) {
    box.textContent = '加载失败: ' + (e?.message || e);
  }
}

async function saveMcpClient() {
  const id = document.getElementById('mcp-c-id').value.trim();
  const name = document.getElementById('mcp-c-name').value.trim();
  const endpoint = document.getElementById('mcp-c-endpoint').value.trim();
  const bearer_token = document.getElementById('mcp-c-token').value.trim();
  const description = document.getElementById('mcp-c-desc').value.trim();
  const group = document.getElementById('mcp-c-group').value;
  const tags = document.getElementById('mcp-c-tags').value.split(',').map(s => s.trim()).filter(Boolean);
  const tool_allowlist = document.getElementById('mcp-c-allow').value.split(',').map(s => s.trim()).filter(Boolean);
  if (!id || !endpoint) return alert('请填写 Server ID 与 Endpoint URL');
  const r = await apiFetch('/api/mcp/clients', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ id, name, endpoint, bearer_token, description, group, tags, tool_allowlist })
  }).then(x => x.json());
  if (!r.ok) return alert('保存失败: ' + (r.error || 'unknown'));
  document.getElementById('mcp-c-token').value = '';
  loadMcpClients();
}

async function probeAllMcpClients() {
  const r = await apiFetch('/api/mcp/clients/probe-all', { method: 'POST' }).then(x => x.json());
  if (!r.ok) return alert('批量探测失败: ' + (r.error || 'unknown'));
  const lines = (r.reports || []).map(x => `${x.ok ? '✅' : '❌'} ${x.server_id} [${x.group}] ${x.ok ? (x.tools_count + '工具 ' + x.latency_ms + 'ms') : (x.error || 'err')}`);
  alert(`MCP 批量探测：${r.online}/${r.total} 在线\n` + (lines.join('\n') || '(无)'));
  loadMcpClients();
}

async function loadSshHosts() {
  const box = document.getElementById('ssh-hosts-list');
  if (!box) return;
  try {
    const r = await apiFetch('/api/ssh/hosts').then(x => x.json());
    if (!r.ok) { box.textContent = '加载失败: ' + (r.error || 'unknown'); return; }
    const hosts = r.hosts || [];
    if (!hosts.length) { box.innerHTML = '<div class="muted">暂未登记 SSH 主机</div>'; return; }
    box.innerHTML = '';
    for (const h of hosts) {
      const card = document.createElement('div');
      card.className = 'list-card';
      const info = document.createElement('div');
      info.style.flex = '1';
      info.innerHTML = `<div><b>[${esc(h.group || 'server')}] ${esc(h.name || h.id)}</b> <code>${esc(h.id)}</code></div><div class="muted">${esc(h.user)}@${esc(h.host)}:${h.port} · key=${esc(h.identity_file)} · verify=${!!h.verify_host_key}</div>`;
      const btns = document.createElement('div');
      btns.style.display = 'flex';
      btns.style.gap = '4px';
      const pb = document.createElement('button');
      pb.className = 'secondary sm';
      pb.textContent = '🔍 探测';
      pb.addEventListener('click', (e) => { e.stopPropagation(); probeSshHost(h.id); });
      const db = document.createElement('button');
      db.className = 'danger sm';
      db.textContent = '删';
      db.addEventListener('click', (e) => { e.stopPropagation(); deleteSshHost(h.id); });
      btns.appendChild(pb);
      btns.appendChild(db);
      card.appendChild(info);
      card.appendChild(btns);
      box.appendChild(card);
    }
  } catch (e) {
    box.textContent = '加载失败: ' + (e?.message || e);
  }
}

async function saveSshHost() {
  const id = document.getElementById('ssh-h-id').value.trim();
  const name = document.getElementById('ssh-h-name').value.trim();
  const host = document.getElementById('ssh-h-host').value.trim();
  const port = parseInt(document.getElementById('ssh-h-port').value, 10) || 22;
  const user = document.getElementById('ssh-h-user').value.trim();
  const identity_file = document.getElementById('ssh-h-key').value.trim();
  const group = document.getElementById('ssh-h-group').value;
  const tags = document.getElementById('ssh-h-tags').value.split(',').map(s => s.trim()).filter(Boolean);
  const verify_host_key = document.getElementById('ssh-h-verify').checked;
  const description = document.getElementById('ssh-h-desc').value.trim();
  if (!id || !host || !user || !identity_file) return alert('请填写 Host ID、主机、用户名与私钥路径');
  const r = await apiFetch('/api/ssh/hosts', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ id, name, host, port, user, identity_file, verify_host_key, group, tags, description })
  }).then(x => x.json());
  if (!r.ok) return alert('保存失败: ' + (r.error || 'unknown'));
  loadSshHosts();
}

async function probeSshHost(id) {
  const r = await apiFetch('/api/ssh/hosts/' + encodeURIComponent(id) + '/probe', { method: 'POST' }).then(x => x.json());
  if (!r.ok) return alert('SSH 探测失败: ' + (r.error || 'unknown'));
  alert(`SSH ${id} 连通 (${r.report.latency_ms}ms):\n${r.report.remote_banner}`);
}

async function probeAllSshHosts() {
  const r = await apiFetch('/api/ssh/hosts/probe-all', { method: 'POST' }).then(x => x.json());
  if (!r.ok) return alert('批量探测失败: ' + (r.error || 'unknown'));
  const lines = (r.reports || []).map(x => `${x.ok ? '✅' : '❌'} ${x.host_id} [${x.group}] ${x.ok ? (x.remote_banner + ' (' + x.latency_ms + 'ms)') : (x.error || 'err')}`);
  alert(`SSH 批量探测：${r.online}/${r.total} 在线\n` + (lines.join('\n') || '(无)'));
}

async function deleteSshHost(id) {
  if (!confirm(`确认移除 SSH 主机 ${id}？`)) return;
  const r = await apiFetch('/api/ssh/hosts/' + encodeURIComponent(id), { method: 'DELETE' }).then(x => x.json());
  if (!r.ok) return alert('移除失败: ' + (r.error || 'unknown'));
  loadSshHosts();
}

async function probeMcpClient(id) {
  const r = await apiFetch('/api/mcp/clients/' + encodeURIComponent(id) + '/probe', { method: 'POST' }).then(x => x.json());
  if (!r.ok) return alert('探测失败: ' + (r.error || 'unknown'));
  const tools = (r.tools || []).map(t => `• ${t.name}: ${t.description || '-'}`).join('\n') || '(无暴露工具)';
  alert(`服务器 ${id} 探测成功，共 ${(r.tools || []).length} 个工具：\n${tools}`);
}

async function deleteMcpClient(id) {
  if (!confirm(`确认移除外部 MCP 服务 ${id}？`)) return;
  const r = await apiFetch('/api/mcp/clients/' + encodeURIComponent(id), { method: 'DELETE' }).then(x => x.json());
  if (!r.ok) return alert('移除失败: ' + (r.error || 'unknown'));
  loadMcpClients();
}

function openChannelsModal() { document.getElementById('channels-modal').classList.add('open'); loadChannels(); }
function closeChannelsModal() { document.getElementById('channels-modal').classList.remove('open'); }
async function loadChannels() {
  const box = document.getElementById('channels-list');
  if (!box) return;
  try {
    const r = await apiFetch('/api/channels').then(x => x.json());
    const list = r.channels || [];
    if (!list.length) { box.innerHTML = '<div class="muted">暂未配置远程消息通道</div>'; return; }
    box.innerHTML = '';
    for (const c of list) {
      const card = document.createElement('div');
      card.className = 'list-card';
      const st = c.runtime?.status || 'stopped';
      const err = c.runtime?.last_error ? ` · ${esc(c.runtime.last_error)}` : '';
      const info = document.createElement('div');
      info.style.flex = '1';
      info.innerHTML = `<div><b>[${esc(c.kind)}] ${esc(c.name || c.id)}</b> <code>${esc(c.id)}</code> · ${esc(st)}</div><div class="muted">入站:${c.runtime?.inbound_count||0} 出站:${c.runtime?.outbound_count||0} 绑定:${c.runtime?.active_bindings||0}${err}</div>`;
      const btns = document.createElement('div');
      btns.style.display = 'flex'; btns.style.gap = '4px';
      const tb = document.createElement('button'); tb.className = 'secondary sm'; tb.textContent = '测'; tb.onclick = () => channelOp(c.id, 'test');
      const sb = document.createElement('button'); sb.className = 'secondary sm'; sb.textContent = st === 'running' ? '停' : '启'; sb.onclick = () => channelOp(c.id, st === 'running' ? 'stop' : 'start');
      const db = document.createElement('button'); db.className = 'danger sm'; db.textContent = '删'; db.onclick = () => deleteChannel(c.id);
      btns.append(tb, sb, db); card.append(info, btns); box.appendChild(card);
    }
  } catch (e) { box.textContent = '加载失败: ' + (e?.message || e); }
}
async function saveChannel() {
  const id = document.getElementById('ch-id').value.trim();
  const kind = document.getElementById('ch-kind').value;
  const name = document.getElementById('ch-name').value.trim();
  const allowed_chat_ids = document.getElementById('ch-chats').value.split(',').map(s => s.trim()).filter(Boolean);
  const allowed_user_ids = document.getElementById('ch-users').value.split(',').map(s => s.trim()).filter(Boolean);
  const sec = document.getElementById('ch-secret').value.trim();
  const appOrBearer = document.getElementById('ch-app-id').value.trim();
  const baseUrl = document.getElementById('ch-base-url').value.trim();
  if (!id) return alert('请填写 Channel ID');
  const body = { id, kind, name, allowed_chat_ids, allowed_user_ids, enabled: document.getElementById('ch-enabled').checked, virtual_display: document.getElementById('ch-vdisp').checked, send_screenshots: document.getElementById('ch-snap').checked, proactive_reports: document.getElementById('ch-pro').checked };
  if (kind === 'telegram') { body.telegram_bot_token = sec; body.telegram_api_base = baseUrl; }
  else if (kind === 'feishu') { body.feishu_app_id = appOrBearer; body.feishu_app_secret = sec; body.feishu_api_base = baseUrl; }
  else if (kind === 'matrix') { body.matrix_homeserver_url = baseUrl; body.matrix_access_token = sec; }
  else if (kind === 'webhook') { body.webhook_inbound_bearer_token = appOrBearer; body.webhook_hmac_secret = sec; body.webhook_outbound_url = baseUrl; }
  const r = await apiFetch('/api/channels', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }).then(x => x.json());
  if (!r.ok) return alert('保存失败: ' + (r.error || 'unknown'));
  document.getElementById('ch-secret').value = '';
  loadChannels();
}
async function channelOp(id, op) {
  const r = await apiFetch('/api/channels/' + encodeURIComponent(id) + '/' + op, { method: 'POST' }).then(x => x.json());
  if (op === 'test') alert(r.report?.summary || r.error || JSON.stringify(r));
  else if (!r.ok) alert(r.error || '操作失败');
  loadChannels();
}
async function deleteChannel(id) {
  if (!confirm(`确认删除通道 ${id}？`)) return;
  const r = await apiFetch('/api/channels/' + encodeURIComponent(id), { method: 'DELETE' }).then(x => x.json());
  if (!r.ok) return alert(r.error || '删除失败');
  loadChannels();
}

let anR='30d',anM='cost',anRep,anPr,anBi=[];
const $=id=>document.getElementById(id),anJ=(u,b,m)=>apiFetch(u,b?{method:m||'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(b)}:{method:m||'GET'}).then(x=>x.json());
function openAnalyticsModal(){$('analytics-modal').classList.add('open');loadAnalytics()}
function closeAnalyticsModal(){$('analytics-modal').classList.remove('open')}
function setAnRange(r){anR=r;document.querySelectorAll('#an-range-tabs .tab-btn').forEach(b=>b.classList.toggle('active',b.dataset.r===r));loadAnalytics()}
function setAnChartMode(m){anM=m;document.querySelectorAll('#an-chart-modes .tab-btn').forEach(b=>b.classList.toggle('active',b.dataset.m===m));if(anRep)drawAnChart(anRep.daily||[])}
function toggleAnPricing(pf){const p=$('an-pricing-panel'),o=pf||p.style.display==='none';p.style.display=o?'block':'none';if(o)loadAnPricing(pf)}
const anCur=()=>anPr?.currency==='CNY',anMoney=u=>{const v=(u||0)*(anCur()?anPr.usd_to_cny||7.25:1);return(anCur()?'¥':'$')+v.toFixed(v>=100?2:v>=1?3:4)},anTok=n=>n>=1e6?(n/1e6).toFixed(2)+'M':n>=1e3?(n/1e3).toFixed(1)+'K':String(n||0);
async function toggleAnCur(){const r=await anJ('/api/analytics/pricing',{currency:anCur()?'USD':'CNY'});if(r.ok){anPr=r.pricing;renderAn()}else alert(r.error||'失败')}
async function loadAnalytics(){try{const r=await anJ(`/api/analytics/summary?range=${anR}&tz_offset_mins=${-new Date().getTimezoneOffset()}`);if(!r.ok)return $('an-kpis').textContent=r.error||'失败';anRep=r.report;anPr=r.pricing;renderAn()}catch(e){$('an-kpis').textContent=e}}
function renderAn(){const o=anRep.overview||{},b=$('an-budget-bar'),bu=anPr?.monthly_budget_usd||0;$('an-cur-btn').textContent=anCur()?'CNY ¥':'USD $';if(bu>0){const p=o.month_to_date_cost_usd/bu*100,c=p>=100?'var(--danger)':p>=80?'var(--warn)':'var(--accent-2)';b.style.display='block';b.innerHTML=`<div style="display:flex;justify-content:space-between"><span>月累计/预算</span><b style="color:${c}">${anMoney(o.month_to_date_cost_usd)}/${anMoney(bu)} (${p.toFixed(1)}%)</b></div><div class="an-prog"><div style="width:${Math.min(100,p)}%;background:${c}"></div></div>`}else b.style.display='none';const z=o.total_sessions?Math.round(o.zero_observe_sessions/o.total_sessions*100):0;
$('an-kpis').innerHTML=[['成本',anMoney(o.estimated_cost_usd),'省 '+anMoney(o.cache_saved_usd)],['Token',anTok(o.total_tokens),`命中 ${(o.cache_hit_percent||0).toFixed(1)}% · ${o.total_model_calls||0}次`],['完成率',(o.completion_percent||0).toFixed(1)+'%',`${o.completed_sessions||0}/${o.total_sessions||0} · 免屏${z}%`],['延迟',(o.avg_model_latency_ms||0)+'ms',`P95 ${o.p95_model_latency_ms||0}ms · 动作${Math.round(o.action_success_percent||0)}%`]].map(x=>`<div class="an-kpi"><div class="k">${x[0]}</div><div class="v">${x[1]}</div><div class="s">${x[2]}</div></div>`).join('');
drawAnChart(anRep.daily||[]);const mb=$('an-models'),ms=anRep.by_model||[],lb={custom:'自定义',builtin:'内置',local_free:'免费',unpriced:'未定价'};if(!ms.length)mb.innerHTML='<div class="muted">无记录</div>';else{const t=document.createElement('table');t.className='an-table';t.innerHTML='<tr><th>模型</th><th>次</th><th>缓存</th><th>均耗</th><th>成本</th><th></th></tr>';ms.forEach(m=>{const tr=document.createElement('tr'),bt=document.createElement('button');tr.innerHTML=`<td><code>${esc(m.model)}</code></td><td>${m.model_calls}</td><td>${Math.round(m.cache_hit_percent||0)}%</td><td>${m.avg_latency_ms}ms</td><td>${anMoney(m.estimated_cost_usd)}</td>`;bt.className='secondary sm';bt.textContent=lb[m.rate_source]||m.rate_source;if(m.rate_source==='unpriced')bt.style.borderColor='var(--warn)';bt.onclick=()=>toggleAnPricing(m.model);const td=document.createElement('td');td.append(bt);tr.append(td);t.append(tr)});mb.innerHTML='';mb.append(t)}
const rc={planner:'var(--purple)',executor:'var(--accent)',vision:'var(--warn)',primary:'var(--accent-2)'},rs=anRep.by_role||[];$('an-roles').innerHTML=rs.length?rs.map(r=>`<div style="margin-bottom:6px;font-size:12px"><div style="display:flex;justify-content:space-between"><b>${esc(r.role)}</b><span>${r.model_calls}次(${Math.round(r.call_share_percent)}%) ${r.avg_latency_ms}ms ${anMoney(r.estimated_cost_usd)}</span></div><div class="an-prog"><div style="width:${Math.min(100,r.call_share_percent)}%;background:${rc[r.role]||'var(--accent)'}"></div></div></div>`).join(''):'<div class="muted">无数据</div>';
const sc=anRep.scheduler||{};$('an-profiles').innerHTML=`<div class="chip-row" style="margin-bottom:6px">${(anRep.by_profile||[]).map(p=>`<span class="chip">${esc(p.profile)}:${p.sessions}/${anTok(p.total_tokens)}</span>`).join('')||'<span class="muted">无</span>'}</div><div class="muted">调度${sc.total_runs||0}(成${sc.completed_runs||0}/败${sc.failed_runs||0}/省${sc.skipped_runs||0}) · 压${o.compactions||0} 溢${o.spilled_outputs||0} 插${o.user_steered||0}</div>`;
const tb=$('an-top-sessions'),ts=anRep.top_sessions||[];tb.innerHTML=ts.length?'':'<div class="muted">无会话</div>';ts.forEach(s=>{const d=document.createElement('div');d.className='session-item';d.innerHTML=`<div style="flex:1"><b>${esc(s.task)}</b>${s.scheduled?' <span class="badge purple">调度</span>':''}<div class="muted">${esc(s.model)} · ${s.total_steps}步 · ${anTok(s.total_tokens)}</div></div><b style="font-family:var(--mono);color:var(--accent-2)">${anMoney(s.estimated_cost_usd)}</b>`;d.onclick=()=>{closeAnalyticsModal();replaySession(s.session_id)};tb.append(d)})}
function drawAnChart(ds){const box=$('an-daily-chart');if(!ds.length)return box.innerHTML='<div class="muted">无数据</div>';const W=820,H=130,L=44,T=8,ph=H-26,pw=W-L-6,mx=Math.max(...ds.map(d=>anM==='cost'?d.estimated_cost_usd:anM==='tokens'?d.total_tokens:d.model_calls),1e-9),bw=Math.max(2,pw/ds.length-2),st=ds.length>14?5:ds.length>7?2:1;let b='';ds.forEach((d,i)=>{const x=L+i*pw/ds.length+1,tip=esc(`${d.date} ${anMoney(d.estimated_cost_usd)} ${anTok(d.total_tokens)}tok ${d.model_calls}次`);if(anM==='tokens'){let y=T+ph;[[d.cache_hit_tokens,'#22c55e'],[Math.max(0,d.prompt_tokens-d.cache_hit_tokens),'#4f8cff'],[d.completion_tokens,'#f59e0b']].forEach(([v,c])=>{const h=v/mx*ph;if(h>0){y-=h;b+=`<rect x="${x.toFixed(1)}" y="${y.toFixed(1)}" width="${bw.toFixed(1)}" height="${h.toFixed(1)}" fill="${c}"><title>${tip}</title></rect>`}})}else{const v=anM==='cost'?d.estimated_cost_usd:d.model_calls,h=v/mx*ph;b+=`<rect x="${x.toFixed(1)}" y="${(T+ph-h).toFixed(1)}" width="${bw.toFixed(1)}" height="${Math.max(h,v>0?1.5:0).toFixed(1)}" rx="2" fill="${anM==='cost'?'#22c55e':'#4f8cff'}"><title>${tip}</title></rect>`}if(i%st===0||i===ds.length-1)b+=`<text x="${(x+bw/2).toFixed(1)}" y="${H-3}" text-anchor="middle" font-size="9" fill="#8a9bb8">${esc(d.date.slice(5))}</text>`});box.innerHTML=`<svg viewBox="0 0 ${W} ${H}" style="width:100%;display:block"><line x1="${L}" y1="${T+ph}" x2="${W-6}" y2="${T+ph}" stroke="#25304a"/><text x="${L-4}" y="${T+8}" text-anchor="end" font-size="9" fill="#8a9bb8">${esc(anM==='cost'?anMoney(mx):anM==='tokens'?anTok(mx):Math.round(mx))}</text>${b}</svg>`+(anM==='tokens'?'<div class="muted" style="font-size:11px">绿=命中 蓝=未命中 黄=输出</div>':'')}
async function loadAnPricing(pf){const r=await anJ('/api/analytics/pricing');if(!r.ok)return;anPr=r.pricing;anBi=r.builtin_rates||[];$('an-p-cur').value=anPr.currency||'USD';$('an-p-fx').value=anPr.usd_to_cny||7.25;$('an-p-budget').value=anPr.monthly_budget_usd||'';const fill=o=>{if(o){$('an-r-in').value=o.input_per_1m;$('an-r-hit').value=o.cache_hit_per_1m;$('an-r-out').value=o.output_per_1m}};if(pf){$('an-r-pat').value=pf;fill((anPr.custom_rates||[]).find(x=>x.pattern.toLowerCase()===pf.toLowerCase())||anBi.find(x=>pf.toLowerCase().includes(x.pattern.toLowerCase())))}const cb=$('an-custom-rates');cb.innerHTML='';(anPr.custom_rates||[]).forEach(c=>{const s=document.createElement('span');s.className='chip selected';s.textContent=`${c.pattern}:${c.input_per_1m}/${c.cache_hit_per_1m}/${c.output_per_1m}×`;s.onclick=async()=>{if(confirm('删除 '+c.pattern+'?')){await anJ('/api/analytics/pricing/rates/'+encodeURIComponent(c.pattern),null,'DELETE');loadAnPricing();loadAnalytics()}};cb.append(s)});const bb=$('an-builtin-rates');bb.innerHTML='<span class="muted">参考:</span>';anBi.slice(0,10).forEach(x=>{const s=document.createElement('span');s.className='chip';s.textContent=`${x.pattern}(${x.input_per_1m}/${x.output_per_1m})`;s.onclick=()=>{$('an-r-pat').value=x.pattern;fill(x)};bb.append(s)})}
async function saveAnPricing(){const b={currency:$('an-p-cur').value,usd_to_cny:+$('an-p-fx').value||7.25},br=$('an-p-budget').value.trim(),p=$('an-r-pat').value.trim();if(!br)b.clear_budget=true;else b.monthly_budget_usd=+br||0;if(p)b.upsert_rate={pattern:p,input_per_1m:+$('an-r-in').value||0,cache_hit_per_1m:+$('an-r-hit').value||0,output_per_1m:+$('an-r-out').value||0};const r=await anJ('/api/analytics/pricing',b);if(!r.ok)return alert(r.error||'失败');$('an-r-pat').value='';anPr=r.pricing;await loadAnPricing();await loadAnalytics()}

