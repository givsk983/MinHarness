function openKvmModal() {
  document.getElementById('kvm-modal').classList.add('open');
  refreshKvmStatus();
}
function closeKvmModal() { document.getElementById('kvm-modal').classList.remove('open'); }
async function refreshKvmStatus() {
  const stEl = document.getElementById('kvm-status-line');
  const outEl = document.getElementById('kvm-raw-out');
  try {
    const r = await apiFetch('/api/kvm/status').then(x => x.json());
    if (r.ok) {
      stEl.textContent = `f_hid: ${r.f_hid_supported ? '✅支持' : '⚠️未内置'} · f_mass_storage: ${r.f_mass_storage_supported ? '✅支持' : '⚠️未内置'} · KVM: ${r.kvm_active ? '🟡已接管' : '🟢正常默认'} · UDC: ${r.udc_state || '-'} · HID节点: ${(r.hid_devices || []).join(', ') || '未激活'} · ISO: ${r.active_iso || '无'}`;
      outEl.textContent = r.raw_report || '';
    } else {
      stEl.textContent = '探测失败: ' + (r.error || 'unknown');
    }
  } catch (e) {
    stEl.textContent = '探测失败: ' + (e?.message || e);
  }
}
function startKvmDemoChat() {
  closeKvmModal();
  const prompt = '我们一起做一个 30 秒 L3 物理 AI KVM 新手体验：先调用 kvm_status 体检并告诉我是否支持 HID、当前 UDC 连接状态；然后用 ask_user 引导我打开空白编辑器并确认光标，经我确认后启用 HID 并以打字机节奏输入一句英文问候，最后自动安全恢复默认 USB 模式并汇报核验后的 UDC 状态。';
  startTask(prompt);
}
async function kvmGadget(profile) {
  const isoPath = document.getElementById('kvm-iso-path').value.trim();
  const r = await apiFetch('/api/kvm/gadget', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ profile, keep_adb: false, iso_path: isoPath || null })
  }).then(x => x.json());
  document.getElementById('kvm-raw-out').textContent = r.ok ? (r.output || 'OK') : ('失败: ' + r.error);
  refreshKvmStatus();
}
async function kvmIsoOp(operation) {
  const path = document.getElementById('kvm-iso-path').value.trim();
  const r = await apiFetch('/api/kvm/iso', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ operation, path: path || null, size_mb: 256 })
  }).then(x => x.json());
  document.getElementById('kvm-raw-out').textContent = r.ok ? (r.output || 'OK') : ('失败: ' + r.error);
  refreshKvmStatus();
}
async function kvmSendKey(keys, repeat) {
  const r = await apiFetch('/api/kvm/hid', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ kind: 'key', keys, repeat: repeat || 1 })
  }).then(x => x.json());
  document.getElementById('kvm-raw-out').textContent = r.ok ? r.output : ('HID失败: ' + r.error);
}
async function kvmTypeCmd(pressEnter) {
  const txt = document.getElementById('kvm-type-input').value;
  if (!txt) return;
  const r = await apiFetch('/api/kvm/hid', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ kind: 'type', text: txt, press_enter: !!pressEnter })
  }).then(x => x.json());
  document.getElementById('kvm-raw-out').textContent = r.ok ? r.output : ('HID失败: ' + r.error);
}
function captureKvmCamera() {
  const img = document.getElementById('kvm-camera-img');
  img.src = `/api/kvm/camera?lens=back&t=${Date.now()}`;
  img.onload = () => { img.style.display = 'block'; };
  img.onerror = () => { img.style.display = 'none'; alert('相机抓拍失败，请检查相机权限与 DeviceBridge'); };
}

let pilotLastKind = 'raw';

function openPilotModal() {
  document.getElementById('pilot-modal').classList.add('open');
  refreshPilotStatus();
}
function closePilotModal() { document.getElementById('pilot-modal').classList.remove('open'); }
function setPilotPkg(pkg) {
  if (!pkg) return;
  document.getElementById('pilot-pkg').value = pkg;
}
async function refreshPilotStatus() {
  const stEl = document.getElementById('pilot-status-line');
  const chipsEl = document.getElementById('pilot-quick-pkgs');
  const dlEl = document.getElementById('pilot-app-list');
  const pkgInput = document.getElementById('pilot-pkg');
  stEl.textContent = '正在探测 Root / LSPosed / 端上 DEX SDK 与已挂载 Hook...';
  try {
    const r = await apiFetch('/api/pilot/status').then(x => x.json());
    if (!r.ok) {
      stEl.textContent = '探测失败: ' + (r.error || 'unknown');
      return;
    }
    const lspText = (r.lsposed_active && r.minharness_module_seen)
      ? '✅已激活(模块已加载)'
      : (r.lsposed_active ? '🟡运行中(需勾作用域)' : (r.lsposed_installed ? '🟡已安装(待激活)' : '⚠️未检测到'));
    const cfgList = r.configured_packages || [];
    const apps = r.installed_apps || [];
    stEl.textContent = `Root: ${r.root_ready ? '✅' : '⚠️'}(${r.root_manager || '-'}) · Zygisk: ${r.zygisk_detected ? '✅' : '⚠️'} · LSPosed: ${lspText} · SDK: ${r.sdk_ready ? '✅就绪' : '⚠️未安装'} · 已挂Hook: ${cfgList.length}个`;

    dlEl.innerHTML = '';
    const seen = new Set();
    const addOpt = (pkg, label) => {
      if (!pkg || seen.has(pkg)) return;
      seen.add(pkg);
      const opt = document.createElement('option');
      opt.value = pkg;
      opt.label = label && label !== pkg ? `${label} (${pkg})` : pkg;
      dlEl.appendChild(opt);
    };
    cfgList.forEach(c => addOpt(c.package_name, c.package_name));
    if (r.foreground_package && r.foreground_package !== 'com.minharness.app') {
      addOpt(r.foreground_package, '前台应用');
    }
    apps.forEach(a => addOpt(a.package, a.label));

    chipsEl.innerHTML = '';
    if (r.foreground_package && r.foreground_package !== 'com.minharness.app') {
      const fgBtn = document.createElement('span');
      fgBtn.className = 'chip selected';
      fgBtn.textContent = `📱 前台: ${r.foreground_package}`;
      fgBtn.onclick = () => setPilotPkg(r.foreground_package);
      chipsEl.appendChild(fgBtn);
    }
    cfgList.forEach(c => {
      const scCount = (c.scripts || []).length;
      const chip = document.createElement('span');
      chip.className = 'chip';
      chip.textContent = `🧬 ${c.package_name} (${c.rules_total || 0}规/${scCount}脚)`;
      chip.onclick = () => setPilotPkg(c.package_name);
      chipsEl.appendChild(chip);
    });

    if (!pkgInput.value.trim()) {
      if (cfgList.length > 0 && cfgList[0].package_name) {
        pkgInput.value = cfgList[0].package_name;
      } else if (r.foreground_package && r.foreground_package !== 'com.minharness.app') {
        pkgInput.value = r.foreground_package;
      } else {
        pkgInput.value = 'com.android.settings';
      }
    }
  } catch (e) {
    stEl.textContent = '探测失败: ' + (e?.message || e);
  }
}
function startPilotAiScenario(kind) {
  const pkg = document.getElementById('pilot-pkg').value.trim();
  const targetDesc = pkg ? `目标应用包名：\`${pkg}\`` : '（请先通过 ask_user 向我确认目标应用包名）';
  let prompt = '';
  if (kind === 'check') {
    prompt = `请带我做一次 LSPilot Root/LSPosed 体检与通道验通（${targetDesc}）：\n1) 先调用 pilot_status 全面体检 Root 管理器、Zygisk、LSPosed 激活状态、MinHarness 模块加载日志与端上 SDK；\n2) 若缺少 LSPosed 或目标未勾选作用域，用通俗中文指引或通过 ask_user 协助完成；\n3) 通道确认后，如我同意验证目标应用，可下发一条安全的只读 trace 规则并触发一次，读取 pilot_read_logs 确认生效后清理该测试规则。`;
  } else if (kind === 'trace') {
    prompt = `请帮我对目标应用进行「活体界面溯源 & 实时 Trace 调试」（${targetDesc}）：\n1) 先调用 pilot_status 检查环境；\n2) 用 ask_user 问我想追踪哪个页面/按钮或逻辑（可结合 dev_inspect_app 或前台界面线索）；\n3) 调用 pilot_analyze_apk 锁定真实类名与方法签名（严禁盲猜），下发只读 trace 规则（include_stack=true）并触发（可按需使用后台 virtual_display），随后读取 pilot_read_logs 翻译成人话。`;
  } else if (kind === 'hook') {
    prompt = `我想用 LSPilot 对目标应用做「对话式动态 Hook 调教」（${targetDesc}）：\n1) 先调用 pilot_status 确认环境与 SDK 状态；\n2) 通过 ask_user 了解我想定制的合法 UI/UX 或调试目标；\n3) 先用 pilot_analyze_apk 反汇编核实方法签名并用只读 trace 验通，修改前用通俗中文向我确认后再下发 pilot_rules 或 pilot_deploy_script，并在重启触发后读取 pilot_read_logs 验效。`;
  } else {
    prompt = `请帮我进行「LSPilot Hook 排障急救或模块升级」（${targetDesc}）：\n1) 先调用 pilot_status、pilot_rules(operation="list")、pilot_scripts(operation="list") 与 pilot_read_logs(lines=150) 核查现状；\n2) 若失效或闪退则联查 dev_read_logcat 定位根因并询问我修复或回滚；\n3) 若当前 Hook 已稳定，询问我是否需要用 dev_init_project(template="lsposed") + dev_build_apk 将其固化打包为独立 LSPosed 模块 APK。`;
  }
  closePilotModal();
  startTask(prompt);
}
async function pilotCleanupPackage() {
  const pkg = document.getElementById('pilot-pkg').value.trim();
  if (!pkg) return alert('请输入或选择目标应用包名');
  const out = document.getElementById('pilot-output');
  out.textContent = `正在彻底清空 ${pkg} 的全部 Hook 规则与动态 DEX 脚本...`;
  const r = await apiFetch('/api/pilot/cleanup', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ package_name: pkg, force_stop: true })
  }).then(x => x.json());
  pilotLastKind = 'cleanup';
  out.textContent = r.ok ? `✅ 已彻底清空 ${pkg} 并强停目标应用\n${r.output || ''}` : ('清空失败: ' + r.error);
  refreshPilotStatus();
}
async function runPilotAnalyze() {
  const pkg = document.getElementById('pilot-pkg').value.trim();
  const mode = document.getElementById('pilot-mode').value;
  const q = document.getElementById('pilot-query').value.trim();
  const out = document.getElementById('pilot-output');
  if (!pkg) return alert('请输入目标应用包名');
  out.textContent = '正在纯 Rust 离线解析 APK / DEX，请稍候...';
  const payload = { package_name: pkg, mode, limit: 35 };
  if (mode === 'inspect_class') payload.class_name = q;
  else if (mode === 'disassemble_method') {
    const parts = q.split('#');
    payload.class_name = (parts[0] || '').trim();
    payload.method_name = (parts[1] || q).trim();
  } else if (q) payload.query = q;
  const r = await apiFetch('/api/pilot/analyze', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  }).then(x => x.json());
  pilotLastKind = `analyze:${mode}`;
  out.textContent = r.ok ? (r.report || '') : ('分析失败: ' + r.error);
}
async function loadPilotRules() {
  const pkg = document.getElementById('pilot-pkg').value.trim();
  if (!pkg) return alert('请输入目标应用包名');
  const [rulesResp, scriptsResp] = await Promise.all([
    apiFetch(`/api/pilot/rules/${encodeURIComponent(pkg)}`).then(x => x.json()),
    apiFetch('/api/pilot/scripts', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ operation: 'list', package_name: pkg })
    }).then(x => x.json()).catch(err => ({ ok: false, error: err?.message || String(err) }))
  ]);
  pilotLastKind = 'rules';
  document.getElementById('pilot-output').textContent =
    `=== 声明式热 Hook 规则 (rules.json) ===\n${JSON.stringify(rulesResp, null, 2)}\n\n=== 动态单文件 DEX 脚本 (scripts/*.dex) ===\n${JSON.stringify(scriptsResp, null, 2)}`;
}
async function loadPilotLogs() {
  const pkg = document.getElementById('pilot-pkg').value.trim();
  if (!pkg) return alert('请输入目标应用包名');
  const r = await apiFetch(`/api/pilot/logs/${encodeURIComponent(pkg)}?lines=120`).then(x => x.json());
  pilotLastKind = 'logs';
  document.getElementById('pilot-output').textContent = r.ok ? (r.log || '') : ('读取失败: ' + r.error);
}
function pilotSendOutputToAi(intent) {
  const pkg = document.getElementById('pilot-pkg').value.trim() || '(未指定包名)';
  const raw = document.getElementById('pilot-output').textContent || '';
  if (!raw.trim()) return alert('上方暂无可分析的结果内容');
  const clipped = raw.length > 5000 ? (raw.slice(0, 5000) + '\n...(已截断，其余部分可继续调用工具读取)') : raw;
  let prompt = '';
  if (intent === 'explain') {
    prompt = `请帮我用通俗中文解读下面这段针对 \`${pkg}\` 的 LSPilot 输出（来源：\`${pilotLastKind}\`）；如果是 Dalvik 反汇编结果请还原为等价 Java 伪代码，如果是日志请判断 Hook 是否命中并解释关键参数/报错：\n\n\`\`\`\n${clipped}\n\`\`\``;
  } else {
    prompt = `我刚针对 \`${pkg}\` 获取了下面这份 LSPilot 结果（来源：\`${pilotLastKind}\`）。请基于这些线索按需调用 pilot_analyze_apk 继续确认完整签名与真实逻辑，并用 ask_user 向我确认方案后，生成并下发安全的只读 Trace 或动态 Hook：\n\n\`\`\`\n${clipped}\n\`\`\``;
  }
  closePilotModal();
  startTask(prompt);
}

initAuthAndBoot();
