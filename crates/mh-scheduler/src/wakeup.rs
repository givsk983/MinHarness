use crate::sentinel::SentinelEvent;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

/// Sleep until `duration` elapses, `notify` pokes us (job mutated/ticked), or `cancel` triggers.
/// On Linux/Android uses `timerfd_create(CLOCK_BOOTTIME_ALARM)` (with `CLOCK_BOOTTIME` fallback)
/// to penetrate Deep Doze without busy polling.
pub async fn sleep_until_alarm(
    duration: Duration,
    notify: &Arc<Notify>,
    cancel: &CancellationToken,
) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        if linux_impl::try_timerfd_sleep(duration, notify, cancel).await {
            return;
        }
    }

    tokio::select! {
        _ = tokio::time::sleep(duration) => {}
        _ = notify.notified() => {}
        _ = cancel.cancelled() => {}
    }
}

/// Spawn zero-polling OS-level sentinels:
/// - Linux/Android: `NETLINK_KOBJECT_UEVENT` for instant USB plug/unplug + `/sys/class/power_supply`
///   battery & thermal monitoring on changes.
/// - Non-Linux (e.g. macOS host dev): idle task waiting for cancellation.
pub fn spawn_system_sentinel_watcher(
    tx: mpsc::UnboundedSender<SentinelEvent>,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        return tokio::spawn(async move {
            linux_impl::run_system_sentinels(tx, cancel).await;
        });
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = tx;
        tokio::spawn(async move {
            cancel.cancelled().await;
        })
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux_impl {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use tokio::io::unix::AsyncFd;

    const CLOCK_BOOTTIME: libc::clockid_t = 7;
    const CLOCK_BOOTTIME_ALARM: libc::clockid_t = 9;
    const NETLINK_KOBJECT_UEVENT: libc::c_int = 15;

    #[repr(C)]
    struct SockAddrNl {
        nl_family: libc::sa_family_t,
        nl_pad: u16,
        nl_pid: u32,
        nl_groups: u32,
    }

    fn create_boottime_timerfd() -> Option<OwnedFd> {
        for clk in [CLOCK_BOOTTIME_ALARM, CLOCK_BOOTTIME] {
            let fd = unsafe { libc::timerfd_create(clk, libc::TFD_NONBLOCK | libc::TFD_CLOEXEC) };
            if fd >= 0 {
                return Some(unsafe { OwnedFd::from_raw_fd(fd) });
            }
        }
        None
    }

    pub async fn try_timerfd_sleep(
        duration: Duration,
        notify: &Arc<Notify>,
        cancel: &CancellationToken,
    ) -> bool {
        let Some(fd) = create_boottime_timerfd() else {
            return false;
        };
        let secs = duration.as_secs().max(if duration.is_zero() { 0 } else { 1 }) as libc::time_t;
        let nsec = if secs == 0 {
            duration.subsec_nanos().max(1_000_000) as libc::c_long
        } else {
            duration.subsec_nanos() as libc::c_long
        };
        let spec = libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: libc::timespec {
                tv_sec: secs,
                tv_nsec: nsec,
            },
        };
        let rc = unsafe { libc::timerfd_settime(fd.as_raw_fd(), 0, &spec, std::ptr::null_mut()) };
        if rc != 0 {
            return false;
        }

        // Safety: `fd` is an OwnedFd whose descriptor stays exclusively owned by `afd`.
        let Ok(afd) = (unsafe { AsyncFd::register(fd) }) else {
            return false;
        };

        loop {
            tokio::select! {
                _ = cancel.cancelled() => return true,
                _ = notify.notified() => return true,
                ready = afd.readable() => {
                    match ready {
                        Ok(mut guard) => {
                            let mut expirations: u64 = 0;
                            let n = unsafe {
                                libc::read(
                                    guard.get_inner().as_raw_fd(),
                                    &mut expirations as *mut u64 as *mut libc::c_void,
                                    std::mem::size_of::<u64>(),
                                )
                            };
                            if n > 0 {
                                return true;
                            }
                            let err = std::io::Error::last_os_error();
                            if err.kind() == std::io::ErrorKind::WouldBlock {
                                guard.clear_ready();
                            } else {
                                return false;
                            }
                        }
                        Err(_) => return false,
                    }
                }
            }
        }
    }

    pub async fn run_system_sentinels(
        tx: mpsc::UnboundedSender<SentinelEvent>,
        cancel: CancellationToken,
    ) {
        let nl_fd = open_uevent_netlink();
        // Safety: `nl_fd` is an OwnedFd whose descriptor stays exclusively owned by `afd`.
        let afd = nl_fd.and_then(|fd| unsafe { AsyncFd::register(fd) }.ok());
        let mut last_battery_sig: Option<(u8, bool, i32)> = None;
        let mut bat_interval = tokio::time::interval(Duration::from_secs(60));
        bat_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            if let Some(ref uevent_fd) = afd {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = bat_interval.tick() => {
                        maybe_emit_battery(&tx, &mut last_battery_sig);
                    }
                    ready = uevent_fd.readable() => {
                        if let Ok(mut guard) = ready {
                            let mut buf = [0u8; 4096];
                            loop {
                                let n = unsafe {
                                    libc::recv(
                                        guard.get_inner().as_raw_fd(),
                                        buf.as_mut_ptr() as *mut libc::c_void,
                                        buf.len(),
                                        libc::MSG_DONTWAIT,
                                    )
                                };
                                if n > 0 {
                                    handle_uevent_packet(&buf[..n as usize], &tx, &mut last_battery_sig);
                                } else {
                                    guard.clear_ready();
                                    break;
                                }
                            }
                        } else {
                            break;
                        }
                    }
                }
            } else {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = bat_interval.tick() => {
                        maybe_emit_battery(&tx, &mut last_battery_sig);
                    }
                }
            }
        }
    }

    fn open_uevent_netlink() -> Option<OwnedFd> {
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                NETLINK_KOBJECT_UEVENT,
            )
        };
        if fd < 0 {
            return None;
        }
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let addr = SockAddrNl {
            nl_family: libc::AF_NETLINK as libc::sa_family_t,
            nl_pad: 0,
            nl_pid: 0,
            nl_groups: 1, // kobject uevent multicast group
        };
        let rc = unsafe {
            libc::bind(
                owned.as_raw_fd(),
                &addr as *const SockAddrNl as *const libc::sockaddr,
                std::mem::size_of::<SockAddrNl>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            return None;
        }
        Some(owned)
    }

    fn handle_uevent_packet(
        bytes: &[u8],
        tx: &mpsc::UnboundedSender<SentinelEvent>,
        last_bat: &mut Option<(u8, bool, i32)>,
    ) {
        let mut action = None;
        let mut subsystem = None;
        let mut devpath = None;
        let mut vendor_id = None;
        let mut product_id = None;
        let mut product = None;

        for part in bytes.split(|&b| b == 0) {
            let s = String::from_utf8_lossy(part);
            if let Some(v) = s.strip_prefix("ACTION=") {
                action = Some(v.to_string());
            } else if let Some(v) = s.strip_prefix("SUBSYSTEM=") {
                subsystem = Some(v.to_string());
            } else if let Some(v) = s.strip_prefix("DEVPATH=") {
                devpath = Some(v.to_string());
            } else if let Some(v) = s.strip_prefix("PRODUCT=") {
                // PRODUCT=vid/pid/bcdDevice
                let segs: Vec<&str> = v.split('/').collect();
                if segs.len() >= 2 {
                    vendor_id = Some(segs[0].to_string());
                    product_id = Some(segs[1].to_string());
                }
                product = Some(v.to_string());
            }
        }

        match subsystem.as_deref() {
            Some("usb") => {
                if let Some(act) = action.filter(|a| a == "add" || a == "remove") {
                    let _ = tx.send(SentinelEvent::Usb {
                        action: act,
                        vendor_id,
                        product_id,
                        product,
                        devpath,
                    });
                }
            }
            Some("power_supply") => {
                maybe_emit_battery(tx, last_bat);
            }
            _ => {}
        }
    }

    fn maybe_emit_battery(
        tx: &mpsc::UnboundedSender<SentinelEvent>,
        last_sig: &mut Option<(u8, bool, i32)>,
    ) {
        let base = std::path::Path::new("/sys/class/power_supply/battery");
        let Ok(cap_raw) = std::fs::read_to_string(base.join("capacity")) else {
            return;
        };
        let Ok(level) = cap_raw.trim().parse::<u8>() else {
            return;
        };
        let status = std::fs::read_to_string(base.join("status"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let charging = matches!(
            status.to_ascii_lowercase().as_str(),
            "charging" | "full"
        );
        let temp_c = std::fs::read_to_string(base.join("temp"))
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|tenths| tenths as f32 / 10.0);
        let temp_int = temp_c.map(|t| t.round() as i32).unwrap_or(0);
        let sig = (level, charging, temp_int);
        if last_sig.as_ref() != Some(&sig) {
            *last_sig = Some(sig);
            let _ = tx.send(SentinelEvent::Battery {
                level,
                charging,
                status,
                temp_c,
            });
        }
    }
}
