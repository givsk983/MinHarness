use crate::backend::shell_single_quote;
use anyhow::{anyhow, Result};
use std::fmt::Write as _;

pub const DEFAULT_ISO_DIR: &str = "/sdcard/Download/MinHarness/isos";
pub const STATE_BACKUP_FILE: &str = "/data/local/tmp/mh_usb_orig.state";

/// Standard USB HID Boot Keyboard report descriptor (63 bytes, 8-byte input report).
/// Report format: [modifier_bits, reserved(0), key1, key2, key3, key4, key5, key6].
pub const KEYBOARD_REPORT_DESC: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x06, // Usage (Keyboard)
    0xA1, 0x01, // Collection (Application)
    0x05, 0x07, //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0, //   Usage Minimum (Left Control)
    0x29, 0xE7, //   Usage Maximum (Right GUI)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x75, 0x01, //   Report Size (1)
    0x95, 0x08, //   Report Count (8)
    0x81, 0x02, //   Input (Data, Variable, Absolute) - Modifier byte
    0x95, 0x01, //   Report Count (1)
    0x75, 0x08, //   Report Size (8)
    0x81, 0x03, //   Input (Constant) - Reserved byte
    0x95, 0x05, //   Report Count (5)
    0x75, 0x01, //   Report Size (1)
    0x05, 0x08, //   Usage Page (LEDs)
    0x19, 0x01, //   Usage Minimum (Num Lock)
    0x29, 0x05, //   Usage Maximum (Kana)
    0x91, 0x02, //   Output (Data, Variable, Absolute) - LED report
    0x95, 0x01, //   Report Count (1)
    0x75, 0x03, //   Report Size (3)
    0x91, 0x03, //   Output (Constant) - LED padding
    0x95, 0x06, //   Report Count (6)
    0x75, 0x08, //   Report Size (8)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x65, //   Logical Maximum (101)
    0x05, 0x07, //   Usage Page (Keyboard/Keypad)
    0x19, 0x00, //   Usage Minimum (0)
    0x29, 0x65, //   Usage Maximum (101)
    0x81, 0x00, //   Input (Data, Array) - 6-key rollover array
    0xC0, // End Collection
];

/// Standard USB HID Boot Relative Mouse + Wheel report descriptor (52 bytes, 4-byte input report).
/// Report format: [buttons, dx(i8), dy(i8), wheel(i8)].
pub const MOUSE_REL_REPORT_DESC: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xA1, 0x01, // Collection (Application)
    0x09, 0x01, //   Usage (Pointer)
    0xA1, 0x00, //   Collection (Physical)
    0x05, 0x09, //     Usage Page (Button)
    0x19, 0x01, //     Usage Minimum (Button 1)
    0x29, 0x03, //     Usage Maximum (Button 3)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x03, //     Report Count (3)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Variable, Absolute)
    0x95, 0x01, //     Report Count (1)
    0x75, 0x05, //     Report Size (5)
    0x81, 0x03, //     Input (Constant)
    0x05, 0x01, //     Usage Page (Generic Desktop)
    0x09, 0x30, //     Usage (X)
    0x09, 0x31, //     Usage (Y)
    0x09, 0x38, //     Usage (Wheel)
    0x15, 0x81, //     Logical Minimum (-127)
    0x25, 0x7F, //     Logical Maximum (127)
    0x75, 0x08, //     Report Size (8)
    0x95, 0x03, //     Report Count (3)
    0x81, 0x06, //     Input (Data, Variable, Relative)
    0xC0, //   End Collection
    0xC0, // End Collection
];

/// Absolute Pointer + Wheel HID report descriptor (63 bytes, 6-byte input report).
/// Report format: [buttons, x_lo, x_hi (0..32767), y_lo, y_hi (0..32767), wheel(i8)].
pub const MOUSE_ABS_REPORT_DESC: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xA1, 0x01, // Collection (Application)
    0x09, 0x01, //   Usage (Pointer)
    0xA1, 0x00, //   Collection (Physical)
    0x05, 0x09, //     Usage Page (Button)
    0x19, 0x01, //     Usage Minimum (Button 1)
    0x29, 0x03, //     Usage Maximum (Button 3)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x03, //     Report Count (3)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Variable, Absolute)
    0x95, 0x01, //     Report Count (1)
    0x75, 0x05, //     Report Size (5)
    0x81, 0x03, //     Input (Constant)
    0x05, 0x01, //     Usage Page (Generic Desktop)
    0x09, 0x30, //     Usage (X)
    0x09, 0x31, //     Usage (Y)
    0x15, 0x00, //     Logical Minimum (0)
    0x26, 0xFF, 0x7F, // Logical Maximum (32767)
    0x75, 0x10, //     Report Size (16)
    0x95, 0x02, //     Report Count (2)
    0x81, 0x02, //     Input (Data, Variable, Absolute)
    0x09, 0x38, //     Usage (Wheel)
    0x15, 0x81, //     Logical Minimum (-127)
    0x25, 0x7F, //     Logical Maximum (127)
    0x75, 0x08, //     Report Size (8)
    0x95, 0x01, //     Report Count (1)
    0x81, 0x06, //     Input (Data, Variable, Relative)
    0xC0, //   End Collection
    0xC0, // End Collection
];

pub const MOD_LCTRL: u8 = 0x01;
pub const MOD_LSHIFT: u8 = 0x02;
pub const MOD_LALT: u8 = 0x04;
pub const MOD_LGUI: u8 = 0x08;
pub const MOD_RCTRL: u8 = 0x10;
pub const MOD_RSHIFT: u8 = 0x20;
pub const MOD_RALT: u8 = 0x40;
pub const MOD_RGUI: u8 = 0x80;

/// Encode a single printable ASCII character (or `\n` / `\t`) into `(hid_modifier, hid_keycode)`.
pub fn encode_ascii_char(ch: char) -> Option<(u8, u8)> {
    match ch {
        'a'..='z' => Some((0, 0x04 + (ch as u8 - b'a'))),
        'A'..='Z' => Some((MOD_LSHIFT, 0x04 + (ch as u8 - b'A'))),
        '1'..='9' => Some((0, 0x1E + (ch as u8 - b'1'))),
        '0' => Some((0, 0x27)),
        '\n' | '\r' => Some((0, 0x28)),
        '\t' => Some((0, 0x2B)),
        ' ' => Some((0, 0x2C)),
        '-' => Some((0, 0x2D)),
        '_' => Some((MOD_LSHIFT, 0x2D)),
        '=' => Some((0, 0x2E)),
        '+' => Some((MOD_LSHIFT, 0x2E)),
        '[' => Some((0, 0x2F)),
        '{' => Some((MOD_LSHIFT, 0x2F)),
        ']' => Some((0, 0x30)),
        '}' => Some((MOD_LSHIFT, 0x30)),
        '\\' => Some((0, 0x31)),
        '|' => Some((MOD_LSHIFT, 0x31)),
        ';' => Some((0, 0x33)),
        ':' => Some((MOD_LSHIFT, 0x33)),
        '\'' => Some((0, 0x34)),
        '"' => Some((MOD_LSHIFT, 0x34)),
        '`' => Some((0, 0x35)),
        '~' => Some((MOD_LSHIFT, 0x35)),
        ',' => Some((0, 0x36)),
        '<' => Some((MOD_LSHIFT, 0x36)),
        '.' => Some((0, 0x37)),
        '>' => Some((MOD_LSHIFT, 0x37)),
        '/' => Some((0, 0x38)),
        '?' => Some((MOD_LSHIFT, 0x38)),
        '!' => Some((MOD_LSHIFT, 0x1E)),
        '@' => Some((MOD_LSHIFT, 0x1F)),
        '#' => Some((MOD_LSHIFT, 0x20)),
        '$' => Some((MOD_LSHIFT, 0x21)),
        '%' => Some((MOD_LSHIFT, 0x22)),
        '^' => Some((MOD_LSHIFT, 0x23)),
        '&' => Some((MOD_LSHIFT, 0x24)),
        '*' => Some((MOD_LSHIFT, 0x25)),
        '(' => Some((MOD_LSHIFT, 0x26)),
        ')' => Some((MOD_LSHIFT, 0x27)),
        _ => None,
    }
}

fn named_key_to_hid(token_upper: &str) -> Option<(u8, u8)> {
    match token_upper {
        "CTRL" | "CONTROL" | "LCTRL" => Some((MOD_LCTRL, 0)),
        "RCTRL" => Some((MOD_RCTRL, 0)),
        "SHIFT" | "LSHIFT" => Some((MOD_LSHIFT, 0)),
        "RSHIFT" => Some((MOD_RSHIFT, 0)),
        "ALT" | "LALT" | "OPTION" | "OPT" => Some((MOD_LALT, 0)),
        "RALT" => Some((MOD_RALT, 0)),
        "WIN" | "SUPER" | "GUI" | "CMD" | "COMMAND" | "META" | "LGUI" => Some((MOD_LGUI, 0)),
        "RGUI" | "RWIN" => Some((MOD_RGUI, 0)),
        "ENTER" | "RETURN" => Some((0, 0x28)),
        "ESC" | "ESCAPE" => Some((0, 0x29)),
        "BACKSPACE" | "BKSP" | "BS" => Some((0, 0x2A)),
        "TAB" => Some((0, 0x2B)),
        "SPACE" => Some((0, 0x2C)),
        "MINUS" => Some((0, 0x2D)),
        "EQUAL" => Some((0, 0x2E)),
        "PLUS" => Some((MOD_LSHIFT, 0x2E)),
        "CAPSLOCK" | "CAPS" => Some((0, 0x39)),
        "F1" => Some((0, 0x3A)),
        "F2" => Some((0, 0x3B)),
        "F3" => Some((0, 0x3C)),
        "F4" => Some((0, 0x3D)),
        "F5" => Some((0, 0x3E)),
        "F6" => Some((0, 0x3F)),
        "F7" => Some((0, 0x40)),
        "F8" => Some((0, 0x41)),
        "F9" => Some((0, 0x42)),
        "F10" => Some((0, 0x43)),
        "F11" => Some((0, 0x44)),
        "F12" => Some((0, 0x45)),
        "PRINTSCREEN" | "PRTSC" | "SYSRQ" => Some((0, 0x46)),
        "SCROLLLOCK" => Some((0, 0x47)),
        "PAUSE" | "BREAK" => Some((0, 0x48)),
        "INSERT" | "INS" => Some((0, 0x49)),
        "HOME" => Some((0, 0x4A)),
        "PAGEUP" | "PGUP" => Some((0, 0x4B)),
        "DELETE" | "DEL" => Some((0, 0x4C)),
        "END" => Some((0, 0x4D)),
        "PAGEDOWN" | "PGDN" => Some((0, 0x4E)),
        "RIGHT" => Some((0, 0x4F)),
        "LEFT" => Some((0, 0x50)),
        "DOWN" => Some((0, 0x51)),
        "UP" => Some((0, 0x52)),
        "NUMLOCK" => Some((0, 0x53)),
        "MENU" | "APP" => Some((0, 0x65)),
        _ => None,
    }
}

/// Parse a key or chord like `"F12"`, `"CTRL+ALT+DEL"`, `"CMD+SPACE"`, `"CMD+-"`, `"A"`.
pub fn parse_key_combo(spec: &str) -> Result<(u8, Vec<u8>)> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("empty key specification"));
    }

    // Handle literal single-character '+' or '-' when not used as separator
    if trimmed == "+" {
        let (m, k) = encode_ascii_char('+').unwrap();
        return Ok((m, vec![k]));
    }
    if trimmed == "-" {
        let (m, k) = encode_ascii_char('-').unwrap();
        return Ok((m, vec![k]));
    }

    let parts: Vec<&str> = if trimmed.contains('+') {
        trimmed
            .split('+')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        trimmed
            .split('-')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    };
    if parts.is_empty() {
        return Err(anyhow!("empty key combination '{}'", spec));
    }

    let mut modifiers = 0u8;
    let mut keys: Vec<u8> = Vec::new();
    for part in parts {
        let upper = part.to_ascii_uppercase();
        if let Some((m, k)) = named_key_to_hid(&upper) {
            modifiers |= m;
            if k != 0 && !keys.contains(&k) && keys.len() < 6 {
                keys.push(k);
            }
        } else if part.chars().count() == 1 {
            let ch = part.chars().next().unwrap();
            let (m, k) = encode_ascii_char(ch)
                .ok_or_else(|| anyhow!("unsupported HID key character '{}'", ch))?;
            // Preserve explicit shift if user wrote SHIFT+a or uppercase A without SHIFT
            if ch.is_ascii_uppercase() && (modifiers & (MOD_LSHIFT | MOD_RSHIFT)) == 0 {
                // In chords like CTRL+C, treat letters as unshifted unless SHIFT explicitly given
                if modifiers == 0 {
                    modifiers |= m;
                }
            } else {
                modifiers |= m;
            }
            if !keys.contains(&k) && keys.len() < 6 {
                keys.push(k);
            }
        } else {
            return Err(anyhow!("unknown HID key name '{}'", part));
        }
    }

    if modifiers == 0 && keys.is_empty() {
        return Err(anyhow!("no valid HID keys parsed from '{}'", spec));
    }
    Ok((modifiers, keys))
}

pub fn encode_keyboard_report(modifier: u8, keys: &[u8]) -> [u8; 8] {
    let mut rpt = [0u8; 8];
    rpt[0] = modifier;
    for (i, &k) in keys.iter().take(6).enumerate() {
        rpt[2 + i] = k;
    }
    rpt
}

pub fn encode_mouse_rel_report(buttons: u8, dx: i8, dy: i8, wheel: i8) -> [u8; 4] {
    [buttons & 0x07, dx as u8, dy as u8, wheel as u8]
}

pub fn encode_mouse_abs_report(buttons: u8, norm_x: u16, norm_y: u16, wheel: i8) -> [u8; 6] {
    let sx = ((norm_x.min(1000) as u32 * 32767) / 1000) as u16;
    let sy = ((norm_y.min(1000) as u32 * 32767) / 1000) as u16;
    let [x_lo, x_hi] = sx.to_le_bytes();
    let [y_lo, y_hi] = sy.to_le_bytes();
    [buttons & 0x07, x_lo, x_hi, y_lo, y_hi, wheel as u8]
}

pub fn mouse_button_mask(button: Option<&str>) -> u8 {
    match button.unwrap_or("left").trim().to_ascii_lowercase().as_str() {
        "right" | "r" => 0x02,
        "middle" | "m" => 0x04,
        "none" => 0x00,
        _ => 0x01,
    }
}

/// Format raw bytes as a `printf` octal escape literal suitable for POSIX/Android shell.
pub fn bytes_to_printf_octal(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 4);
    for &b in bytes {
        let _ = write!(out, "\\{:03o}", b);
    }
    out
}

/// Build a shell command writing a raw HID report to `dev_path` with bounded timeout.
pub fn build_hid_shell_write_cmd(dev_path: &str, report: &[u8]) -> String {
    format!(
        "timeout 2 sh -c {} || (printf '{}' > {})",
        shell_single_quote(&format!(
            "printf '{}' > {}",
            bytes_to_printf_octal(report),
            dev_path
        )),
        bytes_to_printf_octal(report),
        shell_single_quote(dev_path)
    )
}

/// Write a raw HID report to `/dev/hidgX` using non-blocking open + poll(POLLOUT) + write
/// so disconnected or suspended USB hosts never block the daemon thread.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn write_hid_report_nonblock(dev_path: &str, report: &[u8], timeout_ms: i32) -> Result<()> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    let cpath = CString::new(dev_path).map_err(|_| anyhow!("invalid hid device path"))?;
    let raw_fd = unsafe { libc::open(cpath.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if raw_fd < 0 {
        return Err(anyhow!(
            "cannot open {}: {} (enable USB HID gadget profile first)",
            dev_path,
            std::io::Error::last_os_error()
        ));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let mut pfd = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLOUT,
        revents: 0,
    };
    let prc = unsafe { libc::poll(&mut pfd, 1, timeout_ms.max(50)) };
    if prc == 0 {
        return Err(anyhow!(
            "HID write timed out on {} (USB host not connected or suspended)",
            dev_path
        ));
    }
    if prc < 0 {
        return Err(anyhow!(
            "HID poll error on {}: {}",
            dev_path,
            std::io::Error::last_os_error()
        ));
    }
    let w = unsafe {
        libc::write(
            fd.as_raw_fd(),
            report.as_ptr() as *const libc::c_void,
            report.len(),
        )
    };
    if w < 0 {
        return Err(anyhow!(
            "HID write failed on {}: {}",
            dev_path,
            std::io::Error::last_os_error()
        ));
    }
    if (w as usize) < report.len() {
        return Err(anyhow!(
            "partial HID write on {}: {}/{} bytes",
            dev_path,
            w,
            report.len()
        ));
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn write_hid_report_nonblock(_dev_path: &str, _report: &[u8], _timeout_ms: i32) -> Result<()> {
    Err(anyhow!("direct /dev/hidg* writes require local Android/Linux transport"))
}

/// Immediately send all-zero HID release packets to any active `/dev/hidg0..3` devices.
/// Called by the Volume-Down hardware killswitch to guarantee no keys/buttons stay stuck.
pub fn emergency_release_all_hid() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let zeros = [0u8; 8];
        for idx in 0..4 {
            let path = format!("/dev/hidg{}", idx);
            if std::path::Path::new(&path).exists() {
                let _ = write_hid_report_nonblock(&path, &zeros[..8], 60);
                let _ = write_hid_report_nonblock(&path, &zeros[..4], 60);
            }
        }
    }
}

pub fn sanitize_iso_path(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("ISO/image path cannot be empty"));
    }
    if trimmed.contains("..") || trimmed.contains('\0') {
        return Err(anyhow!("invalid ISO path '{}': '..' is not allowed", trimmed));
    }
    let allowed = trimmed.starts_with("/sdcard/")
        || trimmed.starts_with("/storage/emulated/0/")
        || trimmed.starts_with("/data/local/tmp/");
    if !allowed {
        return Err(anyhow!(
            "ISO/image path '{}' must live under /sdcard/ or /data/local/tmp/",
            trimmed
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.ends_with(".iso") || lower.ends_with(".img")) {
        return Err(anyhow!("image file '{}' must end with .iso or .img", trimmed));
    }
    Ok(trimmed.to_string())
}

/// Zero-subprocess check for whether USB-C is currently in L3 KVM mode or has an unrecovered USB backup state.
pub fn detect_local_kvm_active() -> (bool, String) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::path::Path;
        let has_kbd = Path::new("/config/usb_gadget/g1/configs/b.1/hid.mh_kbd").exists()
            || Path::new("/dev/hidg0").exists();
        let has_mouse = Path::new("/config/usb_gadget/g1/configs/b.1/hid.mh_mouse").exists()
            || Path::new("/dev/hidg1").exists();
        let has_hid = has_kbd || has_mouse;
        let has_storage =
            Path::new("/config/usb_gadget/g1/configs/b.1/mass_storage.mh0").exists();
        if has_hid && has_storage {
            return (true, "HID + 虚拟光驱".to_string());
        }
        if has_hid {
            return (true, "HID 物理键鼠".to_string());
        }
        if has_storage {
            return (true, "虚拟光驱".to_string());
        }
        if Path::new(STATE_BACKUP_FILE).exists() {
            let udc_empty = std::fs::read_to_string("/config/usb_gadget/g1/UDC")
                .map(|s| s.trim().is_empty())
                .unwrap_or(false);
            let summary = if udc_empty {
                "USB 控制器未绑定 · 待恢复".to_string()
            } else {
                "USB 待恢复".to_string()
            };
            return (true, summary);
        }
        (false, String::new())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        (false, String::new())
    }
}

pub fn build_kvm_probe_script() -> String {
    format!(
        r#"echo "=== [USB GADGET & KVM CAPABILITIES] ==="
echo "kernel=$(uname -r)"
echo "usb_config=$(getprop sys.usb.config 2>/dev/null)"
echo "persist_usb_config=$(getprop persist.sys.usb.config 2>/dev/null)"
echo "usb_state=$(getprop sys.usb.state 2>/dev/null)"
echo "usb_controller=$(getprop sys.usb.controller 2>/dev/null)"
echo "udc_list=$(ls /sys/class/udc 2>/dev/null | tr '\n' ' ')"
if [ -r /proc/config.gz ]; then
  KCFG=$(gzip -dc /proc/config.gz 2>/dev/null | grep -E "CONFIG_USB_CONFIGFS_F_HID=|CONFIG_USB_F_HID=|CONFIG_USB_CONFIGFS_MASS_STORAGE=|CONFIG_USB_CONFIGFS_F_MASS_STORAGE=|CONFIG_USB_F_MASS_STORAGE=|CONFIG_USB_CONFIGFS_F_RNDIS=|CONFIG_USB_CONFIGFS_F_NCM=" | tr '\n' ' ')
  echo "kernel_config=$KCFG"
else
  echo "kernel_config=(/proc/config.gz unavailable)"
fi
G=""
for cand in /config/usb_gadget/g1 /config/usb_gadget/*; do
  [ -d "$cand" ] && G="$cand" && break
done
echo "gadget_root=${{G:-none}}"
if [ -n "$G" ]; then
  G_UDC=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
  echo "gadget_udc=$G_UDC"
  PROBE_UDC="$G_UDC"
  [ -n "$PROBE_UDC" ] || PROBE_UDC=$(getprop sys.usb.controller 2>/dev/null | tr -d '\r\n')
  [ -n "$PROBE_UDC" ] || PROBE_UDC=$(ls /sys/class/udc 2>/dev/null | head -n 1 | tr -d '\r\n')
  UDC_ST=""
  [ -n "$PROBE_UDC" ] && [ -r "/sys/class/udc/$PROBE_UDC/state" ] && UDC_ST=$(cat "/sys/class/udc/$PROBE_UDC/state" 2>/dev/null | tr -d '\r\n')
  echo "udc_state=${{UDC_ST:-unknown}}"
  echo "gadget_functions=$(ls "$G/functions" 2>/dev/null | tr '\n' ' ')"
  echo "gadget_linked=$(ls "$G/configs/b.1" 2>/dev/null | tr '\n' ' ')"
  for lun in "$G"/functions/mass_storage*/lun.0; do
    if [ -d "$lun" ]; then
      echo "lun_path=$lun file=$(cat "$lun/file" 2>/dev/null) cdrom=$(cat "$lun/cdrom" 2>/dev/null) ro=$(cat "$lun/ro" 2>/dev/null)"
    fi
  done
else
  echo "udc_state=none"
fi
if [ -f {state_file} ]; then
  echo "backup_exists=1"
else
  echo "backup_exists=0"
fi
echo "hid_devices=$(ls -l /dev/hidg* 2>/dev/null | tr '\n' ';')"
ISO_DIR={iso_dir}
mkdir -p "$ISO_DIR" 2>/dev/null || true
echo "iso_dir=$ISO_DIR"
ls -lh "$ISO_DIR" 2>/dev/null | head -n 30
"#,
        state_file = shell_single_quote(STATE_BACKUP_FILE),
        iso_dir = shell_single_quote(DEFAULT_ISO_DIR)
    )
}

fn build_restore_gadget_script() -> String {
    format!(
        r#"G="/config/usb_gadget/g1"
for p in /dev/hidg0 /dev/hidg1 /dev/hidg2 /dev/hidg3; do
  if [ -e "$p" ]; then
    timeout 1 sh -c "printf '\000\000\000\000\000\000\000\000' > '$p'" 2>/dev/null || true
  fi
done

ORIG=""
ORIG_PERSIST=""
ORIG_UDC=""
ORIG_SVC=""
if [ -f {state_file} ]; then
  ORIG=$(grep -m1 '^orig_config=' {state_file} 2>/dev/null | cut -d= -f2- | tr -d '\r\n')
  ORIG_PERSIST=$(grep -m1 '^orig_persist=' {state_file} 2>/dev/null | cut -d= -f2- | tr -d '\r\n')
  ORIG_UDC=$(grep -m1 '^orig_udc=' {state_file} 2>/dev/null | cut -d= -f2- | tr -d '\r\n')
  ORIG_SVC=$(grep -m1 '^orig_svc_funcs=' {state_file} 2>/dev/null | cut -d= -f2- | tr -d '\r\n')
fi
if [ -z "$ORIG" ] || [ "$ORIG" = "none" ]; then
  ORIG="$ORIG_PERSIST"
fi
if [ -z "$ORIG" ] || [ "$ORIG" = "none" ]; then
  ORIG=$(getprop persist.sys.usb.config 2>/dev/null | tr -d '\r\n')
fi
if [ -z "$ORIG" ] || [ "$ORIG" = "none" ]; then
  CUR_SYS=$(getprop sys.usb.config 2>/dev/null | tr -d '\r\n')
  [ -n "$CUR_SYS" ] && [ "$CUR_SYS" != "none" ] && ORIG="$CUR_SYS"
fi
[ -n "$ORIG" ] && [ "$ORIG" != "none" ] || ORIG="adb"

UDC_NAME="$ORIG_UDC"
[ -n "$UDC_NAME" ] || UDC_NAME=$(getprop sys.usb.controller 2>/dev/null | tr -d '\r\n')
[ -n "$UDC_NAME" ] || UDC_NAME=$(ls /sys/class/udc 2>/dev/null | head -n 1 | tr -d '\r\n')

if [ -d "$G" ]; then
  echo "" > "$G/functions/mass_storage.mh0/lun.0/file" 2>/dev/null || true
  echo "" > "$G/UDC" 2>/dev/null || true
  rm -f "$G/configs/b.1/hid.mh_kbd" "$G/configs/b.1/hid.mh_mouse" "$G/configs/b.1/mass_storage.mh0" "$G/configs/b.1/ffs.adb" 2>/dev/null || true
  rmdir "$G/functions/hid.mh_kbd" "$G/functions/hid.mh_mouse" "$G/functions/mass_storage.mh0" 2>/dev/null || true
fi

# Layer 1: Force sys.usb.config state transition through 'none' so init re-runs triggers
if [ "$(getprop sys.usb.config 2>/dev/null | tr -d '\r\n')" = "none" ]; then
  stop adbd 2>/dev/null || true
  setprop sys.usb.ffs.ready 0 2>/dev/null || true
fi
setprop sys.usb.config none 2>/dev/null || true
i=0
while [ "$i" -lt 15 ]; do
  ST_NOW=$(getprop sys.usb.state 2>/dev/null | tr -d '\r\n')
  FFS_NOW=$(getprop sys.usb.ffs.ready 2>/dev/null | tr -d '\r\n')
  if [ "$ST_NOW" = "none" ] || [ -z "$ST_NOW" ]; then
    if [ "$FFS_NOW" = "0" ] || [ -z "$FFS_NOW" ]; then
      break
    fi
  fi
  sleep 0.1
  i=$((i + 1))
done

if [ -n "$ORIG" ] && [ "$ORIG" != "none" ]; then
  setprop sys.usb.config "$ORIG" 2>/dev/null || true
  i=0
  while [ "$i" -lt 25 ]; do
    NOW_UDC=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
    NOW_STATE=$(getprop sys.usb.state 2>/dev/null | tr -d '\r\n')
    if [ -n "$NOW_UDC" ] && [ "$NOW_STATE" = "$ORIG" ]; then
      break
    fi
    sleep 0.1
    i=$((i + 1))
  done
fi

# Layer 2: svc usb / Gadget HAL fallback if UDC still unbound
NOW_UDC=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
if [ -z "$NOW_UDC" ] && [ "$ORIG" != "none" ]; then
  svc usb resetUsbGadget 2>/dev/null || true
  if [ -n "$ORIG_SVC" ]; then
    svc usb setFunctions "$ORIG_SVC" 2>/dev/null || true
  else
    case "$ORIG" in
      *mtp*) svc usb setFunctions mtp 2>/dev/null || true ;;
      *ptp*) svc usb setFunctions ptp 2>/dev/null || true ;;
      *rndis*) svc usb setFunctions rndis 2>/dev/null || true ;;
      *ncm*) svc usb setFunctions ncm 2>/dev/null || true ;;
    esac
  fi
  i=0
  while [ "$i" -lt 15 ]; do
    NOW_UDC=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
    [ -n "$NOW_UDC" ] && break
    sleep 0.1
    i=$((i + 1))
  done
fi

# Layer 3: Direct ConfigFS emergency re-bind fallback
NOW_UDC=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
if [ -z "$NOW_UDC" ] && [ -d "$G" ] && [ -n "$UDC_NAME" ]; then
  if [ -f {state_file} ]; then
    grep '^orig_link=' {state_file} 2>/dev/null | while IFS='=' read -r _ lname ltarget; do
      if [ -n "$lname" ] && [ -n "$ltarget" ] && [ -d "$G/functions/$ltarget" ]; then
        ln -sf "$G/functions/$ltarget" "$G/configs/b.1/$lname" 2>/dev/null || true
      fi
    done
  fi
  HAS_LINK=0
  for lk in "$G"/configs/b.1/*; do
    [ -L "$lk" ] && HAS_LINK=1 && break
  done
  if [ "$HAS_LINK" -eq 0 ]; then
    case "$ORIG" in
      *adb*)
        [ -d "$G/functions/ffs.adb" ] && ln -sf "$G/functions/ffs.adb" "$G/configs/b.1/f1" 2>/dev/null || true
        ;;
    esac
  fi
  case "$ORIG" in
    *adb*)
      start adbd 2>/dev/null || true
      i=0
      while [ "$i" -lt 15 ]; do
        [ "$(getprop sys.usb.ffs.ready 2>/dev/null | tr -d '\r\n')" = "1" ] && break
        sleep 0.1
        i=$((i + 1))
      done
      ;;
  esac
  echo "$UDC_NAME" > "$G/UDC" 2>/dev/null || true
  sleep 0.4
fi

FINAL_UDC=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
PROBE_UDC="$FINAL_UDC"
[ -n "$PROBE_UDC" ] || PROBE_UDC="$UDC_NAME"
UDC_STATE=""
if [ -n "$PROBE_UDC" ] && [ -r "/sys/class/udc/$PROBE_UDC/state" ]; then
  i=0
  while [ "$i" -lt 10 ]; do
    UDC_STATE=$(cat "/sys/class/udc/$PROBE_UDC/state" 2>/dev/null | tr -d '\r\n')
    [ "$UDC_STATE" = "configured" ] && break
    sleep 0.1
    i=$((i + 1))
  done
fi
FINAL_LINKED=$(ls "$G/configs/b.1" 2>/dev/null | tr '\n' ' ')
HID_LEFT=$(ls /dev/hidg* 2>/dev/null | tr '\n' ' ')
FINAL_STATE=$(getprop sys.usb.state 2>/dev/null | tr -d '\r\n')

if [ -z "$HID_LEFT" ] && {{ [ -n "$FINAL_UDC" ] || [ "$ORIG" = "none" ]; }}; then
  rm -f {state_file} 2>/dev/null || true
  echo "verified=true"
  echo "restored_usb_config=$ORIG"
  echo "udc=$FINAL_UDC"
  echo "udc_state=${{UDC_STATE:-unknown}}"
  echo "linked=$FINAL_LINKED"
  echo "current_state=$FINAL_STATE"
  echo "hid_remaining=none"
else
  echo "verified=false" >&2
  echo "restored_usb_config=$ORIG" >&2
  echo "udc=$FINAL_UDC" >&2
  echo "udc_state=${{UDC_STATE:-unknown}}" >&2
  echo "linked=$FINAL_LINKED" >&2
  echo "current_state=$FINAL_STATE" >&2
  echo "hid_remaining=${{HID_LEFT:-none}}" >&2
  echo "ERROR: USB restore verification failed (UDC empty or HID device still present)" >&2
  exit 7
fi
"#,
        state_file = shell_single_quote(STATE_BACKUP_FILE)
    )
}

pub fn build_gadget_profile_script(
    profile: &str,
    keep_adb: bool,
    mouse_mode: &str,
    iso_path: Option<&str>,
    cdrom: bool,
    read_only: bool,
) -> Result<String> {
    let prof = profile.trim().to_ascii_lowercase();
    if !matches!(prof.as_str(), "hid" | "hid_storage" | "storage" | "restore") {
        return Err(anyhow!(
            "unsupported USB gadget profile '{}' (expected hid, hid_storage, storage, or restore)",
            profile
        ));
    }

    let clean_iso = match iso_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => Some(sanitize_iso_path(p)?),
        None => None,
    };

    if prof == "restore" {
        return Ok(build_restore_gadget_script());
    }

    let want_hid = prof == "hid" || prof == "hid_storage";
    let want_storage = prof == "storage" || prof == "hid_storage";
    let is_abs = mouse_mode.trim().eq_ignore_ascii_case("abs")
        || mouse_mode.trim().eq_ignore_ascii_case("absolute");
    let mouse_desc = if is_abs {
        MOUSE_ABS_REPORT_DESC
    } else {
        MOUSE_REL_REPORT_DESC
    };
    let mouse_proto = if is_abs { "0" } else { "2" };
    let mouse_sub = if is_abs { "0" } else { "1" };
    let mouse_len = if is_abs { "6" } else { "4" };

    let restore_fallback = build_restore_gadget_script();

    let mut script = format!(
        r#"G="/config/usb_gadget/g1"
[ -d "$G" ] || {{ echo "ERROR: /config/usb_gadget/g1 not found on this device" >&2; exit 2; }}
UDC_NAME=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
[ -n "$UDC_NAME" ] || UDC_NAME=$(getprop sys.usb.controller 2>/dev/null | tr -d '\r\n')
[ -n "$UDC_NAME" ] || UDC_NAME=$(ls /sys/class/udc 2>/dev/null | head -n 1 | tr -d '\r\n')
[ -n "$UDC_NAME" ] || {{ echo "ERROR: no UDC controller found in /sys/class/udc" >&2; exit 3; }}

if [ ! -f {state_file} ]; then
  SAVE_CFG=$(getprop sys.usb.config 2>/dev/null | tr -d '\r\n')
  PERSIST_CFG=$(getprop persist.sys.usb.config 2>/dev/null | tr -d '\r\n')
  [ -n "$SAVE_CFG" ] && [ "$SAVE_CFG" != "none" ] || SAVE_CFG="$PERSIST_CFG"
  SVC_FUNCS=$(svc usb getFunctions 2>/dev/null | tr -d '\r\n')
  {{
    printf "orig_config=%s\n" "$SAVE_CFG"
    printf "orig_persist=%s\n" "$PERSIST_CFG"
    printf "orig_udc=%s\n" "$UDC_NAME"
    printf "orig_svc_funcs=%s\n" "$SVC_FUNCS"
    for link in "$G"/configs/b.1/*; do
      [ -L "$link" ] || continue
      bname=$(basename "$link")
      case "$bname" in
        hid.mh_*|mass_storage.mh0) continue ;;
      esac
      tgt=$(readlink "$link" 2>/dev/null)
      tgt_base=$(basename "$tgt" 2>/dev/null)
      [ -n "$tgt_base" ] && printf "orig_link=%s=%s\n" "$bname" "$tgt_base"
    done
  }} > {state_file}
  chmod 0644 {state_file} 2>/dev/null || true
fi

# Move init USB state machine to 'none' before editing ConfigFS so init does not race to rebind UDC
setprop sys.usb.config none 2>/dev/null || true
i=0
while [ "$i" -lt 20 ]; do
  ST_NOW=$(getprop sys.usb.state 2>/dev/null | tr -d '\r\n')
  FFS_NOW=$(getprop sys.usb.ffs.ready 2>/dev/null | tr -d '\r\n')
  UDC_NOW=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
  if [ -z "$UDC_NOW" ] && {{ [ "$ST_NOW" = "none" ] || [ -z "$ST_NOW" ]; }}; then
    if [ "$FFS_NOW" = "0" ] || [ -z "$FFS_NOW" ]; then
      break
    fi
  fi
  sleep 0.1
  i=$((i + 1))
done

echo "" > "$G/UDC" 2>/dev/null || true
for link in "$G"/configs/b.1/*; do
  [ -L "$link" ] || continue
  rm -f "$link" 2>/dev/null || true
done
rmdir "$G/functions/hid.mh_kbd" "$G/functions/hid.mh_mouse" "$G/functions/mass_storage.mh0" 2>/dev/null || true
"#,
        state_file = shell_single_quote(STATE_BACKUP_FILE)
    );

    if want_hid {
        let kbd_oct = bytes_to_printf_octal(KEYBOARD_REPORT_DESC);
        let mouse_oct = bytes_to_printf_octal(mouse_desc);
        let _ = writeln!(
            script,
            r#"mkdir -p "$G/functions/hid.mh_kbd" 2>/dev/null || {{
  echo "ERROR: kernel missing CONFIG_USB_CONFIGFS_F_HID (cannot create hid.mh_kbd); restoring USB config" >&2
  {restore_fallback}
  exit 4
}}
echo 1 > "$G/functions/hid.mh_kbd/protocol"
echo 1 > "$G/functions/hid.mh_kbd/subclass"
echo 8 > "$G/functions/hid.mh_kbd/report_length"
echo 1 > "$G/functions/hid.mh_kbd/no_out_endpoint" 2>/dev/null || true
printf '{kbd_oct}' > "$G/functions/hid.mh_kbd/report_desc"

mkdir -p "$G/functions/hid.mh_mouse" 2>/dev/null || true
if [ -d "$G/functions/hid.mh_mouse" ]; then
  echo {mouse_proto} > "$G/functions/hid.mh_mouse/protocol"
  echo {mouse_sub} > "$G/functions/hid.mh_mouse/subclass"
  echo {mouse_len} > "$G/functions/hid.mh_mouse/report_length"
  echo 1 > "$G/functions/hid.mh_mouse/no_out_endpoint" 2>/dev/null || true
  printf '{mouse_oct}' > "$G/functions/hid.mh_mouse/report_desc"
fi
"#,
            restore_fallback = restore_fallback,
            kbd_oct = kbd_oct,
            mouse_proto = mouse_proto,
            mouse_sub = mouse_sub,
            mouse_len = mouse_len,
            mouse_oct = mouse_oct
        );
    }

    if want_storage {
        let iso_quoted = clean_iso
            .as_deref()
            .map(shell_single_quote)
            .unwrap_or_else(|| "''".to_string());
        let _ = writeln!(
            script,
            r#"mkdir -p "$G/functions/mass_storage.mh0/lun.0" 2>/dev/null || {{
  echo "ERROR: kernel missing CONFIG_USB_F_MASS_STORAGE; restoring USB config" >&2
  {restore_fallback}
  exit 5
}}
echo 1 > "$G/functions/mass_storage.mh0/lun.0/removable" 2>/dev/null || true
echo {cdrom} > "$G/functions/mass_storage.mh0/lun.0/cdrom" 2>/dev/null || true
echo {ro} > "$G/functions/mass_storage.mh0/lun.0/ro" 2>/dev/null || true
ISO_FILE={iso_quoted}
if [ -n "$ISO_FILE" ]; then
  [ -f "$ISO_FILE" ] || {{ echo "ERROR: ISO/image not found at $ISO_FILE" >&2; exit 6; }}
  echo "$ISO_FILE" > "$G/functions/mass_storage.mh0/lun.0/file"
fi
"#,
            restore_fallback = restore_fallback,
            cdrom = if cdrom { 1 } else { 0 },
            ro = if read_only || cdrom { 1 } else { 0 },
            iso_quoted = iso_quoted
        );
    }

    if keep_adb {
        script.push_str(
            r#"if [ -d "$G/functions/ffs.adb" ]; then
  if [ "$(getprop sys.usb.ffs.ready 2>/dev/null | tr -d '\r\n')" != "1" ]; then
    start adbd 2>/dev/null || true
    i=0
    while [ "$i" -lt 15 ]; do
      [ "$(getprop sys.usb.ffs.ready 2>/dev/null | tr -d '\r\n')" = "1" ] && break
      sleep 0.1
      i=$((i + 1))
    done
  fi
  if [ "$(getprop sys.usb.ffs.ready 2>/dev/null | tr -d '\r\n')" = "1" ]; then
    rm -f "$G/configs/b.1/f1" 2>/dev/null || true
    ln -s "$G/functions/ffs.adb" "$G/configs/b.1/f1" 2>/dev/null || true
  fi
fi
"#,
        );
    }
    if want_hid {
        let _ = writeln!(
            script,
            r#"rm -f "$G/configs/b.1/hid.mh_kbd" "$G/configs/b.1/hid.mh_mouse" 2>/dev/null || true
ln -s "$G/functions/hid.mh_kbd" "$G/configs/b.1/hid.mh_kbd" || {{
  echo "ERROR: failed linking hid.mh_kbd into configs/b.1; restoring USB config" >&2
  {restore_fallback}
  exit 9
}}
if [ -d "$G/functions/hid.mh_mouse" ]; then
  ln -s "$G/functions/hid.mh_mouse" "$G/configs/b.1/hid.mh_mouse" 2>/dev/null || true
fi"#,
            restore_fallback = restore_fallback
        );
    }
    if want_storage {
        let _ = writeln!(
            script,
            r#"rm -f "$G/configs/b.1/mass_storage.mh0" 2>/dev/null || true
ln -s "$G/functions/mass_storage.mh0" "$G/configs/b.1/mass_storage.mh0" || {{
  echo "ERROR: failed linking mass_storage.mh0 into configs/b.1; restoring USB config" >&2
  {restore_fallback}
  exit 9
}}"#,
            restore_fallback = restore_fallback
        );
    }

    let hid_check = if want_hid {
        "[ -n \"$NOW_UDC\" ] && [ -e /dev/hidg0 ] && break"
    } else {
        "[ -n \"$NOW_UDC\" ] && break"
    };
    let hid_require = if want_hid {
        format!(
            r#"if [ ! -e /dev/hidg0 ]; then
  echo "ERROR: /dev/hidg0 did not appear after binding UDC=$FINAL_UDC (linked=$(ls "$G/configs/b.1" 2>/dev/null | tr '\n' ' ')); restoring USB config" >&2
  {restore_fallback}
  exit 9
fi
"#,
            restore_fallback = restore_fallback
        )
    } else {
        String::new()
    };
    script.push_str(&format!(
        r#"echo "$UDC_NAME" > "$G/UDC" || {{
  echo "ERROR: failed writing $UDC_NAME to $G/UDC; restoring USB config" >&2
  {restore_fallback}
  exit 8
}}
i=0
while [ "$i" -lt 15 ]; do
  NOW_UDC=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
  {hid_check}
  sleep 0.1
  i=$((i + 1))
done
chmod 0666 /dev/hidg* 2>/dev/null || true
FINAL_UDC=$(cat "$G/UDC" 2>/dev/null | tr -d '\r\n')
if [ -z "$FINAL_UDC" ]; then
  echo "ERROR: failed to bind UDC $UDC_NAME after applying profile; restoring USB config" >&2
  {restore_fallback}
  exit 8
fi
{hid_require}UDC_ST=""
if [ -r "/sys/class/udc/$FINAL_UDC/state" ]; then
  i=0
  while [ "$i" -lt 10 ]; do
    UDC_ST=$(cat "/sys/class/udc/$FINAL_UDC/state" 2>/dev/null | tr -d '\r\n')
    [ "$UDC_ST" = "configured" ] && break
    sleep 0.1
    i=$((i + 1))
  done
fi
echo "profile_applied=true"
echo "udc=$FINAL_UDC"
echo "udc_state=${{UDC_ST:-unknown}}"
echo "linked=$(ls "$G/configs/b.1" 2>/dev/null | tr '\n' ' ')"
echo "hid_devices=$(ls /dev/hidg* 2>/dev/null | tr '\n' ' ')"
"#,
        restore_fallback = restore_fallback,
        hid_check = hid_check,
        hid_require = hid_require
    ));

    Ok(script)
}

pub fn build_iso_control_script(
    operation: &str,
    path: Option<&str>,
    cdrom: bool,
    read_only: bool,
    size_mb: Option<u32>,
) -> Result<String> {
    let op = operation.trim().to_ascii_lowercase();
    match op.as_str() {
        "list" => Ok(format!(
            r#"ISO_DIR={iso_dir}
mkdir -p "$ISO_DIR" 2>/dev/null || true
echo "iso_dir=$ISO_DIR"
ls -lh "$ISO_DIR" 2>/dev/null || echo "(empty)"
for lun in /config/usb_gadget/*/functions/mass_storage*/lun.0; do
  if [ -d "$lun" ]; then
    echo "active_lun=$lun file=$(cat "$lun/file" 2>/dev/null) cdrom=$(cat "$lun/cdrom" 2>/dev/null) ro=$(cat "$lun/ro" 2>/dev/null)"
  fi
done
"#,
            iso_dir = shell_single_quote(DEFAULT_ISO_DIR)
        )),
        "mount" => {
            let p = path
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("iso mount requires 'path'"))?;
            let clean = sanitize_iso_path(p)?;
            Ok(format!(
                r#"ISO={iso}
[ -f "$ISO" ] || {{ echo "ERROR: image not found: $ISO" >&2; exit 2; }}
LUN=""
for cand in /config/usb_gadget/g1/functions/mass_storage.mh0/lun.0 /config/usb_gadget/*/functions/mass_storage*/lun.0; do
  [ -d "$cand" ] && LUN="$cand" && break
done
if [ -z "$LUN" ]; then
  echo "ERROR: mass_storage LUN not active; call kvm_usb_gadget(profile='hid_storage' or 'storage') first" >&2
  exit 3
fi
echo "" > "$LUN/file" 2>/dev/null || true
echo {cdrom} > "$LUN/cdrom" 2>/dev/null || true
echo {ro} > "$LUN/ro" 2>/dev/null || true
echo "$ISO" > "$LUN/file"
echo "mounted=$ISO lun=$LUN cdrom={cdrom} ro={ro}"
"#,
                iso = shell_single_quote(&clean),
                cdrom = if cdrom { 1 } else { 0 },
                ro = if read_only || cdrom { 1 } else { 0 },
            ))
        }
        "eject" => Ok(r#"COUNT=0
for lun in /config/usb_gadget/*/functions/mass_storage*/lun.0; do
  if [ -d "$lun" ]; then
    echo "" > "$lun/file" 2>/dev/null || true
    COUNT=$((COUNT + 1))
  fi
done
echo "ejected_luns=$COUNT"
"#
        .to_string()),
        "create_img" => {
            let mb = size_mb.unwrap_or(256).clamp(16, 4096);
            let target = match path.map(str::trim).filter(|s| !s.is_empty()) {
                Some(p) => sanitize_iso_path(p)?,
                None => format!("{}/transfer_{}mb.img", DEFAULT_ISO_DIR, mb),
            };
            Ok(format!(
                r#"IMG={img}
mkdir -p "$(dirname "$IMG")"
truncate -s {mb}M "$IMG" 2>/dev/null || dd if=/dev/zero of="$IMG" bs=1048576 count=0 seek={mb} 2>/dev/null
FMT="raw_sparse"
if command -v mkfs.vfat >/dev/null 2>&1; then
  mkfs.vfat -n MINHARNESS "$IMG" >/dev/null 2>&1 && FMT="vfat"
elif command -v newfs_msdos >/dev/null 2>&1; then
  newfs_msdos -F 32 -L MINHARNESS "$IMG" >/dev/null 2>&1 && FMT="fat32"
fi
ls -lh "$IMG"
echo "created_img=$IMG size_mb={mb} format=$FMT"
"#,
                img = shell_single_quote(&target),
                mb = mb
            ))
        }
        other => Err(anyhow!(
            "unsupported iso operation '{}' (expected list, mount, eject, or create_img)",
            other
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_hid_descriptors_and_key_encodings() {
        assert_eq!(KEYBOARD_REPORT_DESC.len(), 63);
        assert_eq!(MOUSE_REL_REPORT_DESC.len(), 52);
        assert_eq!(MOUSE_ABS_REPORT_DESC.len(), 63);

        assert_eq!(encode_ascii_char('a'), Some((0, 0x04)));
        assert_eq!(encode_ascii_char('A'), Some((MOD_LSHIFT, 0x04)));
        assert_eq!(encode_ascii_char('\n'), Some((0, 0x28)));
        assert_eq!(encode_ascii_char('?'), Some((MOD_LSHIFT, 0x38)));

        let (m, keys) = parse_key_combo("CTRL+ALT+DEL").unwrap();
        assert_eq!(m, MOD_LCTRL | MOD_LALT);
        assert_eq!(keys, vec![0x4C]);
        assert_eq!(
            encode_keyboard_report(m, &keys),
            [0x05, 0x00, 0x4C, 0x00, 0x00, 0x00, 0x00, 0x00]
        );

        let (m2, keys2) = parse_key_combo("F12").unwrap();
        assert_eq!(m2, 0);
        assert_eq!(keys2, vec![0x45]);

        let (m3, keys3) = parse_key_combo("CMD+-").unwrap();
        assert_eq!(m3, MOD_LGUI);
        assert_eq!(keys3, vec![0x2D]);

        let (m4, keys4) = parse_key_combo("CTRL+CMD+Q").unwrap();
        assert_eq!(m4, MOD_LCTRL | MOD_LGUI);
        assert_eq!(keys4, vec![0x14]);

        let (m5, keys5) = parse_key_combo("-").unwrap();
        assert_eq!(m5, 0);
        assert_eq!(keys5, vec![0x2D]);

        let abs = encode_mouse_abs_report(1, 500, 1000, -1);
        assert_eq!(abs[0], 1);
        let x = u16::from_le_bytes([abs[1], abs[2]]);
        let y = u16::from_le_bytes([abs[3], abs[4]]);
        assert!((16380..=16385).contains(&x));
        assert_eq!(y, 32767);
        assert_eq!(abs[5], 0xFF);
    }

    #[test]
    fn validates_iso_paths_and_builds_gadget_scripts() {
        assert!(sanitize_iso_path("/sdcard/Download/MinHarness/isos/ubuntu.iso").is_ok());
        assert!(sanitize_iso_path("/etc/passwd").is_err());
        assert!(sanitize_iso_path("/sdcard/../secret.iso").is_err());
        assert!(sanitize_iso_path("/sdcard/Download/not_an_iso.txt").is_err());

        let probe = build_kvm_probe_script();
        assert!(probe.contains("CONFIG_USB_F_MASS_STORAGE="));
        assert!(probe.contains("udc_state="));
        assert!(probe.contains("backup_exists="));

        let script = build_gadget_profile_script(
            "hid_storage",
            true,
            "rel",
            Some("/sdcard/Download/MinHarness/isos/ubuntu.iso"),
            true,
            true,
        )
        .unwrap();
        assert!(script.contains("hid.mh_kbd"));
        assert!(script.contains("no_out_endpoint"));
        assert!(script.contains("mass_storage.mh0"));
        assert!(script.contains("setprop sys.usb.config none"));
        assert!(script.contains("ln -s \"$G/functions/ffs.adb\" \"$G/configs/b.1/f1\""));
        assert!(script.contains("[ ! -e /dev/hidg0 ]"));
        assert!(script.contains("ubuntu.iso"));
        assert!(!script.contains("ln -s \"$G/functions/ffs.adb\" \"$G/configs/b.1/ffs.adb\""));
        assert!(!script.contains("ln -sf \"$G/functions/ffs.adb\" \"$G/configs/b.1/ffs.adb\""));

        let restore = build_gadget_profile_script("restore", true, "rel", None, true, true).unwrap();
        assert!(restore.contains("setprop sys.usb.config none"));
        assert!(restore.contains("rmdir"));
        assert!(restore.contains("svc usb"));
        assert!(restore.contains("verified=true"));
        assert!(restore.contains("configs/b.1/ffs.adb"));
    }
}
