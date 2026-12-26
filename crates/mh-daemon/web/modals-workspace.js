// === Providers Modal Logic ===
function openProvidersModal() {
  loadProviders().then(() => {
    const active = providersCache.find(p => p.id === activeProviderId) || providersCache[0];
    if (active) fillProviderForm(active);
    document.getElementById('providers-modal').classList.add('open');
  });
}
function closeProvidersModal() { document.getElementById('providers-modal').classList.remove('open'); }

function renderProviderModalList() {
  const box = document.getElementById('provider-list');
  if (!box) return;
  box.innerHTML = providersCache.map(p => `
    <div class="list-card ${p.id === activeProviderId ? 'active' : ''}" onclick="selectProviderInModal('${esc(p.id)}')">
      <div style="flex:1;">
        <div><b>${esc(p.name)}</b> ${p.active ? '<span class="badge ok">当前</span>' : ''}</div>
        <div class="muted">${esc(p.kind_label)} · ${p.has_credentials ? '✅ ' + esc(p.api_key_preview || '已就绪') : '⚠️ 未配凭证'}</div>
      </div>
    </div>
  `).join('');
}

function selectProviderInModal(pid) {
  const p = providersCache.find(x => x.id === pid);
  if (p) fillProviderForm(p);
}

function fillProviderForm(p) {
  document.getElementById('p-id').value = p.id || '';
  document.getElementById('p-name').value = p.name || '';
  document.getElementById('p-kind').value = p.kind || 'openai_chat';
  document.getElementById('p-url').value = p.base_url || '';
  document.getElementById('p-key').value = '';
  document.getElementById('p-key').placeholder = p.api_key_preview ? `已配置 ${p.api_key_preview}（留空保持不变）` : '输入 API Key / Access Token';
  document.getElementById('p-default-model').value = p.default_model || '';
  document.getElementById('p-models').value = (p.models || []).join(', ');
  document.getElementById('p-auth-file').value = p.auth_file || '';
  document.getElementById('p-account-id').value = p.account_id || '';
  document.getElementById('p-refresh-token').value = '';
  document.getElementById('p-refresh-token').placeholder = p.has_refresh_token ? '已保存 Refresh Token（留空保持不变）' : 'Refresh Token（可选）';
  document.getElementById('p-vision').checked = !!p.vision_supported;
  document.getElementById('p-key-opt').checked = !!p.api_key_optional;
  document.getElementById('p-oauth-fields').style.display = p.kind === 'codex_oauth' ? 'block' : 'none';
}

document.getElementById('p-kind').addEventListener('change', (e) => {
  document.getElementById('p-oauth-fields').style.display = e.target.value === 'codex_oauth' ? 'block' : 'none';
});

function newCustomProviderForm() {
  fillProviderForm({
    id: 'custom-' + Math.random().toString(36).slice(2, 6),
    name: '自定义 AI 接入',
    kind: 'openai_chat',
    base_url: 'https://api.openai.com/v1',
    default_model: 'gpt-6.1-sol',
    models: ['gpt-6.1-sol'],
    vision_supported: true,
    api_key_optional: false
  });
}

async function saveProviderForm(setActive) {
  const models = document.getElementById('p-models').value.split(/[,，\n]/).map(s => s.trim()).filter(Boolean);
  const body = {
    id: document.getElementById('p-id').value.trim(),
    name: document.getElementById('p-name').value.trim(),
    kind: document.getElementById('p-kind').value,
    base_url: document.getElementById('p-url').value.trim(),
    default_model: document.getElementById('p-default-model').value.trim(),
    models,
    auth_file: document.getElementById('p-auth-file').value.trim(),
    account_id: document.getElementById('p-account-id').value.trim(),
    vision_supported: document.getElementById('p-vision').checked,
    api_key_optional: document.getElementById('p-key-opt').checked,
    set_active: setActive
  };
  const key = document.getElementById('p-key').value.trim();
  if (key) body.api_key = key;
  const rt = document.getElementById('p-refresh-token').value.trim();
  if (rt) body.refresh_token = rt;

  const r = await apiFetch('/api/providers', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body)
  }).then(x => x.json());
  if (!r.ok) return alert('保存失败: ' + r.error);
  if (r.provider) fillProviderForm(r.provider);
  await loadProviders();
  const syncedSuffix = (r.auto_fetched_models > 0)
    ? `（已自动同步 ${r.auto_fetched_models} 个最新可用模型）`
    : '';
  alert((setActive ? '已保存并切换为当前 AI 模型！' : '提供商配置已保存') + syncedSuffix);
}

async function deleteCurrentProvider() {
  const id = document.getElementById('p-id').value.trim();
  if (!id || !confirm(`确认删除接入提供商 "${id}"？`)) return;
  const r = await apiFetch('/api/providers/' + encodeURIComponent(id), { method: 'DELETE' }).then(x => x.json());
  if (!r.ok) return alert('删除失败: ' + r.error);
  await loadProviders();
}

async function fetchModelsForCurrentForm() {
  const id = document.getElementById('p-id').value.trim();
  if (!id) return alert('请先填写提供商 ID');
  const payload = {
    base_url: document.getElementById('p-url').value.trim(),
    kind: document.getElementById('p-kind').value,
    auth_file: document.getElementById('p-auth-file').value.trim(),
    account_id: document.getElementById('p-account-id').value.trim()
  };
  const key = document.getElementById('p-key').value.trim();
  if (key) payload.api_key = key;
  const r = await apiFetch('/api/providers/' + encodeURIComponent(id) + '/models', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  }).then(x => x.json());
  if (!r.ok) return alert('拉取模型失败: ' + r.error);
  document.getElementById('p-models').value = (r.models || []).join(', ');
  await loadProviders();
  alert(`成功拉取 ${(r.models || []).length} 个可用模型！`);
}

async function resetModelsForCurrentForm() {
  const id = document.getElementById('p-id').value.trim();
  if (!id) return alert('请先选择内置提供商');
  const r = await apiFetch('/api/providers/' + encodeURIComponent(id) + '/reset-models', { method: 'POST' }).then(x => x.json());
  if (!r.ok) return alert('恢复预设失败: ' + r.error);
  if (r.default_model) document.getElementById('p-default-model').value = r.default_model;
  document.getElementById('p-models').value = (r.models || []).join(', ');
  await loadProviders();
  alert(`已恢复「${id}」的最新内置模型预设（共 ${(r.models || []).length} 个）！`);
}

async function importLocalCodexAuth() {
  const r = await apiFetch('/api/providers/codex/import', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ set_active: true })
  }).then(x => x.json());
  if (!r.ok) return alert('导入失败: ' + r.error);
  await loadProviders();
  const syncedSuffix = (r.auto_fetched_models > 0)
    ? `（已自动同步 ${r.auto_fetched_models} 个最新可用模型）`
    : '';
  alert(`已成功导入本机 Codex OAuth 凭证并切换（account=${r.account_id || 'default'}）${syncedSuffix}`);
}

async function importPastedCodexAuth() {
  const raw = document.getElementById('codex-paste-json').value.trim();
  if (!raw) return alert('请先粘贴 ~/.codex/auth.json 内容或 access_token');
  const r = await apiFetch('/api/providers/codex/import', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ raw_json: raw, set_active: true })
  }).then(x => x.json());
  if (!r.ok) return alert('导入失败: ' + r.error);
  document.getElementById('codex-paste-json').value = '';
  await loadProviders();
  const syncedSuffix = (r.auto_fetched_models > 0)
    ? `（已自动同步 ${r.auto_fetched_models} 个最新可用模型）`
    : '';
  alert(`Codex 凭证导入成功并已激活（account=${r.account_id || 'auto'}）！${syncedSuffix}`);
}

// === Skill Workshop & Cultivation Logic ===
async function loadSkills() {
  try {
    const r = await apiFetch('/api/skills').then(x => x.json());
    if (!r.ok) return;
    skillsCache = r.skills || [];
    document.getElementById('skill-count-badge').textContent = `(${skillsCache.length})`;

    // Update main bar skill selector
    const sel = document.getElementById('skill-select');
    const prevVal = sel.value;
    sel.innerHTML = '<option value="">🌱 自动匹配 Skill（默认）</option>' +
      skillsCache.filter(s => s.enabled).map(s =>
        `<option value="${esc(s.id)}">🌱 ${esc(s.name)} (${esc(s.stage_label)} · v${s.version})</option>`
      ).join('');
    sel.value = prevVal;

    // Update cultivate target dropdown
    const csel = document.getElementById('cult-target-skill');
    if (csel) {
      const pv = csel.value;
      csel.innerHTML = '<option value="">（培育全新 Skill）</option>' +
        skillsCache.map(s => `<option value="${esc(s.id)}">进化：${esc(s.name)} (${esc(s.id)} v${s.version})</option>`).join('');
      csel.value = pv;
    }

    // Sidebar compact list
    const sb = document.getElementById('sidebar-skills');
    if (!skillsCache.length) {
      sb.textContent = '暂无 Skill，点击「管理 / 培养」创建第一个技能';
    } else {
      sb.innerHTML = skillsCache.slice(0, 8).map(s => {
        const pct = Math.min(100, Math.round((s.xp / 180) * 100));
        return `<div class="list-card" onclick="openSkillDetailDirect('${esc(s.id)}')">
          <div style="flex:1;">
            <div><b>${esc(s.name)}</b> <span class="badge purple">${esc(s.stage_label)}</span></div>
            <div class="muted">v${s.version} · XP ${s.xp} · 成功 ${s.success_count}/${s.use_count}</div>
            <div class="xp-bar"><div class="xp-fill" style="width:${pct}%"></div></div>
          </div>
        </div>`;
      }).join('');
    }
    renderSkillsModalList();
  } catch {}
}

function openSkillsModal(tab = 'lib') {
  loadSkills();
  populateCultivateSessions();
  switchSkillTab(tab);
  document.getElementById('skills-modal').classList.add('open');
}
function closeSkillsModal() { document.getElementById('skills-modal').classList.remove('open'); }

function openSkillDetailDirect(id) {
  openSkillsModal('lib');
  selectSkillDetail(id);
}

function openCultivateFromSession(sessionId) {
  openSkillsModal('cultivate');
  document.getElementById('cult-mode').value = 'session';
  toggleCultMode();
  populateCultivateSessions(sessionId);
}

function switchSkillTab(tab) {
  for (const k of ['lib', 'cultivate', 'manual']) {
    document.getElementById('sk-panel-' + k).style.display = k === tab ? 'block' : 'none';
    document.getElementById('tab-sk-' + k).classList.toggle('active', k === tab);
  }
}

function toggleCultMode() {
  const mode = document.getElementById('cult-mode').value;
  document.getElementById('cult-session-wrap').style.display = mode === 'session' ? 'block' : 'none';
  document.getElementById('cult-goal-wrap').style.display = mode === 'goal' ? 'block' : 'none';
}

function populateCultivateSessions(preferSid) {
  const sel = document.getElementById('cult-session-select');
  if (!sel) return;
  sel.innerHTML = sessionsCache.map(s =>
    `<option value="${esc(s.session_id)}">${esc(s.task)} (${esc(s.status)} · ${s.total_steps}步)</option>`
  ).join('');
  if (preferSid) sel.value = preferSid;
}

function renderSkillsModalList() {
  const box = document.getElementById('skills-modal-list');
  if (!box) return;
  if (!skillsCache.length) {
    box.innerHTML = '<div class="muted">暂无技能，切换到「AI 培育」开始培养！</div>';
    return;
  }
  box.innerHTML = skillsCache.map(s => `
    <div class="list-card ${s.id === selectedSkillDetailId ? 'active' : ''}" onclick="selectSkillDetail('${esc(s.id)}')">
      <div style="flex:1;">
        <div><b>${esc(s.name)}</b> ${s.enabled ? '' : '<span class="badge warn">已停用</span>'}</div>
        <div class="muted">${esc(s.stage_label)} · v${s.version} · XP ${s.xp}</div>
      </div>
    </div>
  `).join('');
}

async function selectSkillDetail(id) {
  selectedSkillDetailId = id;
  renderSkillsModalList();
  const pane = document.getElementById('skill-detail-pane');
  pane.innerHTML = '<div class="muted">加载中...</div>';
  const r = await apiFetch('/api/skills/' + encodeURIComponent(id)).then(x => x.json());
  if (!r.ok) { pane.innerHTML = `<div class="muted">加载失败: ${esc(r.error)}</div>`; return; }
  const s = r.skill;
  const mac = r.macro;
  const macSteps = mac ? (mac.steps || []).slice(0, 6).map((st, idx) => `<div class="muted">${idx + 1}. <code>${esc(st.action?.op || '')}</code> ${esc(st.label || '')}</div>`).join('') : '';
  const macHtml = mac
    ? `<div class="muted" style="margin-bottom:4px;">m${mac.version} · ${mac.enabled ? '已启用' : '已停用'} · ${(mac.steps||[]).length} 步 · ${mac.auto_complete ? '零 Token 直出' : '收集交 LLM'} · 成功 ${mac.replay_success_count||0}/回退 ${mac.fallback_count||0}</div>${macSteps}`
    : `<div class="muted" style="margin-bottom:4px;">${r.can_crystallize ? '已达 Lv.3+，可一键从轨迹结晶为确定性宏' : '未满 Lv.3，仍可手动提前结晶测试'}</div>`;
  const lessonsHtml = (s.lessons || []).length
    ? (s.lessons || []).map(l => `<div class="muted">• [${esc(l.kind)}] ${esc(l.note)}</div>`).join('')
    : '<div class="muted">暂无避坑记录，实战演练后会自动积累</div>';
  pane.innerHTML = `
    <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;">
      <div>
        <b style="font-size:15px;">${esc(s.name)}</b>
        <span class="badge purple">${esc(s.stage_label)}</span>
        <span class="badge">v${s.version} · XP ${s.xp}</span>
      </div>
      <div style="display:flex;gap:6px;">
        <button class="sm secondary" onclick="toggleSkillEnabled('${esc(s.id)}', ${!s.enabled})">${s.enabled ? '停用' : '启用'}</button>
        <button class="sm danger" onclick="deleteSkillById('${esc(s.id)}')">删除</button>
      </div>
    </div>
    <div class="muted" style="margin:6px 0;">ID: <code>${esc(s.id)}</code> · 成功率 ${s.success_rate}% (${s.success_count}/${s.use_count}) · 触发词: ${esc((s.triggers||[]).join(', '))}</div>
    <div class="muted" style="margin-bottom:8px;">${esc(s.description)}</div>
    <div class="field">
      <label>SKILL.md 执行指令（可直接修改保存）</label>
      <textarea id="detail-sk-inst" style="min-height:130px;font-family:var(--mono);font-size:12px;">${esc(r.instructions)}</textarea>
    </div>
    <div class="row" style="margin-top:6px;">
      <button class="sm success" onclick="saveDetailInstructions('${esc(s.id)}')">💾 保存修改</button>
      <button class="sm" onclick="practiceSkillNow('${esc(s.id)}', '${esc(s.name)}')">🎯 实战演练</button>
      <button class="sm secondary" onclick="copySkillMd('${esc(s.id)}')">📋 复制 SKILL.md</button>
    </div>
    <div style="margin-top:12px;">
      <label style="font-size:12px;color:var(--muted);display:block;margin-bottom:4px;">🌱 喂经验 / 反馈迭代升级（AI 进化此 Skill）</label>
      <div style="display:flex;gap:6px;">
        <input id="detail-evolve-fb" placeholder="输入新发现的坑点或优化要求，让 AI 进化此 Skill..." />
        <button class="sm purple" style="white-space:nowrap;" onclick="evolveSkillWithFeedback('${esc(s.id)}')">✨ AI 进化</button>
      </div>
    </div>
    <div style="margin-top:10px;padding:9px;border:1px solid var(--border);border-radius:10px;background:var(--panel-2);">
      <div style="display:flex;justify-content:space-between;align-items:center;gap:6px;flex-wrap:wrap;margin-bottom:5px;">
        <b style="font-size:12px;">⚡ 确定性步骤宏 (Skill Macro)</b>
        <div style="display:flex;gap:5px;flex-wrap:wrap;">
          <button class="sm" onclick="crystallizeSkillMacro('${esc(s.id)}', ${!!r.can_crystallize})">⚡ 从轨迹结晶宏</button>
          ${mac ? `<button class="sm secondary" onclick="toggleSkillMacro('${esc(s.id)}', ${!mac.enabled})">${mac.enabled ? '停用宏' : '启用宏'}</button><button class="sm danger" onclick="deleteSkillMacro('${esc(s.id)}')">删宏</button>` : ''}
        </div>
      </div>
      ${macHtml}
    </div>
    <div style="margin-top:10px;">
      <div style="font-size:12px;color:var(--muted);margin-bottom:4px;">积累的实战经验 (${(s.lessons||[]).length})</div>
      ${lessonsHtml}
    </div>`;
}

async function crystallizeSkillMacro(id, canAuto) {
  const allow_early = canAuto ? false : confirm('该技能尚未满 Lv.3，是否仍从最近轨迹提前结晶测试？');
  if (!canAuto && !allow_early) return;
  const r = await apiFetch('/api/skills/' + encodeURIComponent(id) + '/macro/crystallize', {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ allow_early })
  }).then(x => x.json());
  if (!r.ok) return alert('结晶失败: ' + (r.error || 'unknown'));
  loadSkills(); selectSkillDetail(id);
}
async function toggleSkillMacro(id, enabled) {
  const r = await apiFetch('/api/skills/' + encodeURIComponent(id) + '/macro/toggle', {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ enabled })
  }).then(x => x.json());
  if (!r.ok) return alert('切换失败: ' + (r.error || 'unknown'));
  selectSkillDetail(id);
}
async function deleteSkillMacro(id) {
  if (!confirm('确认删除该技能的确定性宏？')) return;
  await apiFetch('/api/skills/' + encodeURIComponent(id) + '/macro', { method: 'DELETE' });
  selectSkillDetail(id);
}

async function saveDetailInstructions(id) {
  const s = skillsCache.find(x => x.id === id);
  const inst = document.getElementById('detail-sk-inst').value.trim();
  const r = await apiFetch('/api/skills', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      id,
      name: s ? s.name : id,
      description: s ? s.description : '',
      instructions: inst,
      triggers: s ? s.triggers : [],
      tags: s ? s.tags : [],
      change_note: '手动编辑更新'
    })
  }).then(x => x.json());
  if (!r.ok) return alert('保存失败: ' + r.error);
  await loadSkills();
  selectSkillDetail(id);
}

async function evolveSkillWithFeedback(id) {
  const fb = document.getElementById('detail-evolve-fb').value.trim();
  if (!fb) return alert('请输入反馈或优化要求');
  const r = await apiFetch('/api/skills/cultivate', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ target_skill_id: id, goal: fb })
  }).then(x => x.json());
  if (!r.ok) return alert('AI 进化失败: ' + r.error);
  await loadSkills();
  selectSkillDetail(id);
  alert(`Skill 已进化至 v${r.skill.version}（${r.skill.stage_label}，XP=${r.skill.xp}）！`);
}

function practiceSkillNow(id, name) {
  const promptText = window.prompt(`启动「${name}」实战演练，请输入本次演练任务描述：`, `按照技能「${name}」执行一次实战验证`);
  if (!promptText) return;
  closeSkillsModal();
  clearContinue();
  startTask(promptText, id);
}

async function copySkillMd(id) {
  const r = await apiFetch('/api/skills/' + encodeURIComponent(id) + '/export').then(x => x.json());
  if (r.ok && r.skill_md) {
    await navigator.clipboard?.writeText(r.skill_md);
    alert('已复制标准 SKILL.md 到剪贴板');
  }
}

async function toggleSkillEnabled(id, enabled) {
  await apiFetch('/api/skills/' + encodeURIComponent(id) + '/toggle', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ enabled })
  });
  await loadSkills();
  selectSkillDetail(id);
}

async function deleteSkillById(id) {
  if (!confirm(`确认删除 Skill "${id}"？`)) return;
  await apiFetch('/api/skills/' + encodeURIComponent(id), { method: 'DELETE' });
  selectedSkillDetailId = null;
  document.getElementById('skill-detail-pane').innerHTML = '<div class="muted">已删除。</div>';
  loadSkills();
}

async function runSkillCultivation() {
  const btn = document.getElementById('btn-cultivate-go');
  const mode = document.getElementById('cult-mode').value;
  const targetSkill = document.getElementById('cult-target-skill').value || null;
  const feedback = document.getElementById('cult-feedback').value.trim() || null;
  const body = { target_skill_id: targetSkill, feedback };
  if (mode === 'session') {
    body.session_id = document.getElementById('cult-session-select').value;
    if (!body.session_id) return alert('请先选择一个历史轨迹会话');
  } else {
    body.goal = document.getElementById('cult-goal').value.trim();
    if (!body.goal) return alert('请描述你想培养的 Skill 目标');
  }
  btn.disabled = true;
  btn.textContent = '🌱 AI 正在培育中...';
  try {
    const r = await apiFetch('/api/skills/cultivate', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body)
    }).then(x => x.json());
    if (!r.ok) return alert('培养失败: ' + r.error);
    await loadSkills();
    switchSkillTab('lib');
    selectSkillDetail(r.skill.id);
    alert(`培育成功！「${r.skill.name}」已达到 v${r.skill.version} (${r.skill.stage_label})`);
  } finally {
    btn.disabled = false;
    btn.textContent = '🌱 启动 AI 培养';
  }
}

async function saveManualSkill() {
  const body = {
    id: document.getElementById('sk-edit-id').value.trim() || null,
    name: document.getElementById('sk-edit-name').value.trim(),
    description: document.getElementById('sk-edit-desc').value.trim(),
    triggers: document.getElementById('sk-edit-triggers').value.split(/[,，]/).map(s => s.trim()).filter(Boolean),
    tags: document.getElementById('sk-edit-tags').value.split(/[,，]/).map(s => s.trim()).filter(Boolean),
    instructions: document.getElementById('sk-edit-body').value.trim()
  };
  const r = await apiFetch('/api/skills', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body)
  }).then(x => x.json());
  if (!r.ok) return alert('保存失败: ' + r.error);
  await loadSkills();
  switchSkillTab('lib');
  selectSkillDetail(r.skill.id);
}

async function importSkillMd() {
  const md = document.getElementById('sk-import-md').value.trim();
  if (!md) return alert('请粘贴 SKILL.md 内容');
  const r = await apiFetch('/api/skills/import', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ skill_md: md })
  }).then(x => x.json());
  if (!r.ok) return alert('导入失败: ' + r.error);
  document.getElementById('sk-import-md').value = '';
  await loadSkills();
  switchSkillTab('lib');
  selectSkillDetail(r.skill.id);
}

// === Sessions ===
async function loadSessions() {
  const box = document.getElementById('sessions-list');
  try {
    const r = await apiFetch('/api/sessions').then(x => x.json());
    sessionsCache = r.sessions || [];
    if (!r.ok || !sessionsCache.length) { box.textContent = '暂无历史记录'; return; }
    box.innerHTML = '';
    for (const s of sessionsCache.slice(0, 25)) {
      const el = document.createElement('div');
      el.className = 'session-item' + (viewingReplayId === s.session_id ? ' active' : '');
      const info = document.createElement('div');
      info.style.flex = '1';
      const profTag = s.profile ? ` · ${esc(s.profile)}` : '';
      const forkTag = s.parent_session_id ? ` · 🔀@${s.forked_from_step ?? '?'}` : '';
      info.innerHTML = `<div><b>${esc(s.task)}</b></div><div class="muted">${esc(s.status)} · ${s.turns || 1}轮 ${s.total_steps}步${profTag}${forkTag} · ${esc(s.model)}</div>`;
      info.onclick = () => replaySession(s.session_id);

      const actions = document.createElement('div');
      actions.style.display = 'flex';
      actions.style.gap = '4px';
      const forkBtn = document.createElement('button');
      forkBtn.className = 'secondary sm';
      forkBtn.title = '从某一步检查点分叉新会话';
      forkBtn.textContent = '🔀';
      forkBtn.onclick = (e) => { e.stopPropagation(); forkSessionPrompt(s.session_id); };

      const compBtn = document.createElement('button');
      compBtn.className = 'secondary sm';
      compBtn.title = '手动压缩上下文省 Token';
      compBtn.textContent = '🗜️';
      compBtn.onclick = (e) => { e.stopPropagation(); compactSessionNow(s.session_id); };

      const cultBtn = document.createElement('button');
      cultBtn.className = 'purple sm';
      cultBtn.title = '从该轨迹提炼培养 Skill';
      cultBtn.textContent = '🌱';
      cultBtn.onclick = (e) => { e.stopPropagation(); openCultivateFromSession(s.session_id); };

      const delBtn = document.createElement('button');
      delBtn.className = 'secondary sm';
      delBtn.textContent = '删';
      delBtn.onclick = async (e) => {
        e.stopPropagation();
        if (!confirm('确认删除该轨迹记录？')) return;
        await apiFetch('/api/sessions/' + encodeURIComponent(s.session_id), { method: 'DELETE' });
        if (continueSessionId === s.session_id) clearContinue();
        loadSessions();
      };
      actions.appendChild(forkBtn);
      actions.appendChild(compBtn);
      actions.appendChild(cultBtn);
      actions.appendChild(delBtn);
      el.appendChild(info);
      el.appendChild(actions);
      box.appendChild(el);
    }
  } catch { box.textContent = '加载失败'; }
}

async function pruneSessions() {
  const r = await apiFetch('/api/sessions/prune', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ max_sessions: 30, max_total_mb: 300 })
  }).then(x => x.json());
  if (r.ok) {
    alert(`已清理 ${r.deleted} 条旧记录，释放 ${(r.freed_bytes / 1048576).toFixed(1)} MB`);
    loadSessions();
  }
}

async function replaySession(id) {
  setReplay(id);
  setContinueSession(id);
  document.getElementById('timeline-title').textContent = `历史回放 · ${id}（可直接在上方继续追问）`;
  document.getElementById('btn-live-view').style.display = 'inline-block';
  const tl = document.getElementById('timeline');
  tl.innerHTML = '';
  promptSum = 0; cacheSum = 0; compSum = 0;
  const r = await apiFetch('/api/sessions/' + encodeURIComponent(id)).then(x => x.json());
  if (viewingReplayId !== id) return;
  if (r.ok && r.events) {
    for (const ev of r.events) if (!ev.session_id || ev.session_id === id) renderEvent(ev, id, true);
  }
  loadSessions();
}

// === General Settings ===
function onUnlimitedStepsToggle() {
  const chk = document.getElementById('cfg-steps-unlimited');
  const inp = document.getElementById('cfg-steps');
  if (!chk || !inp) return;
  if (chk.checked) {
    const cur = parseInt(inp.value, 10);
    if (Number.isFinite(cur) && cur > 0) inp.dataset.prevVal = String(cur);
    inp.value = '0';
    inp.disabled = true;
  } else {
    inp.disabled = false;
    inp.value = inp.dataset.prevVal || '40';
  }
}

async function openSettings() {
  const r = await apiFetch('/api/config').then(x => x.json());
  if (r.ok && r.config) {
    const c = r.config;
    if (document.getElementById('cfg-port')) {
      document.getElementById('cfg-port').value = c.server_port || c.running_port || 18080;
    }
    if (document.getElementById('cfg-bind')) {
      document.getElementById('cfg-bind').value = c.server_bind || c.running_bind || '127.0.0.1:18080';
    }
    document.getElementById('cfg-gh-proxy').value = c.github_proxy || '';
    if (document.getElementById('cfg-profile')) document.getElementById('cfg-profile').value = c.profile || 'full';
    if (document.getElementById('cfg-subagent-model')) document.getElementById('cfg-subagent-model').value = c.subagent_model || '';
    if (document.getElementById('cfg-planner-model')) document.getElementById('cfg-planner-model').value = c.planner_model || '';
    if (document.getElementById('cfg-executor-model')) document.getElementById('cfg-executor-model').value = c.executor_model || '';
    if (document.getElementById('cfg-vision-model')) document.getElementById('cfg-vision-model').value = c.vision_model || '';
    if (document.getElementById('cfg-spill-chars')) document.getElementById('cfg-spill-chars').value = typeof c.max_inline_tool_chars === 'number' ? c.max_inline_tool_chars : 12000;
    const ms = (typeof c.max_steps === 'number' && c.max_steps >= 0) ? c.max_steps : 40;
    const stepsInp = document.getElementById('cfg-steps');
    const unlimChk = document.getElementById('cfg-steps-unlimited');
    if (ms === 0) {
      if (unlimChk) unlimChk.checked = true;
      stepsInp.value = '0';
      stepsInp.disabled = true;
    } else {
      if (unlimChk) unlimChk.checked = false;
      stepsInp.disabled = false;
      stepsInp.value = String(ms);
      stepsInp.dataset.prevVal = String(ms);
    }
    if (document.getElementById('cfg-memory')) document.getElementById('cfg-memory').checked = c.enable_memory !== false;
    document.getElementById('cfg-skills').checked = c.enable_skills !== false;
    document.getElementById('cfg-shell').checked = !!c.include_shell_tool;
    document.getElementById('cfg-vision').checked = !!c.enable_vision;
    if (document.getElementById('cfg-som-overlay')) document.getElementById('cfg-som-overlay').checked = c.enable_som_overlay !== false;
    document.getElementById('cfg-ss').checked = !!c.capture_screenshots;
    document.getElementById('cfg-ks').checked = !!c.enable_volume_killswitch;
  }
  document.getElementById('settings-modal').classList.add('open');
}
function closeSettings() { document.getElementById('settings-modal').classList.remove('open'); }
async function saveSettings() {
  const unlimChk = document.getElementById('cfg-steps-unlimited');
  const rawSteps = document.getElementById('cfg-steps').value.trim();
  let parsedSteps = 0;
  if (!unlimChk || !unlimChk.checked) {
    if (rawSteps === '') {
      parsedSteps = 0;
    } else {
      const n = parseInt(rawSteps, 10);
      parsedSteps = (Number.isFinite(n) && n >= 0) ? n : 0;
    }
  }
  const portVal = parseInt((document.getElementById('cfg-port')?.value || '').trim(), 10);
  const bindVal = (document.getElementById('cfg-bind')?.value || '').trim();
  const spillVal = parseInt((document.getElementById('cfg-spill-chars')?.value || '12000').trim(), 10);
  const body = {
    github_proxy: document.getElementById('cfg-gh-proxy').value.trim(),
    profile: document.getElementById('cfg-profile')?.value || 'full',
    subagent_model: (document.getElementById('cfg-subagent-model')?.value || '').trim(),
    planner_model: (document.getElementById('cfg-planner-model')?.value || '').trim(),
    executor_model: (document.getElementById('cfg-executor-model')?.value || '').trim(),
    vision_model: (document.getElementById('cfg-vision-model')?.value || '').trim(),
    max_inline_tool_chars: Number.isFinite(spillVal) && spillVal >= 0 ? spillVal : 12000,
    enable_memory: document.getElementById('cfg-memory')?.checked !== false,
    max_steps: parsedSteps,
    enable_skills: document.getElementById('cfg-skills').checked,
    include_shell_tool: document.getElementById('cfg-shell').checked,
    enable_vision: document.getElementById('cfg-vision').checked,
    enable_som_overlay: document.getElementById('cfg-som-overlay')?.checked !== false,
    capture_screenshots: document.getElementById('cfg-ss').checked,
    enable_volume_killswitch: document.getElementById('cfg-ks').checked,
  };
  if (bindVal) body.server_bind = bindVal;
  if (Number.isFinite(portVal) && portVal >= 1024 && portVal <= 65535) body.server_port = portVal;
  const r = await apiFetch('/api/config', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body)
  }).then(x => x.json());
  if (r.ok) {
    closeSettings();
    fetchStatus();
    if (r.restart_required) {
      alert(`配置已保存（新端口/地址 ${r.server_bind} 将在重启引擎后生效，当前运行于 ${r.running_bind}）`);
    } else {
      alert('配置已保存并立即生效');
    }
  } else {
    alert('保存失败: ' + r.error);
  }
}

