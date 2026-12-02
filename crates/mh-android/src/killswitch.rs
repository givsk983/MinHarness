use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// Singleton daemon-level hardware kill switch hub.
/// Opens ONLY `/dev/input/event*` devices that actually advertise `KEY_VOLUMEDOWN` via `EVIOCGBIT`
/// using non-blocking `AsyncFd`, eliminating blocking thread leaks, FD leaks, and sensor wakeups.
pub struct KillSwitchHub {
    active_target: Arc<Mutex<Option<CancellationToken>>>,
    enabled: Arc<std::sync::atomic::AtomicBool>,
    shutdown: CancellationToken,
}

impl KillSwitchHub {
    pub fn start(initially_enabled: bool) -> Arc<Self> {
        let hub = Arc::new(Self {
            active_target: Arc::new(Mutex::new(None)),
            enabled: Arc::new(std::sync::atomic::AtomicBool::new(initially_enabled)),
            shutdown: CancellationToken::new(),
        });
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            spawn_evdev_listener(
                hub.active_target.clone(),
                hub.enabled.clone(),
                hub.shutdown.clone(),
            );
        }
        hub
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    pub async fn bind_task(&self, token: CancellationToken) {
        *self.active_target.lock().await = Some(token);
    }

    pub async fn clear_task(&self) {
        *self.active_target.lock().await = None;
    }
}

impl Drop for KillSwitchHub {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

/// Convenience one-shot kill switch for CLI `run` subcommand.
pub fn spawn_volume_killswitch(token: CancellationToken) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let target = Arc::new(Mutex::new(Some(token.clone())));
        let enabled = Arc::new(std::sync::atomic::AtomicBool::new(true));
        spawn_evdev_listener(target, enabled, token);
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = token;
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn spawn_evdev_listener(
    active_target: Arc<Mutex<Option<CancellationToken>>>,
    enabled: Arc<std::sync::atomic::AtomicBool>,
    shutdown: CancellationToken,
) {
    use std::collections::VecDeque;
    use std::ffi::CString;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    use tokio::io::unix::AsyncFd;
    use tracing::{debug, info, warn};

    const EV_KEY: u16 = 1;
    const KEY_VOLUMEDOWN: u16 = 114;
    const PRESS_WINDOW: Duration = Duration::from_millis(1500);
    const TRIGGER_COUNT: usize = 3;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RawInputEvent {
        time: libc::timeval,
        ev_type: u16,
        code: u16,
        value: i32,
    }

    // Linux EVIOCGBIT(ev, len) = _IOC(_IOC_READ=2, 'E'=0x45, 0x20 + ev, len)
    const fn eviocgbit(ev: u32, len: u32) -> u32 {
        (2u32 << 30) | (len << 16) | ((b'E' as u32) << 8) | (0x20 + ev)
    }

    fn device_supports_volumedown(fd: libc::c_int) -> bool {
        // 1. Check EV_KEY bit in EV bitmap (ev=0)
        let mut ev_bits = [0u8; 4];
        let req_ev = eviocgbit(0, ev_bits.len() as u32) as libc::Ioctl;
        let rc_ev = unsafe { libc::ioctl(fd, req_ev, ev_bits.as_mut_ptr()) };
        if rc_ev < 0 {
            return false;
        }
        if (ev_bits[(EV_KEY / 8) as usize] & (1 << (EV_KEY % 8))) == 0 {
            return false;
        }

        // 2. Check KEY_VOLUMEDOWN (114) bit in EV_KEY bitmap (ev=1)
        let mut key_bits = [0u8; 96]; // covers up to keycode 767
        let req_key = eviocgbit(EV_KEY as u32, key_bits.len() as u32) as libc::Ioctl;
        let rc_key = unsafe { libc::ioctl(fd, req_key, key_bits.as_mut_ptr()) };
        if rc_key < 0 {
            return false;
        }
        let byte_idx = (KEY_VOLUMEDOWN / 8) as usize;
        let bit_mask = 1u8 << (KEY_VOLUMEDOWN % 8);
        byte_idx < key_bits.len() && (key_bits[byte_idx] & bit_mask) != 0
    }

    fn open_volumedown_devices() -> Vec<(String, OwnedFd)> {
        let mut matched = Vec::new();
        let Ok(entries) = std::fs::read_dir("/dev/input") else {
            return matched;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if !name_str.starts_with("event") {
                continue;
            }
            let path = format!("/dev/input/{}", name_str);
            let Ok(cpath) = CString::new(path.clone()) else {
                continue;
            };
            let raw_fd = unsafe {
                libc::open(
                    cpath.as_ptr(),
                    libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if raw_fd < 0 {
                continue;
            }
            let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
            if device_supports_volumedown(raw_fd) {
                matched.push((path, owned));
            }
        }
        matched
    }

    tokio::spawn(async move {
        let devices = open_volumedown_devices();
        if devices.is_empty() {
            debug!("no /dev/input/event* devices advertising KEY_VOLUMEDOWN accessible");
            return;
        }
        info!(
            count = devices.len(),
            devices = ?devices.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
            "volume-down x3 hardware kill switch active (filtered AsyncFd)"
        );

        let ev_size = std::mem::size_of::<RawInputEvent>();
        for (path, fd) in devices {
            // SAFETY: `fd` is an exclusively owned non-blocking `OwnedFd` valid for `AsyncFd`'s lifetime.
            let Ok(async_fd) = (unsafe { AsyncFd::register(fd) }) else {
                continue;
            };
            let target_ref = active_target.clone();
            let enabled_ref = enabled.clone();
            let stop_tok = shutdown.clone();

            tokio::spawn(async move {
                let mut recent: VecDeque<Instant> = VecDeque::with_capacity(TRIGGER_COUNT + 1);
                let mut raw_buf = [0u8; 64]; // >= sizeof(RawInputEvent)
                loop {
                    let mut guard = tokio::select! {
                        _ = stop_tok.cancelled() => break,
                        ready = async_fd.readable() => match ready {
                            Ok(g) => g,
                            Err(_) => break,
                        }
                    };

                    // Drain all pending non-blocking events on this fd
                    loop {
                        let fd_raw = std::os::fd::AsRawFd::as_raw_fd(async_fd.get_ref());
                        let n = unsafe {
                            libc::read(
                                fd_raw,
                                raw_buf.as_mut_ptr() as *mut libc::c_void,
                                ev_size,
                            )
                        };
                        if n < 0 {
                            let err = std::io::Error::last_os_error();
                            if err.kind() == std::io::ErrorKind::WouldBlock {
                                guard.clear_ready();
                                break;
                            }
                            debug!(device = %path, error = %err, "evdev read stopped");
                            return;
                        }
                        if (n as usize) < ev_size {
                            guard.clear_ready();
                            break;
                        }
                        let ev: RawInputEvent =
                            unsafe { std::ptr::read_unaligned(raw_buf.as_ptr() as *const RawInputEvent) };
                        if ev.ev_type == EV_KEY && ev.code == KEY_VOLUMEDOWN && ev.value == 1 {
                            if !enabled_ref.load(Ordering::Relaxed) {
                                continue;
                            }
                            let now = Instant::now();
                            while let Some(&front) = recent.front() {
                                if now.duration_since(front) > PRESS_WINDOW {
                                    recent.pop_front();
                                } else {
                                    break;
                                }
                            }
                            recent.push_back(now);
                            if recent.len() >= TRIGGER_COUNT {
                                recent.clear();
                                crate::usb_kvm::emergency_release_all_hid();
                                if let Some(tok) = target_ref.lock().await.as_ref() {
                                    warn!(device = %path, "HARDWARE KILL SWITCH TRIGGERED (3x Volume Down)!");
                                    tok.cancel();
                                }
                            }
                        }
                    }
                }
            });
        }
    });
}
