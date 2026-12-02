use crate::backend::shell_single_quote;
use crate::dev_builder::{build_art_java_cmd, validate_package_name};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PILOT_ROOT_DIR: &str = "/data/local/tmp/mh-pilot";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArgOverride {
    pub index: usize,
    #[serde(default = "default_str_type")]
    pub value_type: String,
    pub value: Value,
}

fn default_str_type() -> String {
    "string".to_string()
}

fn default_true() -> bool {
    true
}

fn default_max_logs() -> u32 {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PilotRule {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub class_name: String,
    pub method_name: String,
    #[serde(default)]
    pub param_types: Vec<String>,
    /// "trace" | "replace_return" | "modify_args" | "nop"
    pub action: String,
    #[serde(default)]
    pub value_type: Option<String>,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub arg_overrides: Vec<ArgOverride>,
    #[serde(default)]
    pub include_stack: bool,
    #[serde(default = "default_max_logs")]
    pub max_logs: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PilotPackageRules {
    pub package_name: String,
    #[serde(default)]
    pub rules: Vec<PilotRule>,
}

pub fn validate_pilot_id(id: &str, label: &str) -> Result<String> {
    let trimmed = id.trim();
    if trimmed.len() < 2 || trimmed.len() > 48 {
        return Err(anyhow!("{} must be 2..48 chars, got '{}'", label, trimmed));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return Err(anyhow!(
            "{} '{}' must contain only ASCII letters, digits, '_', or '-'",
            label,
            trimmed
        ));
    }
    Ok(trimmed.to_string())
}

pub fn normalize_pilot_rule(mut rule: PilotRule) -> Result<PilotRule> {
    rule.id = validate_pilot_id(&rule.id, "rule_id")?;
    rule.class_name = rule.class_name.trim().to_string();
    rule.method_name = rule.method_name.trim().to_string();
    if rule.class_name.is_empty() || rule.method_name.is_empty() {
        return Err(anyhow!("PilotRule requires non-empty class_name and method_name"));
    }
    let act = rule.action.trim().to_ascii_lowercase();
    if !matches!(act.as_str(), "trace" | "replace_return" | "modify_args" | "nop") {
        return Err(anyhow!(
            "unsupported PilotRule action '{}' (expected trace, replace_return, modify_args, or nop)",
            rule.action
        ));
    }
    rule.action = act;
    Ok(rule)
}

/// Build root shell script syncing JSON rules to both canonical store and `/data/data/<pkg>/cache/mh_pilot/rules.json`
/// with matching app UID/GID ownership and SELinux context so the LSPosed hook inside `<pkg>` can read it directly.
pub fn build_sync_rules_script(package_name: &str, json_payload: &str) -> Result<String> {
    let pkg = validate_package_name(package_name)?;
    let canonical = format!("{}/rules/{}.json", PILOT_ROOT_DIR, pkg);
    let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, json_payload.as_bytes());
    Ok(format!(
        r#"PKG={pkg}
mkdir -p {root_rules}
printf '%s' {b64} | base64 -d > {canonical}
chmod 0644 {canonical}
PKG_DIR="/data/data/$PKG"
[ -d "$PKG_DIR" ] || [ ! -d "/proc/1/root/data/data/$PKG" ] || PKG_DIR="/proc/1/root/data/data/$PKG"
if [ -d "$PKG_DIR" ]; then
  CACHE_DIR="$PKG_DIR/cache"
  mkdir -p "$CACHE_DIR"
  PILOT_DIR="$CACHE_DIR/mh_pilot"
  mkdir -p "$PILOT_DIR"
  cp -f {canonical} "$PILOT_DIR/rules.json"
  UID_GID=$(stat -c '%u:%g' "$PKG_DIR" 2>/dev/null)
  [ -n "$UID_GID" ] && chown -R "$UID_GID" "$PILOT_DIR" 2>/dev/null || true
  chcon -R --reference="$PKG_DIR" "$PILOT_DIR" 2>/dev/null || true
  chmod 0755 "$PILOT_DIR"
  chmod 0644 "$PILOT_DIR/rules.json"
  echo "synced_target=$PILOT_DIR/rules.json uid_gid=${{UID_GID:-unchanged}}"
else
  echo "canonical_saved={canonical} (target $PKG_DIR not initialized yet)"
fi
"#,
        pkg = shell_single_quote(&pkg),
        root_rules = shell_single_quote(&format!("{}/rules", PILOT_ROOT_DIR)),
        b64 = shell_single_quote(&b64),
        canonical = shell_single_quote(&canonical),
    ))
}

/// Build shell script that compiles a single Java hook script via on-device `ecj` + `d8` into a standalone `.dex`
/// (skipping aapt2/APK packaging/apksigner/pm install!) and deploys it to `/data/data/<pkg>/cache/mh_pilot/scripts/`.
pub fn build_deploy_script_cmd(
    sdk_dir: &str,
    package_name: &str,
    script_id: &str,
    class_name: &str,
    java_source: &str,
) -> Result<String> {
    let pkg = validate_package_name(package_name)?;
    let sid = validate_pilot_id(script_id, "script_id")?;
    let cls = class_name.trim();
    if cls.is_empty()
        || !cls
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '$'))
    {
        return Err(anyhow!("invalid Java class_name '{}'", class_name));
    }
    let rel_java = format!("{}.java", cls.replace('.', "/"));
    let work_dir = format!("{}/scripts_work/{}/{}", PILOT_ROOT_DIR, pkg, sid);
    let src_file = format!("{}/src/{}", work_dir, rel_java);
    let cls_dir = format!("{}/classes", work_dir);
    let dex_dir = format!("{}/dex", work_dir);
    let classes_txt = format!("{}/classes.txt", work_dir);
    let b64_src = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, java_source.as_bytes());

    let ecj_cmd = build_art_java_cmd(
        sdk_dir,
        &format!("{}/dex/ecj-art.jar", sdk_dir),
        "org.eclipse.jdt.internal.compiler.batch.Main",
        &format!(
            "-source 1.8 -target 1.8 -encoding UTF-8 -proc:none -nowarn -bootclasspath \"$BCP\" -d {} {}",
            shell_single_quote(&cls_dir),
            shell_single_quote(&src_file)
        ),
    );
    let d8_cmd = build_art_java_cmd(
        sdk_dir,
        &format!("{}/dex/d8-art.jar", sdk_dir),
        "com.android.tools.r8.D8",
        &format!(
            "--min-api 29 --release --thread-count 2 --lib {android_jar} --lib {xp_jar} --output {dex_dir} @{classes_txt}",
            android_jar = shell_single_quote(&format!("{}/lib/android.jar", sdk_dir)),
            xp_jar = shell_single_quote(&format!("{}/lib/xposed-api-82.jar", sdk_dir)),
            dex_dir = shell_single_quote(&dex_dir),
            classes_txt = classes_txt,
        ),
    );

    Ok(format!(
        r#"SDK={sdk_q}
[ -s "$SDK/dex/ecj-art.jar" ] && [ -s "$SDK/dex/d8-art.jar" ] && [ -s "$SDK/lib/xposed-api-82.jar" ] || {{
  echo "ERROR: On-device SDK (ecj/d8/xposed-api-82.jar) missing under $SDK. Run dev_sdk_status / dev_install_sdk first." >&2
  exit 2
}}
WORK={work_q}
rm -rf "$WORK"
mkdir -p "$(dirname {src_q})" {cls_q} {dex_q}
printf '%s' {b64_q} | base64 -d > {src_q}
BCP="$SDK/lib/android.jar"
[ -f "$SDK/lib/core-lambda-stubs.jar" ] && BCP="$BCP:$SDK/lib/core-lambda-stubs.jar"
BCP="$BCP:$SDK/lib/xposed-api-82.jar"
echo "=== [1/2] Compiling script with ecj on ART ==="
{ecj_cmd} || exit 3
find {cls_q} -name '*.class' | sort > {classes_txt_q}
[ -s {classes_txt_q} ] || {{ echo "ERROR: ecj produced no .class files" >&2; exit 3; }}
echo "=== [2/2] Dexing script with d8 on ART ==="
{d8_cmd} || exit 4
cp -f "$WORK/dex/classes.dex" "$WORK/{sid}.dex" || exit 5
[ -s "$WORK/{sid}.dex" ] || {{ echo "ERROR: failed producing classes.dex" >&2; exit 6; }}

PKG_DIR="/data/data/{pkg}"
[ -d "$PKG_DIR" ] || [ ! -d "/proc/1/root/data/data/{pkg}" ] || PKG_DIR="/proc/1/root/data/data/{pkg}"
mkdir -p "{root_scripts}/{pkg}"
cp -f "$WORK/{sid}.dex" "{root_scripts}/{pkg}/{sid}.dex"
printf '%s\n' {cls_q2} > "{root_scripts}/{pkg}/{sid}.meta"

if [ -d "$PKG_DIR" ]; then
  PILOT_SCRIPTS="$PKG_DIR/cache/mh_pilot/scripts"
  mkdir -p "$PILOT_SCRIPTS"
  cp -f "$WORK/{sid}.dex" "$PILOT_SCRIPTS/{sid}.dex"
  printf '%s\n' {cls_q2} > "$PILOT_SCRIPTS/{sid}.meta"
  UID_GID=$(stat -c '%u:%g' "$PKG_DIR" 2>/dev/null)
  [ -n "$UID_GID" ] && chown -R "$UID_GID" "$PKG_DIR/cache/mh_pilot" 2>/dev/null || true
  chcon -R --reference="$PKG_DIR" "$PKG_DIR/cache/mh_pilot" 2>/dev/null || true
  chmod 0755 "$PKG_DIR/cache/mh_pilot" "$PILOT_SCRIPTS"
  chmod 0444 "$PILOT_SCRIPTS/{sid}.dex" "$PILOT_SCRIPTS/{sid}.meta"
  echo "deployed_dex=$PILOT_SCRIPTS/{sid}.dex class={cls}"
else
  echo "staged_dex={root_scripts}/{pkg}/{sid}.dex (target $PKG_DIR missing)"
fi
"#,
        sdk_q = shell_single_quote(sdk_dir),
        work_q = shell_single_quote(&work_dir),
        src_q = shell_single_quote(&src_file),
        cls_q = shell_single_quote(&cls_dir),
        dex_q = shell_single_quote(&dex_dir),
        classes_txt_q = shell_single_quote(&classes_txt),
        b64_q = shell_single_quote(&b64_src),
        ecj_cmd = ecj_cmd,
        d8_cmd = d8_cmd,
        sid = sid,
        pkg = pkg,
        root_scripts = format!("{}/scripts", PILOT_ROOT_DIR),
        cls_q2 = shell_single_quote(cls),
        cls = cls,
    ))
}

pub fn build_read_pilot_logs_script(package_name: &str, lines: u32) -> Result<String> {
    let pkg = validate_package_name(package_name)?;
    let n = lines.clamp(10, 400);
    Ok(format!(
        r#"echo "=== [LSPilot Runtime Log: {pkg}] ==="
PKG_DIR="/data/data/{pkg}"
[ -d "$PKG_DIR" ] || [ ! -d "/proc/1/root/data/data/{pkg}" ] || PKG_DIR="/proc/1/root/data/data/{pkg}"
LOG_FILE="$PKG_DIR/cache/mh_pilot/pilot.log"
if [ -r "$LOG_FILE" ]; then
  tail -n {n} "$LOG_FILE"
else
  echo "(no pilot.log yet at $LOG_FILE)"
fi
echo "=== [LSPosed Module Logs (MinHarness)] ==="
LSP_HIT=0
for f in /data/adb/lspd/log/modules_*.log; do
  [ -r "$f" ] || continue
  LSP_HIT=1
  grep -i -E "MinHarness|LSPilot|{pkg}" "$f" 2>/dev/null | tail -n {n}
done
if [ "$LSP_HIT" -eq 0 ]; then
  echo "(no /data/adb/lspd/log/modules_*.log found)"
fi
"#,
        pkg = pkg,
        n = n
    ))
}

pub fn build_pilot_status_script(sdk_dir: &str) -> String {
    format!(
        r#"UID_VAL=$(id -u 2>/dev/null)
echo "root_uid=${{UID_VAL:-unknown}}"

ROOT_MGR="none"
if [ -x /data/adb/ksud ] || [ -x /data/adb/ksu/bin/ksud ]; then
  ROOT_MGR="kernelsu"
elif [ -d /data/adb/ap ] || [ -x /data/adb/apd ]; then
  ROOT_MGR="apatch"
elif [ -d /data/adb/magisk ] || command -v magisk >/dev/null 2>&1; then
  ROOT_MGR="magisk"
elif [ "${{UID_VAL:-1}}" = "0" ]; then
  ROOT_MGR="su"
fi
echo "root_manager=$ROOT_MGR"

ZYG=0
if [ -d /data/adb/magisk/zygisk ] || [ -f /data/adb/magisk/zygisk_enable ]; then
  ZYG=1
fi
for m in /data/adb/modules/*; do
  [ -d "$m" ] || continue
  [ -f "$m/disable" ] && continue
  [ -f "$m/remove" ] && continue
  mname=$(basename "$m" | tr 'A-Z' 'a-z')
  case "$mname" in
    *zygisk*|*rezygisk*) ZYG=1 ;;
  esac
done
echo "zygisk_detected=$ZYG"

LSP_INST=0
LSP_ACT=0
MOD_SEEN=0
[ -d /data/adb/lspd ] && LSP_INST=1
for m in /data/adb/modules/*; do
  [ -d "$m" ] || continue
  [ -f "$m/disable" ] && continue
  [ -f "$m/remove" ] && continue
  mname=$(basename "$m" | tr 'A-Z' 'a-z')
  case "$mname" in
    *lsposed*) LSP_INST=1 ;;
  esac
  if [ -r "$m/module.prop" ] && grep -qi "lsposed" "$m/module.prop" 2>/dev/null; then
    LSP_INST=1
  fi
done
for lf in /data/adb/lspd/log/modules_*.log; do
  [ -r "$lf" ] || continue
  LSP_ACT=1
  if grep -qiE "MinHarness-LSPilot|com\.minharness\.app" "$lf" 2>/dev/null; then
    MOD_SEEN=1
  fi
done
if [ "$LSP_ACT" -eq 0 ] && [ -r /data/adb/lspd/log/all.log ]; then
  LSP_ACT=1
fi
if [ "$MOD_SEEN" -eq 0 ]; then
  for pl in /data/data/*/cache/mh_pilot/pilot.log /proc/1/root/data/data/*/cache/mh_pilot/pilot.log; do
    if [ -s "$pl" ] && grep -qE '\[(HOOK|TRACE|SCRIPT)' "$pl" 2>/dev/null; then
      MOD_SEEN=1
      break
    fi
  done
fi
if [ "$MOD_SEEN" -eq 0 ] && command -v strings >/dev/null 2>&1; then
  if strings /data/adb/lspd/config/modules_config.db /data/adb/lspd/config/modules_config.db-wal 2>/dev/null | grep -qE 'com\.minharness\.app[a-zA-Z][a-zA-Z0-9_]*\.'; then
    MOD_SEEN=1
  fi
fi
echo "lsposed_installed=$LSP_INST"
echo "lsposed_active=$LSP_ACT"
echo "minharness_module_seen=$MOD_SEEN"

SDK={sdk_q}
SDK_OK=0
if [ -s "$SDK/dex/ecj-art.jar" ] && [ -s "$SDK/dex/d8-art.jar" ] && [ -s "$SDK/lib/xposed-api-82.jar" ]; then
  SDK_OK=1
fi
echo "sdk_ready=$SDK_OK"
echo "sdk_dir=$SDK"

FG_LINE=$(dumpsys activity activities 2>/dev/null | grep -m1 -E "mResumedActivity|topResumedActivity")
[ -z "$FG_LINE" ] && FG_LINE=$(dumpsys window 2>/dev/null | grep -m1 -E "mCurrentFocus|mFocusedApp")
FG_PKG=""
if [ -n "$FG_LINE" ]; then
  FG_PKG=$(printf '%s\n' "$FG_LINE" | tr ' \t' '\n' | grep '/' | head -n 1 | cut -d/ -f1 | grep -E '^[A-Za-z0-9_]+(\.[A-Za-z0-9_]+)+$')
fi
echo "foreground_package=$FG_PKG"

for rf in {root_rules}/*.json; do
  [ -f "$rf" ] || continue
  rpkg=$(basename "$rf" .json)
  rtotal=$(grep -c '"class_name"' "$rf" 2>/dev/null)
  [ -z "$rtotal" ] && rtotal=0
  rdis=$(grep -cE '"enabled"[[:space:]]*:[[:space:]]*false' "$rf" 2>/dev/null)
  [ -z "$rdis" ] && rdis=0
  ren=$((rtotal - rdis))
  [ "$ren" -lt 0 ] && ren=0
  echo "rule_pkg=$rpkg|$rtotal|$ren"
done

for sf in {root_scripts}/*/*.dex; do
  [ -f "$sf" ] || continue
  spkg=$(basename "$(dirname "$sf")")
  sid=$(basename "$sf" .dex)
  smeta="$(dirname "$sf")/$sid.meta"
  scls="com.minharness.pilot.PilotScript"
  [ -r "$smeta" ] && scls=$(head -n 1 "$smeta" 2>/dev/null | tr -d '\r\n')
  [ -z "$scls" ] && scls="com.minharness.pilot.PilotScript"
  echo "script_entry=$spkg|$sid|$scls"
done
"#,
        sdk_q = shell_single_quote(sdk_dir),
        root_rules = shell_single_quote(&format!("{}/rules", PILOT_ROOT_DIR)),
        root_scripts = shell_single_quote(&format!("{}/scripts", PILOT_ROOT_DIR)),
    )
}

pub fn build_manage_scripts_script(
    operation: &str,
    package_name: &str,
    script_id: Option<&str>,
) -> Result<String> {
    let pkg = validate_package_name(package_name)?;
    let op = operation.trim().to_ascii_lowercase();
    let canonical_dir = format!("{}/scripts/{}", PILOT_ROOT_DIR, pkg);
    let work_pkg_dir = format!("{}/scripts_work/{}", PILOT_ROOT_DIR, pkg);
    let resolve_pkg_dir = format!(
        "PKG_DIR=\"/data/data/{pkg}\"\n[ -d \"$PKG_DIR\" ] || [ ! -d \"/proc/1/root/data/data/{pkg}\" ] || PKG_DIR=\"/proc/1/root/data/data/{pkg}\"",
        pkg = pkg
    );

    match op.as_str() {
        "list" => Ok(format!(
            r#"CANON={canon_q}
{resolve_pkg_dir}
TARG="$PKG_DIR/cache/mh_pilot/scripts"
SEEN_IDS="|"
for sf in "$CANON"/*.dex; do
  [ -f "$sf" ] || continue
  sid=$(basename "$sf" .dex)
  SEEN_IDS="${{SEEN_IDS}}${{sid}}|"
  smeta="$CANON/$sid.meta"
  scls="com.minharness.pilot.PilotScript"
  [ -r "$smeta" ] && scls=$(head -n 1 "$smeta" 2>/dev/null | tr -d '\r\n')
  [ -z "$scls" ] && scls="com.minharness.pilot.PilotScript"
  synced=0
  [ -f "$TARG/$sid.dex" ] && synced=1
  echo "script=$sid|$scls|$synced"
done
for tf in "$TARG"/*.dex; do
  [ -f "$tf" ] || continue
  sid=$(basename "$tf" .dex)
  case "$SEEN_IDS" in
    *"|$sid|"*) continue ;;
  esac
  tmeta="$TARG/$sid.meta"
  scls="com.minharness.pilot.PilotScript"
  [ -r "$tmeta" ] && scls=$(head -n 1 "$tmeta" 2>/dev/null | tr -d '\r\n')
  [ -z "$scls" ] && scls="com.minharness.pilot.PilotScript"
  echo "script=$sid|$scls|1"
done
"#,
            canon_q = shell_single_quote(&canonical_dir),
            resolve_pkg_dir = resolve_pkg_dir,
        )),
        "delete" => {
            let sid = validate_pilot_id(
                script_id.ok_or_else(|| anyhow!("pilot_scripts(operation='delete') requires 'script_id'"))?,
                "script_id",
            )?;
            let work_sid_dir = format!("{}/{}", work_pkg_dir, sid);
            Ok(format!(
                r#"CANON={canon_q}
{resolve_pkg_dir}
TARG="$PKG_DIR/cache/mh_pilot/scripts"
WORK={work_q}
rm -f "$CANON/{sid}.dex" "$CANON/{sid}.meta" "$TARG/{sid}.dex" "$TARG/{sid}.meta"
rm -rf "$WORK"
echo "deleted_script={sid} pkg={pkg}"
"#,
                canon_q = shell_single_quote(&canonical_dir),
                resolve_pkg_dir = resolve_pkg_dir,
                work_q = shell_single_quote(&work_sid_dir),
                sid = sid,
                pkg = pkg,
            ))
        }
        "clear" => Ok(format!(
            r#"{resolve_pkg_dir}
TARG="$PKG_DIR/cache/mh_pilot/scripts"
rm -rf {canon_q} {work_q} "$TARG"
echo "cleared_all_scripts pkg={pkg}"
"#,
            resolve_pkg_dir = resolve_pkg_dir,
            canon_q = shell_single_quote(&canonical_dir),
            work_q = shell_single_quote(&work_pkg_dir),
            pkg = pkg,
        )),
        other => Err(anyhow!(
            "unsupported pilot_scripts operation '{}' (expected list, delete, or clear)",
            other
        )),
    }
}

pub fn build_cleanup_package_script(package_name: &str, force_stop: bool) -> Result<String> {
    let pkg = validate_package_name(package_name)?;
    let canonical_rule = format!("{}/rules/{}.json", PILOT_ROOT_DIR, pkg);
    let canonical_scripts = format!("{}/scripts/{}", PILOT_ROOT_DIR, pkg);
    let work_scripts = format!("{}/scripts_work/{}", PILOT_ROOT_DIR, pkg);
    let empty_rules_json = serde_json::json!({
        "package_name": pkg,
        "rules": []
    })
    .to_string();
    let b64_empty =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, empty_rules_json.as_bytes());
    let stop_cmd = if force_stop {
        format!(
            "am force-stop {} >/dev/null 2>&1 || true\necho \"force_stopped={}\"",
            shell_single_quote(&pkg),
            pkg
        )
    } else {
        "echo \"force_stopped=false\"".to_string()
    };

    Ok(format!(
        r#"PKG={pkg_q}
rm -f {rule_q}
rm -rf {scripts_q} {work_q}
PKG_DIR="/data/data/$PKG"
[ -d "$PKG_DIR" ] || [ ! -d "/proc/1/root/data/data/$PKG" ] || PKG_DIR="/proc/1/root/data/data/$PKG"
PILOT_DIR="$PKG_DIR/cache/mh_pilot"
if [ -d "$PILOT_DIR" ]; then
  printf '%s' {b64_q} | base64 -d > "$PILOT_DIR/rules.json"
  rm -rf "$PILOT_DIR/scripts"
  UID_GID=$(stat -c '%u:%g' "$PKG_DIR" 2>/dev/null)
  [ -n "$UID_GID" ] && chown -R "$UID_GID" "$PILOT_DIR/rules.json" 2>/dev/null || true
  chcon -R --reference="$PKG_DIR" "$PILOT_DIR/rules.json" 2>/dev/null || true
  chmod 0644 "$PILOT_DIR/rules.json"
  echo "cleaned_target=$PILOT_DIR"
else
  echo "cleaned_canonical_only=$PKG"
fi
{stop_cmd}
"#,
        pkg_q = shell_single_quote(&pkg),
        rule_q = shell_single_quote(&canonical_rule),
        scripts_q = shell_single_quote(&canonical_scripts),
        work_q = shell_single_quote(&work_scripts),
        b64_q = shell_single_quote(&b64_empty),
        stop_cmd = stop_cmd,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_pilot_rules_and_builds_sync_script() {
        let rule = normalize_pilot_rule(PilotRule {
            id: "trace_login".into(),
            enabled: true,
            class_name: "com.demo.AuthManager".into(),
            method_name: "isPro".into(),
            param_types: vec![],
            action: "REPLACE_RETURN".into(),
            value_type: Some("bool".into()),
            value: Some(Value::Bool(true)),
            arg_overrides: vec![],
            include_stack: false,
            max_logs: 20,
        })
        .unwrap();
        assert_eq!(rule.action, "replace_return");

        assert!(validate_pilot_id("../evil", "rule_id").is_err());

        let sync = build_sync_rules_script("com.demo.app", "{}").unwrap();
        assert!(sync.contains("/data/data/$PKG"));
        assert!(sync.contains("/proc/1/root/data/data/$PKG"));
        assert!(sync.contains("chcon -R --reference="));
        assert!(sync.contains("rules.json"));

        let deploy = build_deploy_script_cmd(
            "/data/local/tmp/mh-sdk",
            "com.demo.app",
            "hook1",
            "com.minharness.pilot.PilotScript",
            "package com.minharness.pilot; public class PilotScript {}",
        )
        .unwrap();
        assert!(deploy.contains("ecj-art.jar"));
        assert!(deploy.contains("-bootclasspath"));
        assert!(deploy.contains("-proc:none"));
        assert!(deploy.contains("d8-art.jar"));
        assert!(deploy.contains("--output"));
        assert!(!deploy.contains("unzip -p"));
        assert!(deploy.contains("/proc/1/root/data/data/com.demo.app"));
        assert!(deploy.contains("hook1.dex"));
    }

    #[test]
    fn builds_status_script_manage_and_cleanup_scripts() {
        let status = build_pilot_status_script("/data/local/tmp/mh-sdk");
        assert!(status.contains("lsposed_installed="));
        assert!(status.contains("minharness_module_seen="));
        assert!(status.contains("modules_config.db"));
        assert!(status.contains("sdk_ready="));
        assert!(status.contains("foreground_package="));
        assert!(status.contains("rule_pkg="));
        assert!(status.contains("script_entry="));

        let list_cmd = build_manage_scripts_script("list", "com.demo.app", None).unwrap();
        assert!(list_cmd.contains("/proc/1/root/data/data/com.demo.app"));
        assert!(list_cmd.contains("$PKG_DIR/cache/mh_pilot/scripts"));

        assert!(build_manage_scripts_script("delete", "com.demo.app", None).is_err());
        assert!(build_manage_scripts_script("delete", "com.demo.app", Some("../bad")).is_err());
        let del_cmd = build_manage_scripts_script("delete", "com.demo.app", Some("hook1")).unwrap();
        assert!(del_cmd.contains("hook1.dex"));
        assert!(del_cmd.contains("deleted_script=hook1"));

        let clear_cmd = build_manage_scripts_script("clear", "com.demo.app", None).unwrap();
        assert!(clear_cmd.contains("cleared_all_scripts pkg=com.demo.app"));

        let cleanup = build_cleanup_package_script("com.demo.app", true).unwrap();
        assert!(cleanup.contains("rules.json"));
        assert!(cleanup.contains("/proc/1/root/data/data/$PKG"));
        assert!(cleanup.contains("am force-stop 'com.demo.app'"));
        assert!(build_cleanup_package_script("../bad", true).is_err());

        let logs_cmd = build_read_pilot_logs_script("com.demo.app", 100).unwrap();
        assert!(logs_cmd.contains("if [ \"$LSP_HIT\" -eq 0 ]; then"));
        assert!(!logs_cmd.contains("[ \"$LSP_HIT\" -eq 0 ] &&"));
    }
}
