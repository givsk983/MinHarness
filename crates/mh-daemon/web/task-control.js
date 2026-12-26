// The running list alone grants control. History and the server's primary task
// are never fallback targets for destructive actions.
let viewingReplayId = null;
let selectedTask = sessionStorage.getItem('mh_target');
let liveTasks = [];
let statusTicket = 0;
let activeStatusFetch = null;
let finishedTask = null;
let requireChoice = false;
let launchEvents = null;
const control = id => document.getElementById(id);
const resultText = text => { control('control-result').textContent = text; };

function targetId() {
  return !viewingReplayId && liveTasks.some(t => t.session_id === selectedTask)
    ? selectedTask : null;
}

function drawControls() {
  const picker = control('live-target');
  picker.replaceChildren(new Option('请选择运行任务', ''));
  for (const t of liveTasks) picker.add(new Option((t.task || '').slice(0, 32) + ' · ' + t.session_id, t.session_id));
  picker.value = targetId() || '';
  picker.hidden = !liveTasks.length;
  control('btn-start').disabled = !!liveTasks.length;
  control('btn-steer').disabled = control('btn-stop').disabled = !targetId();
  const pill = control('run-pill');
  pill.textContent = liveTasks.length ? '运行中 ' + liveTasks.length : '空闲';
  pill.className = liveTasks.length ? 'pill warn' : 'pill';
}

function clearLiveDetails() {
  hideStreamBox();
  currentApprovalId = null;
  control('approval-box').classList.remove('visible');
}

function setReplay(id) {
  viewingReplayId = id;
  clearLiveDetails();
  drawControls();
}

function bindTask(id) {
  selectedTask = id;
  requireChoice = !id;
  if (id) sessionStorage.setItem('mh_target', id);
  else sessionStorage.removeItem('mh_target');
  clearLiveDetails();
}

function chooseTask(id) {
  if (!liveTasks.some(t => t.session_id === id)) return drawControls();
  bindTask(id);
  switchToLiveView();
  promptSum = cacheSum = compSum = 0;
  updateStats(0);
  resultText('');
}

function restoreTasks(status) {
  const list = (status.running_tasks || []).filter(t => typeof t.session_id === 'string'
    && t.session_id.trim() && t.session_id !== 'null');
  if (!list.some(t => t.session_id === finishedTask)) finishedTask = null;
  liveTasks = list.filter(t => t.session_id !== finishedTask);
  if (!liveTasks.length && !finishedTask) requireChoice = false;
  if (selectedTask && !liveTasks.some(t => t.session_id === selectedTask)) {
    bindTask(null);
    requireChoice = !!liveTasks.length;
    if (liveTasks.length) resultText('原任务已结束，请重新选择');
  } else if (!selectedTask && liveTasks.length === 1 && !finishedTask && !requireChoice) {
    bindTask(liveTasks[0].session_id);
  }
  drawControls();
  const pending = status.pending_approvals?.find(p => targetId() && p.session_id === targetId());
  if (pending && pending.request_id !== currentApprovalId) showApproval(pending);
  if (!pending && currentApprovalId) {
    currentApprovalId = null;
    control('approval-box').classList.remove('visible');
  }
}

function disconnectTasks() {
  ++statusTicket;
  activeStatusFetch = null;
  liveTasks = [];
  clearLiveDetails();
  drawControls();
  control('run-pill').textContent = '等待同步';
}

async function fetchStatus(updateSettings = true) {
  const ticket = ++statusTicket;
  const run = (async () => {
    try {
      const s = await apiFetch('/api/status').then(x => x.json());
      if (ticket !== statusTicket) return;
      if (!Array.isArray(s.running_tasks)) return disconnectTasks();
      if (updateSettings) {
        if (s.active_provider) {
          activeProviderId = s.active_provider;
          const sel = document.getElementById('provider-select');
          if (sel && sel.options.length > 0) sel.value = s.active_provider;
        }
        if (s.model) document.getElementById('model-input').value = s.model;
        if (s.reasoning_effort) document.getElementById('effort-select').value = s.reasoning_effort;
        if (s.mode) document.getElementById('mode-select').value = s.mode;
      }
      restoreTasks(s);
    } catch {
      if (ticket === statusTicket) disconnectTasks();
    } finally {
      if (activeStatusFetch && activeStatusFetch.ticket === ticket) {
        activeStatusFetch = null;
      }
    }
  })();
  activeStatusFetch = { ticket, promise: run };
  let cur = run;
  await cur;
  while (activeStatusFetch && activeStatusFetch.ticket === statusTicket && activeStatusFetch.promise !== cur) {
    cur = activeStatusFetch.promise;
    await cur;
  }
}

async function submitControl(path, body, sid) {
  try {
    const r = await apiFetch(path, {
      method: 'POST', headers: {'Content-Type':'application/json'}, body: JSON.stringify(body)
    }).then(x => x.json());
    if (!r.ok) {
      if (sid && targetId() !== sid) return null;
      resultText((sid || '全部') + ' · ' + (r.status === 'undelivered' ? '插话未送达' : r.error));
      fetchStatus();
      return null;
    }
    return r;
  } catch {
    resultText('连接中断，操作结果未知');
    return null;
  }
}

// A terminal event can arrive before the HTTP 202.
const receipts = new Map();
function receipt(sid, id, state) {
  const key = JSON.stringify([sid, id]);
  if (state === '已排队' && receipts.has(key)) return;
  receipts.set(key, state);
  if (receipts.size > 128) receipts.delete(receipts.keys().next().value);
  resultText(sid + ' · 插话 ' + id + ' ' + state);
}

async function steerTask() {
  const sid = targetId();
  if (!sid) return resultText('请选择运行任务');
  const input = control('task-input');
  const text = input.value.trim();
  if (!text) return resultText('请填写插话内容');
  const r = await submitControl('/api/tasks/' + encodeURIComponent(sid) + '/steer', {text}, sid);
  if (r?.session_id === sid && r.status === 'queued' && targetId() === sid) {
    if (input.value.trim() === text) input.value = '';
    receipt(sid, r.steer_id, '已排队');
  }
}

async function stopTask() {
  const sid = targetId();
  if (!sid) return resultText('请选择运行任务');
  if (await submitControl('/api/tasks/stop', {session_id:sid}, sid)) resultText(sid + ' · 已请求停止');
}

async function stopAllTasks() {
  if (confirm('停止所有正在运行的任务？') && await submitControl('/api/tasks/stop', {all:true}))
    resultText('已请求全部停止');
}

async function launchTask(payload) {
  if (launchEvents) return null;
  launchEvents = [];
  try {
    const r = await apiFetch('/api/tasks', {
      method: 'POST', headers: {'Content-Type':'application/json'}, body: JSON.stringify(payload)
    }).then(x => x.json());
    if (!r.ok || !r.session_id) {
      alert('启动失败: ' + r.error);
      return null;
    }
    const sid = r.session_id;
    bindTask(sid);
    finishedTask = null;
    if (!targetId()) liveTasks.push({session_id:sid, task:payload.task});
    setContinueSession(sid);
    drawControls();
    const early = launchEvents;
    launchEvents = null;
    for (const ev of early) if (ev.session_id === sid) onTaskEvent(ev);
    return r;
  } finally {
    launchEvents = null;
    fetchStatus();
  }
}

function onTaskEvent(ev) {
  if (launchEvents) {
    if (launchEvents.length === 256) launchEvents.shift();
    launchEvents.push(ev);
    return;
  }
  const sid = ev.session_id;
  const starting = ev.type === 'session_started' || ev.type === 'turn_started';
  const finished = ev.type === 'session_finished';
  if (starting && finishedTask === sid) finishedTask = null;
  const visible = sid && sid === targetId();
  if (finished && sid && sid === selectedTask) {
    finishedTask = sid;
    liveTasks = liveTasks.filter(t => t.session_id !== sid);
    clearLiveDetails();
    drawControls();
  }
  if (starting || finished) fetchStatus(false);
  if (visible) {
    if (ev.type === 'user_steered' || ev.type === 'steer_undelivered')
      receipt(sid, ev.steer_id, ev.type === 'user_steered' ? '已应用' : '未送达');
    renderEvent(ev, sid, false);
  }
}

let activeWs = null;
let wsReconnectTimer = null;

function disconnectWs() {
  if (wsReconnectTimer) {
    clearTimeout(wsReconnectTimer);
    wsReconnectTimer = null;
  }
  const old = activeWs;
  activeWs = null;
  if (old) {
    try { old.close(); } catch {}
  }
  const pill = control('ws-pill');
  if (pill) {
    pill.textContent = 'WS 未连接';
    pill.className = 'pill';
  }
}

function connectWs() {
  disconnectWs();
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  // Same-origin HttpOnly `mh_session` cookie authenticates WebSocket with zero token in URL.
  const ws = new WebSocket(proto + '//' + location.host + '/ws');
  activeWs = ws;
  const pill = control('ws-pill');
  ws.onopen = () => {
    if (activeWs !== ws) return;
    pill.textContent = 'WS 已连接';
    pill.className = 'pill ok';
    fetchStatus();
  };
  ws.onclose = () => {
    if (activeWs !== ws) return;
    activeWs = null;
    disconnectTasks();
    pill.textContent = 'WS 重连中...';
    pill.className = 'pill warn';
    if (window.mhAuthed) wsReconnectTimer = setTimeout(connectWs, 2000);
  };
  ws.onmessage = m => {
    if (activeWs !== ws) return;
    onTaskEvent(JSON.parse(m.data));
  };
}
