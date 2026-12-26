const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const webDir = 'crates/mh-daemon/web';
const html = fs.readFileSync(path.join(webDir, 'index.html'), 'utf8');
const hasCssLink = /<link\b[^>]*rel=["']stylesheet["'][^>]*href=["']\/styles\.css["'][^>]*>/i.test(html);
const css = fs.readFileSync(path.join(webDir, 'styles.css'), 'utf8');
const cssOk = hasCssLink && css.trim().length > 0;

const re = /<script\b([^>]*)>([\s\S]*?)<\/script>/gi;
const scripts = [...html.matchAll(re)].map(m => {
  const attrs = m[1] || '';
  const srcMatch = attrs.match(/\bsrc=["']\/([^"']+)["']/i);
  if (srcMatch) {
    const file = path.join(webDir, srcMatch[1]);
    return { name: srcMatch[1], code: fs.readFileSync(file, 'utf8') };
  }
  return { name: '<inline>', code: m[2] };
});

for (const s of scripts) {
  new vm.Script(s.code, { filename: s.name });
}

const ids = [...html.replace(re, '').matchAll(/\sid=["']([^"']+)["']/g)].map(m => m[1]);
const allJs = scripts.map(s => s.code).join('\n');
const refs = [...allJs.matchAll(/getElementById\(\s*['"]([^'"]+)['"]\s*\)/g)].map(m => m[1]);
const templates = [...allJs.matchAll(/\sid=["']([^"'$]+)["']/g)].map(m => m[1]);
const dynamic = [...new Set(refs.filter(id => !ids.includes(id)))];
const missing = dynamic.filter(id => !templates.includes(id));
const dup = ids.filter((id, i) => ids.indexOf(id) !== i);

console.log({
  cssOk,
  cssBytes: css.length,
  scripts: scripts.length,
  scriptNames: scripts.map(s => s.name),
  ids: ids.length,
  refs: refs.length,
  unique: new Set(refs).size,
  dynamic,
  missing,
  dup,
});

const hasLocalLlmScript = scripts.some(s => s.name === 'local-llm.js');
const qrScript = scripts.find(s => s.name === 'qr-render.js');
const qrSafe = !!qrScript && !/\binnerHTML\b|\bouterHTML\b|\bdocument\.write\b/.test(qrScript.code);
if (!cssOk || scripts.length < 7 || !hasLocalLlmScript || !qrSafe || !refs.length || missing.length || dup.length) {
  console.error({ hasLocalLlmScript, hasQrScript: !!qrScript, qrSafe });
  process.exitCode = 1;
}
