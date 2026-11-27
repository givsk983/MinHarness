use crate::backend::shell_single_quote;
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde::Deserialize;
use std::sync::OnceLock;
use std::time::Duration;

const UPDATE_BINARY_STUB: &str = r#"#!/sbin/sh
#################
# Initialization
#################
umask 022
ui_print() { echo "$1"; }

require_new_magisk() {
  ui_print "*******************************"
  ui_print " Please install Magisk v20.4+ or KernelSU!"
  ui_print "*******************************"
  exit 1
}

OUTFD=$2
ZIPFILE=$3

mount /data 2>/dev/null
[ -f /data/adb/magisk/util_functions.sh ] || require_new_magisk
. /data/adb/magisk/util_functions.sh
[ $MAGISK_VER_CODE -lt 20400 ] && require_new_magisk

install_module
exit 0
"#;

const UPDATER_SCRIPT_STUB: &str = "#MAGISK\n";

pub(crate) fn shared_github_client() -> Result<&'static Client> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c);
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent("MinHarness/0.2 (Android KernelSU Harness)")
        .build()
        .context("failed to build shared HTTP client for GitHub downloads")?;
    let _ = CLIENT.set(client);
    Ok(CLIENT.get().expect("client initialized"))
}

/// Validate a Magisk/KernelSU module ID to safe filename/directory characters.
pub fn validate_module_id(id: &str) -> Result<String> {
    let trimmed = id.trim();
    if trimmed.len() < 2 || trimmed.len() > 48 {
        return Err(anyhow!("module id must be 2..48 chars, got '{}'", trimmed));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(anyhow!(
            "module id '{}' contains invalid chars (allowed: a-zA-Z0-9_.-)",
            trimmed
        ));
    }
    if trimmed.starts_with('.') || trimmed.contains("..") {
        return Err(anyhow!(
            "module id '{}' cannot start with '.' or contain '..'",
            trimmed
        ));
    }
    Ok(trimmed.to_string())
}

/// Validate a GitHub `owner/repo` slug.
pub(crate) fn validate_github_repo(repo: &str) -> Result<(String, String)> {
    let clean = repo
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_end_matches(".git")
        .trim_matches('/');
    let (owner, name) = clean
        .split_once('/')
        .ok_or_else(|| anyhow!("GitHub repo must be in 'owner/repo' format, got '{}'", repo))?;
    let valid_part = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && !s.contains("..")
    };
    if !valid_part(owner) || !valid_part(name) || name.contains('/') {
        return Err(anyhow!("invalid GitHub repo slug '{}'", repo));
    }
    Ok((owner.to_string(), name.to_string()))
}

/// Sanitize an output path for module ZIPs / downloads so files only land in safe user storage.
pub fn sanitize_output_zip_path(output_path: Option<&str>, module_id: &str) -> Result<String> {
    let default_path = format!("/sdcard/Download/MinHarness/{}.zip", module_id);
    let Some(raw) = output_path.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_path);
    };
    if raw.contains("..") {
        return Err(anyhow!("output_path cannot contain '..'"));
    }
    let allowed_prefix = raw.starts_with("/sdcard/")
        || raw.starts_with("/storage/emulated/0/")
        || raw.starts_with("/data/local/tmp/");
    if !allowed_prefix {
        return Err(anyhow!(
            "output_path must be under /sdcard/ or /data/local/tmp/, got '{}'",
            raw
        ));
    }
    if raw.ends_with(".zip") {
        Ok(raw.to_string())
    } else {
        Ok(format!("{}.zip", raw))
    }
}

pub fn sanitize_dest_dir(dest_dir: Option<&str>) -> Result<String> {
    let default_dir = "/sdcard/Download/MinHarness".to_string();
    let Some(raw) = dest_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_dir);
    };
    if raw.contains("..") {
        return Err(anyhow!("dest_dir cannot contain '..'"));
    }
    let allowed_prefix = raw.starts_with("/sdcard/")
        || raw.starts_with("/storage/emulated/0/")
        || raw.starts_with("/data/local/tmp/");
    if !allowed_prefix {
        return Err(anyhow!(
            "dest_dir must be under /sdcard/ or /data/local/tmp/, got '{}'",
            raw
        ));
    }
    Ok(raw.trim_end_matches('/').to_string())
}

fn normalize_lf(s: &str) -> String {
    let mut out = s.replace("\r\n", "\n").replace('\r', "\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn ensure_shebang(script: &str) -> String {
    let norm = normalize_lf(script);
    if norm.starts_with("#!") {
        norm
    } else {
        format!("#!/system/bin/sh\n{}", norm)
    }
}

pub struct KsuModuleSpec<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    pub version_code: u32,
    pub author: &'a str,
    pub description: &'a str,
    pub service_sh: Option<&'a str>,
    pub post_fs_data_sh: Option<&'a str>,
    pub action_sh: Option<&'a str>,
    pub sepolicy_rule: Option<&'a str>,
    pub system_prop: Option<&'a str>,
}

/// Build a standard, flashable Magisk / KernelSU / APatch module ZIP in pure Rust (zero external zip binary required).
pub fn build_ksu_module_zip_from_spec(spec: &KsuModuleSpec<'_>) -> Result<Vec<u8>> {
    let clean_id = validate_module_id(spec.id)?;
    let clean_name = spec.name.trim().replace(['\r', '\n'], " ");
    let clean_ver = spec.version.trim().replace(['\r', '\n'], " ");
    let clean_author = spec.author.trim().replace(['\r', '\n'], " ");
    let clean_desc = spec.description.trim().replace(['\r', '\n'], " ");
    let ver_code = spec.version_code.max(1);

    let module_prop = format!(
        "id={}\nname={}\nversion={}\nversionCode={}\nauthor={}\ndescription={}\n",
        clean_id,
        if clean_name.is_empty() {
            &clean_id
        } else {
            &clean_name
        },
        if clean_ver.is_empty() {
            "v1.0.0"
        } else {
            &clean_ver
        },
        ver_code,
        if clean_author.is_empty() {
            "MinHarness"
        } else {
            &clean_author
        },
        clean_desc
    );

    let customize_sh = format!(
        "#!/system/bin/sh\n\
         ui_print \"***************************************\"\n\
         ui_print \"  {} ({})\"\n\
         ui_print \"  Generated by MinHarness\"\n\
         ui_print \"***************************************\"\n\
         set_perm_recursive \"$MODPATH\" 0 0 0755 0644\n\
         [ -f \"$MODPATH/service.sh\" ] && set_perm \"$MODPATH/service.sh\" 0 0 0755\n\
         [ -f \"$MODPATH/post-fs-data.sh\" ] && set_perm \"$MODPATH/post-fs-data.sh\" 0 0 0755\n\
         [ -f \"$MODPATH/action.sh\" ] && set_perm \"$MODPATH/action.sh\" 0 0 0755\n",
        clean_name.replace('"', "'"),
        clean_ver.replace('"', "'")
    );

    let mut files: Vec<(String, Vec<u8>)> = vec![
        (
            "META-INF/com/google/android/update-binary".to_string(),
            UPDATE_BINARY_STUB.as_bytes().to_vec(),
        ),
        (
            "META-INF/com/google/android/updater-script".to_string(),
            UPDATER_SCRIPT_STUB.as_bytes().to_vec(),
        ),
        ("module.prop".to_string(), module_prop.into_bytes()),
        ("customize.sh".to_string(), customize_sh.into_bytes()),
    ];

    if let Some(s) = spec.service_sh.filter(|x| !x.trim().is_empty()) {
        files.push(("service.sh".to_string(), ensure_shebang(s).into_bytes()));
    }
    if let Some(s) = spec.post_fs_data_sh.filter(|x| !x.trim().is_empty()) {
        files.push(("post-fs-data.sh".to_string(), ensure_shebang(s).into_bytes()));
    }
    if let Some(s) = spec.action_sh.filter(|x| !x.trim().is_empty()) {
        files.push(("action.sh".to_string(), ensure_shebang(s).into_bytes()));
    }
    if let Some(s) = spec.sepolicy_rule.filter(|x| !x.trim().is_empty()) {
        files.push(("sepolicy.rule".to_string(), normalize_lf(s).into_bytes()));
    }
    if let Some(p) = spec.system_prop.filter(|x| !x.trim().is_empty()) {
        files.push(("system.prop".to_string(), normalize_lf(p).into_bytes()));
    }

    Ok(build_stored_zip(&files))
}

#[allow(clippy::too_many_arguments)]
pub fn build_ksu_module_zip(
    id: &str,
    name: &str,
    version: &str,
    author: &str,
    description: &str,
    service_sh: Option<&str>,
    post_fs_data_sh: Option<&str>,
    system_prop: Option<&str>,
) -> Result<Vec<u8>> {
    build_ksu_module_zip_from_spec(&KsuModuleSpec {
        id,
        name,
        version,
        version_code: 1,
        author,
        description,
        service_sh,
        post_fs_data_sh,
        action_sh: None,
        sepolicy_rule: None,
        system_prop,
    })
}

/// Pure-Rust PKZIP writer using STORE (method 0) + standard IEEE CRC-32.
pub fn build_stored_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32_ieee(data);
        let size = data.len() as u32;
        let local_offset = out.len() as u32;

        // Local File Header (30 bytes + name)
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0x597Au16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        let unix_mode: u32 = if name.ends_with(".sh") || name.ends_with("update-binary") {
            0o100755 << 16
        } else {
            0o100644 << 16
        };

        // Central Directory File Header (46 bytes + name)
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&0x0314u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x597Au16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&unix_mode.to_le_bytes());
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);

    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub(crate) fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFFFFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB88320 & mask);
        }
    }
    !crc
}

/// Build a 100% read-only root shell forensics script covering live wattage/power sampling,
/// wakeup sources / batterystats / alarm wakeups, SurfaceFlinger/gfxinfo FPS & jank, and thermal throttling.
pub fn build_forensics_script(
    focus: &str,
    package_name: Option<&str>,
    sample_secs: u32,
) -> Result<String> {
    let f = focus.trim().to_ascii_lowercase();
    let focus_norm = if f.is_empty() { "all" } else { f.as_str() };
    let want_all = focus_norm == "all";
    let want_power = want_all || focus_norm == "power" || focus_norm == "battery";
    let want_wakelocks = want_all || focus_norm == "power" || focus_norm == "wakelocks";
    let want_fps = want_all || focus_norm == "fps";
    let want_thermal = want_all || focus_norm == "thermal" || focus_norm == "power";

    if !want_power && !want_wakelocks && !want_fps && !want_thermal {
        return Err(anyhow!(
            "unsupported forensics focus '{}' (allowed: all, power, fps, thermal, wakelocks)",
            focus
        ));
    }

    let clean_pkg = if let Some(raw) = package_name.map(str::trim).filter(|s| !s.is_empty()) {
        let valid = raw.contains('.')
            && !raw.contains("..")
            && raw
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'));
        if !valid {
            return Err(anyhow!("invalid package_name '{}' for forensics", raw));
        }
        Some(raw.to_string())
    } else {
        None
    };

    let secs = sample_secs.clamp(1, 8);
    let mut script = String::new();
    script.push_str("echo \"=== [MINHARNESS FORENSICS REPORT] ===\"\n");
    script.push_str("echo \"device=$(getprop ro.product.model) | android=$(getprop ro.build.version.release) | kernel=$(uname -r)\"\n");

    if want_power {
        script.push_str(&format!(
            r#"echo "=== [1. LIVE POWER, WATTAGE & FREQ SAMPLES ({secs}s)] ==="
BAT=/sys/class/power_supply/battery
for i in $(seq 1 {secs}); do
  v_raw=$(cat "$BAT/voltage_now" 2>/dev/null || echo 0)
  c_raw=$(cat "$BAT/current_now" 2>/dev/null || echo 0)
  st=$(cat "$BAT/status" 2>/dev/null || echo unknown)
  cap=$(cat "$BAT/capacity" 2>/dev/null || echo ?)
  v_abs=$(echo "$v_raw" | tr -d '-')
  c_abs=$(echo "$c_raw" | tr -d '-')
  v_mv=0; [ "${{v_abs:-0}}" -gt 100000 ] 2>/dev/null && v_mv=$((v_abs / 1000)) || v_mv=${{v_abs:-0}}
  c_ma=0; [ "${{c_abs:-0}}" -gt 25000 ] 2>/dev/null && c_ma=$((c_abs / 1000)) || c_ma=${{c_abs:-0}}
  mw=$((v_mv * c_ma / 1000))
  w_int=$((mw / 1000))
  w_frac=$((mw % 1000))
  w_pad=$(printf '%03d' "$w_frac" 2>/dev/null || echo "$w_frac")
  cpus=""
  for p in /sys/devices/system/cpu/cpufreq/policy*; do
    [ -r "$p/scaling_cur_freq" ] || continue
    cf=$(cat "$p/scaling_cur_freq" 2>/dev/null)
    cpus="$cpus $(basename "$p")=$((cf / 1000))MHz"
  done
  gpu=$(cat /sys/class/kgsl/kgsl-3d0/devfreq/cur_freq /sys/class/misc/mali0/device/devfreq/*/cur_freq 2>/dev/null | head -n 1)
  [ -n "$gpu" ] && gpu_mhz=$((gpu / 1000000)) || gpu_mhz=0
  tmax=0
  for tz in /sys/class/thermal/thermal_zone*; do
    t=$(cat "$tz/temp" 2>/dev/null || echo 0)
    [ "$t" -gt 1000 ] 2>/dev/null && t=$((t / 1000))
    [ "$t" -gt "$tmax" ] 2>/dev/null && [ "$t" -lt 120 ] 2>/dev/null && tmax=$t
  done
  echo "  sample#$i: bat=${{cap}}% ($st) V=${{v_mv}}mV I=${{c_raw}} (~${{w_int}}.${{w_pad}}W) | gpu=${{gpu_mhz}}MHz | max_temp=${{tmax}}C |$cpus"
  [ "$i" -lt {secs} ] && sleep 1
done
"#,
            secs = secs
        ));
    }

    if want_wakelocks {
        script.push_str(
            r#"echo "=== [2. KERNEL WAKEUP SOURCES & BATTERYSTATS] ==="
if [ -d /sys/class/wakeup ]; then
  echo "--- Top /sys/class/wakeup (by total_time_ms) ---"
  for w in /sys/class/wakeup/wakeup*; do
    [ -d "$w" ] || continue
    nm=$(cat "$w/name" 2>/dev/null)
    ms=$(cat "$w/total_time_ms" 2>/dev/null || echo 0)
    cnt=$(cat "$w/active_count" 2>/dev/null || echo 0)
    [ "${ms:-0}" -gt 0 ] 2>/dev/null && echo "$ms|$cnt|$nm"
  done | sort -t'|' -k1,1nr | head -n 15 | while IFS='|' read -r ms cnt nm; do
    echo "  ${ms}ms (count=${cnt}) : $nm"
  done
elif [ -r /sys/kernel/debug/wakeup_sources ]; then
  echo "--- /sys/kernel/debug/wakeup_sources ---"
  head -n 16 /sys/kernel/debug/wakeup_sources
fi
echo "--- Active Power Wake Locks ---"
dumpsys power 2>/dev/null | grep -A 25 "Wake Locks:" | head -n 26
echo "--- Batterystats Summary & Top Wake Locks ---"
dumpsys batterystats --charged 2>/dev/null | grep -E "Discharge:|Screen on:|Kernel Wake lock|Partial Wake lock|Uid u0a|Estimated power use" | head -n 25
echo "--- Top Alarm Wakeups (compact) ---"
dumpsys alarm 2>/dev/null | grep -E "Wakeups:|Top Alarms:" -A 8 | head -n 22
"#,
        );
    }

    if want_fps {
        let pkg_setup = if let Some(ref pkg) = clean_pkg {
            format!("TARGET_PKG={}\n", shell_single_quote(pkg))
        } else {
            r#"TARGET_PKG=$(dumpsys activity activities 2>/dev/null | grep -m 1 -E "topResumedActivity|mResumedActivity" | sed -n 's/.* \([a-zA-Z0-9_.]*\)\/.*/\1/p')
[ -z "$TARGET_PKG" ] && TARGET_PKG=$(dumpsys window 2>/dev/null | grep -m 1 -E "mCurrentFocus|mFocusedApp" | sed -n 's/.* \([a-zA-Z0-9_.]*\)\/.*/\1/p')
"#
            .to_string()
        };
        script.push_str("echo \"=== [3. FPS, FRAME JANK & DISPLAY RATE] ===\"\n");
        script.push_str(&pkg_setup);
        script.push_str(
            r#"echo "refresh_info=$(dumpsys display 2>/dev/null | grep -m 2 -E 'renderFrameRate|refreshRateOverride' | tr '\n' ' ')"
if [ -n "$TARGET_PKG" ]; then
  echo "target_pkg=$TARGET_PKG"
  dumpsys gfxinfo "$TARGET_PKG" 2>/dev/null | grep -E "Stats since:|Total frames rendered:|Janky frames|percentile:|Number Missed Vsync|Number High input latency|Number Slow UI thread|Number Slow bitmap uploads|Number Slow issue draw commands" | head -n 20
else
  echo "target_pkg=(none detected)"
fi
echo "--- Top CPU Processes ---"
top -b -n 1 -m 10 2>/dev/null || ps -A -o PID,RSS,NAME 2>/dev/null | head -n 15
"#,
        );
    }

    if want_thermal {
        script.push_str(
            r#"echo "=== [4. THERMAL & CPU FREQUENCY CLAMPING] ==="
dumpsys thermalservice 2>/dev/null | head -n 30
echo "--- CPU Policy Clamping Check ---"
for p in /sys/devices/system/cpu/cpufreq/policy*; do
  [ -d "$p" ] || continue
  hw_max=$(cat "$p/cpuinfo_max_freq" 2>/dev/null || echo 0)
  sc_max=$(cat "$p/scaling_max_freq" 2>/dev/null || echo 0)
  sc_cur=$(cat "$p/scaling_cur_freq" 2>/dev/null || echo 0)
  gov=$(cat "$p/scaling_governor" 2>/dev/null)
  clamp=""
  [ "${sc_max:-0}" -gt 0 ] 2>/dev/null && [ "${sc_max:-0}" -lt "${hw_max:-0}" ] 2>/dev/null && clamp=" [THERMAL/LIMIT CLAMPED]"
  echo "  $(basename "$p"): cur=$((sc_cur / 1000))MHz max_limit=$((sc_max / 1000))MHz hw_max=$((hw_max / 1000))MHz gov=$gov$clamp"
done
"#,
        );
    }

    Ok(script)
}

/// Build a 100% read-only root shell probe script covering battery fuel-gauge, hardware/SoC, and KernelSU environment.
pub fn build_probe_script(scope: &str) -> String {
    let s = scope.trim().to_ascii_lowercase();
    let want_bat = s == "all" || s == "battery";
    let want_hw = s == "all" || s == "hardware";
    let want_ksu = s == "all" || s == "ksu";

    let mut script = String::new();

    if want_bat {
        script.push_str(
            r#"echo "=== [BATTERY KERNEL FUEL-GAUGE] ==="
for base in /sys/class/power_supply/battery /sys/class/power_supply/bms /sys/class/qcom-battery /sys/class/oplus_chg; do
  if [ -d "$base" ]; then
    echo "--- $base ---"
    for f in charge_full charge_full_design charge_counter cycle_count battery_cycle capacity voltage_now voltage_max voltage_ocv current_now current_avg temp batt_pmic_temp health status technology model_name oem_battery_type soh battery_soh resistance rsoc_full ssoc_full charge_control_end_threshold; do
      if [ -r "$base/$f" ]; then
        val=$(head -n 1 "$base/$f" 2>/dev/null | tr -d '\r\n')
        [ -n "$val" ] && echo "  $f=$val"
      fi
    done
  fi
done
echo "--- dumpsys battery (summary) ---"
dumpsys battery 2>/dev/null | grep -E "level|scale|voltage|temperature|Charge counter|status|health|technology"
"#,
        );
    }

    if want_hw {
        script.push_str(
            r#"echo "=== [DEVICE & SOC HARDWARE] ==="
echo "model=$(getprop ro.product.model) | brand=$(getprop ro.product.brand) | device=$(getprop ro.product.device)"
echo "android=$(getprop ro.build.version.release) (SDK $(getprop ro.build.version.sdk)) | fingerprint=$(getprop ro.build.fingerprint)"
echo "soc_model=$(getprop ro.soc.model) | soc_mfg=$(getprop ro.soc.manufacturer) | platform=$(getprop ro.board.platform) | hardware=$(getprop ro.hardware)"
echo "kernel=$(uname -a)"
echo "selinux=$(getenforce 2>/dev/null)"
grep -E "MemTotal|MemAvailable|SwapTotal" /proc/meminfo 2>/dev/null
echo "--- CPU CLUSTERS ---"
for p in /sys/devices/system/cpu/cpufreq/policy*; do
  [ -d "$p" ] || continue
  echo "$(basename "$p"): cpus=$(cat "$p/related_cpus" 2>/dev/null) gov=$(cat "$p/scaling_governor" 2>/dev/null) min=$(cat "$p/cpuinfo_min_freq" 2>/dev/null) max=$(cat "$p/cpuinfo_max_freq" 2>/dev/null)"
  echo "  avail_govs=$(cat "$p/scaling_available_governors" 2>/dev/null)"
  echo "  avail_freqs=$(cat "$p/scaling_available_frequencies" 2>/dev/null)"
  if [ -d "$p/walt" ]; then
    walt_vals=""
    for wf in hispeed_freq hispeed_load pl down_rate_limit_us up_rate_limit_us rtg_boost_freq; do
      [ -r "$p/walt/$wf" ] && walt_vals="$walt_vals $wf=$(cat "$p/walt/$wf" 2>/dev/null)"
    done
    [ -n "$walt_vals" ] && echo "  walt:$walt_vals"
    echo "  walt_nodes=$(ls "$p/walt" 2>/dev/null | tr '\n' ' ')"
  fi
done
if [ -d /proc/sys/walt ]; then
  echo "--- WALT GLOBAL ---"
  for wf in sched_upmigrate sched_downmigrate sched_group_upmigrate sched_group_downmigrate sched_boost sched_ravg_window_nr_ticks; do
    [ -r "/proc/sys/walt/$wf" ] && echo "  $wf=$(cat "/proc/sys/walt/$wf" 2>/dev/null)"
  done
fi
if [ -d /sys/devices/system/cpu/cpu_boost ] || [ -d /sys/kernel/msm_performance/parameters ]; then
  echo "--- CPU BOOST / MSM_PERF ---"
  [ -d /sys/devices/system/cpu/cpu_boost ] && echo "  cpu_boost_nodes=$(ls /sys/devices/system/cpu/cpu_boost 2>/dev/null | tr '\n' ' ')"
  [ -r /sys/devices/system/cpu/cpu_boost/input_boost_freq ] && echo "  input_boost_freq=$(cat /sys/devices/system/cpu/cpu_boost/input_boost_freq 2>/dev/null)"
  [ -d /sys/kernel/msm_performance/parameters ] && echo "  msm_perf=$(ls /sys/kernel/msm_performance/parameters 2>/dev/null | tr '\n' ' ')"
fi
echo "--- GPU DEVFREQ & KGSL ---"
for g in /sys/class/kgsl/kgsl-3d0/devfreq /sys/class/misc/mali0/device/devfreq/*; do
  if [ -d "$g" ]; then
    echo "gpu_path=$g gov=$(cat "$g/governor" 2>/dev/null) cur=$(cat "$g/cur_freq" 2>/dev/null) min=$(cat "$g/min_freq" 2>/dev/null) max=$(cat "$g/max_freq" 2>/dev/null)"
    echo "  avail_govs=$(cat "$g/available_governors" 2>/dev/null)"
    echo "  avail_freqs=$(cat "$g/available_frequencies" 2>/dev/null)"
  fi
done
if [ -d /sys/class/kgsl/kgsl-3d0 ]; then
  echo "  kgsl: min_pwrlevel=$(cat /sys/class/kgsl/kgsl-3d0/min_pwrlevel 2>/dev/null) max_pwrlevel=$(cat /sys/class/kgsl/kgsl-3d0/max_pwrlevel 2>/dev/null) default_pwrlevel=$(cat /sys/class/kgsl/kgsl-3d0/default_pwrlevel 2>/dev/null) force_clk=$(cat /sys/class/kgsl/kgsl-3d0/force_clk_on 2>/dev/null) idle_timer=$(cat /sys/class/kgsl/kgsl-3d0/idle_timer 2>/dev/null) bus_split=$(cat /sys/class/kgsl/kgsl-3d0/bus_split 2>/dev/null) throttling=$(cat /sys/class/kgsl/kgsl-3d0/throttling 2>/dev/null)"
fi
echo "--- IO SCHEDULER ---"
for d in /sys/block/sda/queue /sys/block/sdb/queue /sys/block/dm-0/queue; do
  if [ -d "$d" ]; then
    echo "  $d: sched=$(cat "$d/scheduler" 2>/dev/null) nr_req=$(cat "$d/nr_requests" 2>/dev/null) rq_aff=$(cat "$d/rq_affinity" 2>/dev/null) nomerges=$(cat "$d/nomerges" 2>/dev/null) ra_kb=$(cat "$d/read_ahead_kb" 2>/dev/null)"
  fi
done
echo "--- SCHEDULER & UCLAMP ---"
for k in /proc/sys/kernel/sched_util_clamp_min /proc/sys/kernel/sched_util_clamp_max /proc/sys/kernel/sched_util_clamp_min_rt_default /dev/cpuctl/top-app/cpu.uclamp.min /dev/cpuctl/top-app/cpu.uclamp.max /dev/cpuctl/foreground/cpu.uclamp.min; do
  [ -r "$k" ] && echo "  $k=$(cat "$k" 2>/dev/null)"
done
echo "--- THERMAL ZONES (top 20) ---"
[ -r /sys/class/thermal/thermal_zone0/policy ] && echo "  thermal_zone0_policy=$(cat /sys/class/thermal/thermal_zone0/policy 2>/dev/null)"
c=0
for z in /sys/class/thermal/thermal_zone*; do
  [ -d "$z" ] || continue
  t=$(cat "$z/type" 2>/dev/null)
  v=$(cat "$z/temp" 2>/dev/null)
  echo "  $(basename "$z"): $t = $v"
  c=$((c + 1))
  [ "$c" -ge 20 ] && break
done
"#,
        );
    }

    if want_ksu {
        script.push_str(
            r#"echo "=== [ROOT & KERNELSU ENVIRONMENT] ==="
KSUD=""
for cand in /data/adb/ksud /data/adb/ksu/bin/ksud; do
  [ -x "$cand" ] && KSUD="$cand" && break
done
if [ -n "$KSUD" ]; then
  echo "ksud=$KSUD ($("$KSUD" -V 2>/dev/null))"
  echo "--- ksud module list ---"
  "$KSUD" module list 2>/dev/null
else
  echo "ksud=not_found"
  [ -x /system/bin/magisk ] && echo "magisk=$(magisk -v 2>/dev/null)"
fi
echo "--- /data/adb/modules summary ---"
if [ -d /data/adb/modules ]; then
  for m in /data/adb/modules/*; do
    [ -d "$m" ] || continue
    mid=$(basename "$m")
    mname=$(grep -m1 '^name=' "$m/module.prop" 2>/dev/null | cut -d= -f2-)
    mver=$(grep -m1 '^version=' "$m/module.prop" 2>/dev/null | cut -d= -f2-)
    st="enabled"
    [ -f "$m/disable" ] && st="disabled"
    [ -f "$m/remove" ] && st="pending_remove"
    echo "  $mid | $mname | $mver | [$st]"
  done
fi
echo "--- ksu/bin tools & Download zips ---"
ls /data/adb/ksu/bin 2>/dev/null | tr '\n' ' '; echo ""
ls -lh /sdcard/Download/*.zip /sdcard/Download/MinHarness/*.zip 2>/dev/null | head -n 20
"#,
        );
    }

    if script.is_empty() {
        return build_probe_script("all");
    }
    script
}

/// Build the root shell command for typed `ksu_module` operations.
pub fn build_ksu_module_command(operation: &str, target: Option<&str>) -> Result<String> {
    let find_ksud = "KSUD=''; for c in /data/adb/ksud /data/adb/ksu/bin/ksud; do [ -x \"$c\" ] && KSUD=\"$c\" && break; done; [ -n \"$KSUD\" ] || { echo 'ERROR: ksud binary not found'; exit 127; }";
    let op = operation.trim().to_ascii_lowercase();
    match op.as_str() {
        "list" => Ok(format!("{}; \"$KSUD\" module list", find_ksud)),
        "install" => {
            let zip_path = target
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("ksu_module install requires target zip path"))?;
            if zip_path.contains("..") || !zip_path.ends_with(".zip") {
                return Err(anyhow!(
                    "install target must be a clean .zip path, got '{}'",
                    zip_path
                ));
            }
            let q = shell_single_quote(zip_path);
            Ok(format!(
                "{}; [ -f {} ] || {{ echo 'ERROR: zip file not found'; exit 2; }}; unzip -l {} 2>/dev/null | grep -q 'module.prop' || {{ echo 'ERROR: zip does not contain module.prop'; exit 3; }}; \"$KSUD\" module install {}",
                find_ksud, q, q, q
            ))
        }
        "enable" | "disable" | "uninstall" | "undo-uninstall" => {
            let mod_id = target
                .map(validate_module_id)
                .transpose()?
                .ok_or_else(|| anyhow!("ksu_module '{}' requires a valid module id", op))?;
            Ok(format!(
                "{}; \"$KSUD\" module {} {}",
                find_ksud,
                op,
                shell_single_quote(&mod_id)
            ))
        }
        other => Err(anyhow!(
            "unsupported ksu_module operation '{}' (allowed: list, install, enable, disable, uninstall, undo-uninstall)",
            other
        )),
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

pub struct DownloadedReleaseAsset {
    pub repo: String,
    pub tag: String,
    pub asset_name: String,
    pub download_url: String,
    pub expected_sha256: Option<String>,
    pub bytes: Vec<u8>,
}

const MAX_DOWNLOAD_BYTES: usize = 80 * 1024 * 1024;

/// Fetch latest GitHub Release metadata & stream-download the best matching asset via rustls HTTPS.
/// Supports optional mirror prefix (`github_proxy` / `MH_GITHUB_PROXY`) and `GITHUB_TOKEN`.
pub async fn fetch_github_release_asset(
    repo: &str,
    asset_pattern: Option<&str>,
    github_proxy: Option<&str>,
) -> Result<DownloadedReleaseAsset> {
    let (owner, name) = validate_github_repo(repo)?;
    let slug = format!("{}/{}", owner, name);
    let api_url = format!("https://api.github.com/repos/{}/releases/latest", slug);
    let http = shared_github_client()?;

    let mut api_req = http
        .get(&api_url)
        .header("Accept", "application/vnd.github+json");
    if let Ok(tok) = std::env::var("GITHUB_TOKEN") {
        if !tok.trim().is_empty() {
            api_req = api_req.bearer_auth(tok.trim());
        }
    }

    let resp = api_req
        .send()
        .await
        .with_context(|| format!("failed to query GitHub releases for {}", slug))?;

    if !resp.status().is_success() {
        return Err(anyhow!(
            "GitHub API returned HTTP {} for {}",
            resp.status().as_u16(),
            slug
        ));
    }

    let release: GhRelease = resp
        .json()
        .await
        .context("failed to decode GitHub release JSON")?;

    if release.assets.is_empty() {
        return Err(anyhow!(
            "release {} ({}) has no downloadable assets",
            slug,
            release.tag_name
        ));
    }

    let pat_lower = asset_pattern
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let chosen = if let Some(ref pat) = pat_lower {
        release
            .assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().contains(pat))
    } else {
        release
            .assets
            .iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.ends_with(".zip") && !n.contains("debug") && !n.contains("source")
            })
            .or_else(|| {
                release
                    .assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".zip"))
            })
            .or_else(|| release.assets.first())
    };

    let Some(asset) = chosen else {
        let avail: Vec<&str> = release.assets.iter().map(|a| a.name.as_str()).collect();
        return Err(anyhow!(
            "no asset matching {:?} in {} {}. Available assets: {}",
            asset_pattern,
            slug,
            release.tag_name,
            avail.join(", ")
        ));
    };

    if asset.size as usize > MAX_DOWNLOAD_BYTES {
        return Err(anyhow!(
            "asset '{}' is {} bytes (>80MB safety cap)",
            asset.name,
            asset.size
        ));
    }

    let proxy_prefix = github_proxy
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            std::env::var("MH_GITHUB_PROXY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

    let effective_url = if let Some(prefix) = proxy_prefix {
        format!(
            "{}/{}",
            prefix.trim_end_matches('/'),
            asset.browser_download_url
        )
    } else {
        asset.browser_download_url.clone()
    };

    let mut dl = http
        .get(&effective_url)
        .send()
        .await
        .with_context(|| format!("failed to download {}", effective_url))?;

    if !dl.status().is_success() {
        return Err(anyhow!(
            "asset download failed with HTTP {} for {}",
            dl.status().as_u16(),
            asset.name
        ));
    }

    // Stream incrementally while enforcing strict 80MB ceiling
    let mut bytes = Vec::with_capacity((asset.size as usize).min(4 * 1024 * 1024));
    while let Some(chunk) = dl
        .chunk()
        .await
        .context("failed while streaming release asset")?
    {
        if bytes.len() + chunk.len() > MAX_DOWNLOAD_BYTES {
            return Err(anyhow!(
                "download exceeded 80MB safety cap for '{}'",
                asset.name
            ));
        }
        bytes.extend_from_slice(&chunk);
    }

    let expected_sha256 = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64);

    let _ = &release.name;
    Ok(DownloadedReleaseAsset {
        repo: slug,
        tag: release.tag_name,
        asset_name: asset.name.clone(),
        download_url: effective_url,
        expected_sha256,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_module_ids_and_repos() {
        assert_eq!(
            validate_module_id("mh_sched_8gen3").unwrap(),
            "mh_sched_8gen3"
        );
        assert!(validate_module_id("../evil").is_err());
        assert!(validate_module_id("bad id").is_err());

        assert_eq!(
            validate_github_repo("https://github.com/JingMatrix/LSPosed").unwrap(),
            ("JingMatrix".into(), "LSPosed".into())
        );
        assert!(validate_github_repo("not-a-repo").is_err());
    }

    #[test]
    fn builds_valid_ksu_module_zip_with_action_and_sepolicy() {
        let zip = build_ksu_module_zip_from_spec(&KsuModuleSpec {
            id: "mh_perf_test",
            name: "MH Perf Test",
            version: "v1.2.0",
            version_code: 12,
            author: "MinHarness",
            description: "Balanced scheduler tuning",
            service_sh: Some("echo hi\r\n"),
            post_fs_data_sh: None,
            action_sh: Some("echo action_ok\n"),
            sepolicy_rule: Some("allow su * * *\n"),
            system_prop: Some("ro.test.prop=1\r\n"),
        })
        .unwrap();

        assert_eq!(&zip[..4], &[0x50, 0x4b, 0x03, 0x04]);
        let eocd_pos = zip.len() - 22;
        assert_eq!(&zip[eocd_pos..eocd_pos + 4], &[0x50, 0x4b, 0x05, 0x06]);
        let text = String::from_utf8_lossy(&zip);
        assert!(text.contains("versionCode=12"));
        assert!(text.contains("action.sh"));
        assert!(text.contains("sepolicy.rule"));
        assert!(text.contains("#!/system/bin/sh\necho hi\n"));
    }

    #[test]
    fn builds_valid_forensics_scripts() {
        let all = build_forensics_script("all", Some("com.android.settings"), 4).unwrap();
        assert!(all.contains("LIVE POWER, WATTAGE & FREQ SAMPLES (4s)"));
        assert!(all.contains("KERNEL WAKEUP SOURCES"));
        assert!(all.contains("dumpsys gfxinfo"));
        assert!(all.contains("THERMAL & CPU FREQUENCY CLAMPING"));
        assert!(all.contains("'com.android.settings'"));

        let fps = build_forensics_script("fps", None, 10).unwrap();
        assert!(fps.contains("FPS, FRAME JANK"));
        assert!(!fps.contains("LIVE POWER"));

        assert!(build_forensics_script("bad_focus", None, 2).is_err());
        assert!(build_forensics_script("fps", Some("bad;rm -rf /"), 2).is_err());
    }
}
