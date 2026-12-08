use crate::mcp_client::{normalize_group_label, normalize_tags};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::fs;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::task::JoinSet;

fn default_true() -> bool {
    true
}

fn default_ssh_port() -> u16 {
    22
}

fn default_ssh_group() -> String {
    "server".to_string()
}

fn default_ssh_timeout() -> u64 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshHostConfig {
    pub id: String,
    pub name: String,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub user: String,
    pub identity_file: String,
    #[serde(default = "default_true")]
    pub verify_host_key: bool,
    #[serde(default)]
    pub known_hosts_file: String,
    #[serde(default = "default_ssh_group")]
    pub group: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_ssh_timeout")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshExecResult {
    pub host_id: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub timed_out: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshProbeReport {
    pub host_id: String,
    pub name: String,
    pub target: String,
    pub group: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub ok: bool,
    pub latency_ms: u64,
    pub remote_banner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Validate and normalize an [`SshHostConfig`] entry. Rejects option injection, invalid ports,
/// inline private keys, and persisted secret/token violations.
pub fn validate_and_normalize_host(cfg: &mut SshHostConfig) -> Result<()> {
    cfg.id = cfg.id.trim().to_string();
    if cfg.id.len() < 2
        || cfg.id.len() > 48
        || !cfg
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(anyhow!(
            "invalid SSH host id '{}' (2..48 chars, [a-zA-Z0-9_-])",
            cfg.id
        ));
    }

    cfg.host = cfg.host.trim().to_string();
    if cfg.host.is_empty()
        || cfg.host.len() > 253
        || cfg.host.starts_with('-')
        || !cfg
            .host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_'))
    {
        return Err(anyhow!(
            "invalid SSH host address '{}' (must be valid hostname/IP without leading '-' or spaces)",
            cfg.host
        ));
    }

    if cfg.port == 0 {
        return Err(anyhow!("invalid SSH port 0 (must be 1..=65535)"));
    }

    cfg.user = cfg.user.trim().to_string();
    if cfg.user.is_empty()
        || cfg.user.len() > 64
        || cfg.user.starts_with('-')
        || !cfg
            .user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(anyhow!(
            "invalid SSH user '{}' (1..64 chars, [a-zA-Z0-9._-], no leading '-')",
            cfg.user
        ));
    }

    cfg.identity_file = cfg.identity_file.trim().to_string();
    if cfg.identity_file.is_empty()
        || cfg.identity_file.starts_with('-')
        || cfg
            .identity_file
            .chars()
            .any(|c| matches!(c, '\r' | '\n' | '\0'))
        || cfg.identity_file.contains("-----BEGIN")
        || cfg
            .identity_file
            .to_ascii_uppercase()
            .contains("PRIVATE KEY")
    {
        return Err(anyhow!(
            "invalid identity_file: must be a filesystem path to a private key (no inline keys or leading '-')"
        ));
    }

    cfg.known_hosts_file = cfg.known_hosts_file.trim().to_string();
    if !cfg.known_hosts_file.is_empty()
        && (cfg.known_hosts_file.starts_with('-')
            || cfg
                .known_hosts_file
                .chars()
                .any(|c| matches!(c, '\r' | '\n' | '\0')))
    {
        return Err(anyhow!(
            "invalid known_hosts_file path (no leading '-' or control characters)"
        ));
    }

    cfg.name = cfg.name.trim().to_string();
    if cfg.name.is_empty() {
        cfg.name = cfg.id.clone();
    }
    cfg.description = cfg.description.trim().to_string();
    if let Some(violation) = mh_policy::audit_persisted_text(&cfg.name)
        .or_else(|| mh_policy::audit_persisted_text(&cfg.description))
    {
        return Err(anyhow!("{}", violation));
    }

    cfg.timeout_secs = cfg.timeout_secs.clamp(3, 300);
    let grp = normalize_group_label(&cfg.group);
    cfg.group = if grp.is_empty() {
        default_ssh_group()
    } else {
        grp
    };
    cfg.tags = normalize_tags(std::mem::take(&mut cfg.tags));
    Ok(())
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home).join(rest);
            }
        }
    }
    PathBuf::from(trimmed)
}

/// Build locked-down `ssh` CLI arguments forcing `BatchMode=yes`, key-only auth, and `--` separator.
pub fn build_ssh_args(
    host: &SshHostConfig,
    command: &str,
    connect_timeout_secs: u64,
) -> Result<Vec<String>> {
    if command.trim().is_empty() || command.contains('\0') {
        return Err(anyhow!("SSH command cannot be empty or contain NUL bytes"));
    }
    let mut norm = host.clone();
    validate_and_normalize_host(&mut norm)?;

    let key_path = expand_tilde_path(&norm.identity_file)
        .to_string_lossy()
        .into_owned();
    let connect_t = connect_timeout_secs.clamp(3, 15);

    let mut args = vec![
        "-T".to_string(),
        "-n".to_string(),
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "PasswordAuthentication=no".to_string(),
        "-o".to_string(),
        "KbdInteractiveAuthentication=no".to_string(),
        "-o".to_string(),
        "IdentitiesOnly=yes".to_string(),
        "-o".to_string(),
        format!("ConnectTimeout={}", connect_t),
        "-o".to_string(),
        "ServerAliveInterval=10".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=3".to_string(),
    ];

    if norm.verify_host_key {
        args.push("-o".to_string());
        args.push("StrictHostKeyChecking=yes".to_string());
        if !norm.known_hosts_file.is_empty() {
            let kh_path = expand_tilde_path(&norm.known_hosts_file)
                .to_string_lossy()
                .into_owned();
            args.push("-o".to_string());
            args.push(format!("UserKnownHostsFile={}", kh_path));
        }
    } else {
        args.push("-o".to_string());
        args.push("StrictHostKeyChecking=no".to_string());
        args.push("-o".to_string());
        args.push("UserKnownHostsFile=/dev/null".to_string());
    }

    args.push("-p".to_string());
    args.push(norm.port.to_string());
    args.push("-i".to_string());
    args.push(key_path);
    args.push("--".to_string());
    args.push(format!("{}@{}", norm.user, norm.host));
    args.push(command.to_string());
    Ok(args)
}

/// Pluggable SSH execution transport for [`SshHostStore`].
#[async_trait]
pub trait SshTransport: Send + Sync {
    async fn exec(
        &self,
        host: &SshHostConfig,
        command: &str,
        timeout: Duration,
    ) -> Result<SshExecResult>;
}

/// Default transport invoking the system OpenSSH `ssh` client with strict non-interactive options.
#[derive(Debug, Clone, Default)]
pub struct SystemSshTransport;

impl SystemSshTransport {
    fn find_ssh_binary() -> String {
        if let Ok(custom) = std::env::var("MINHARNESS_SSH_BIN") {
            let c = custom.trim();
            if !c.is_empty() {
                return c.to_string();
            }
        }
        for candidate in [
            "/data/data/com.termux/files/usr/bin/ssh",
            "/data/adb/ksu/bin/ssh",
            "/system/bin/ssh",
            "/system/xbin/ssh",
            "/usr/bin/ssh",
        ] {
            if Path::new(candidate).exists() {
                return candidate.to_string();
            }
        }
        "ssh".to_string()
    }
}

#[async_trait]
impl SshTransport for SystemSshTransport {
    async fn exec(
        &self,
        host: &SshHostConfig,
        command: &str,
        timeout: Duration,
    ) -> Result<SshExecResult> {
        let key_path = expand_tilde_path(&host.identity_file);
        if !key_path.exists() {
            return Err(anyhow!(
                "SSH private key not found at '{}' for host '{}'",
                key_path.display(),
                host.id
            ));
        }

        let connect_t = timeout.as_secs().clamp(3, 15);
        let args = build_ssh_args(host, command, connect_t)?;
        let ssh_bin = Self::find_ssh_binary();

        let t0 = Instant::now();
        let child = Command::new(&ssh_bin)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("failed to spawn SSH client '{}'", ssh_bin))?;

        match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Ok(Ok(output)) => Ok(SshExecResult {
                host_id: host.id.clone(),
                exit_code: output.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                duration_ms: t0.elapsed().as_millis() as u64,
                timed_out: false,
            }),
            Ok(Err(err)) => Err(anyhow!(
                "SSH process error on host '{}': {}",
                host.id,
                err
            )),
            Err(_) => Ok(SshExecResult {
                host_id: host.id.clone(),
                exit_code: -1,
                stdout: String::new(),
                stderr: format!("SSH command timed out after {}s", timeout.as_secs()),
                duration_ms: t0.elapsed().as_millis() as u64,
                timed_out: true,
            }),
        }
    }
}

/// Persistent controlled SSH Host Registry (`ssh_hosts.json`) with key-only authentication.
#[derive(Clone)]
pub struct SshHostStore {
    file_path: PathBuf,
    lock: Arc<Mutex<()>>,
    transport: Arc<dyn SshTransport>,
}

impl std::fmt::Debug for SshHostStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshHostStore")
            .field("file_path", &self.file_path)
            .finish()
    }
}

impl SshHostStore {
    pub fn new(root_dir: impl AsRef<Path>) -> Self {
        Self::with_transport(root_dir, Arc::new(SystemSshTransport))
    }

    pub fn with_transport(root_dir: impl AsRef<Path>, transport: Arc<dyn SshTransport>) -> Self {
        Self {
            file_path: root_dir.as_ref().join("ssh_hosts.json"),
            lock: Arc::new(Mutex::new(())),
            transport,
        }
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    async fn read_all_locked(&self) -> Result<Vec<SshHostConfig>> {
        if !self.file_path.exists() {
            return Ok(Vec::new());
        }
        let bytes = fs::read(&self.file_path)
            .await
            .with_context(|| format!("failed to read {}", self.file_path.display()))?;
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        let hosts: Vec<SshHostConfig> = serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse {}", self.file_path.display()))?;
        Ok(hosts)
    }

    async fn write_all_locked(&self, hosts: &[SshHostConfig]) -> Result<()> {
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent).await?;
        }
        let tmp_path = self.file_path.with_extension("json.tmp");
        let data = serde_json::to_vec_pretty(hosts)?;
        fs::write(&tmp_path, data).await?;
        fs::rename(&tmp_path, &self.file_path).await?;
        Ok(())
    }

    pub async fn list_hosts(&self) -> Result<Vec<SshHostConfig>> {
        let _guard = self.lock.lock().await;
        let mut hosts = self.read_all_locked().await?;
        hosts.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(hosts)
    }

    pub async fn list_hosts_filtered(
        &self,
        group: Option<&str>,
        tag: Option<&str>,
    ) -> Result<Vec<SshHostConfig>> {
        let hosts = self.list_hosts().await?;
        let grp = group.map(str::trim).filter(|s| !s.is_empty());
        let tg = tag.map(str::trim).filter(|s| !s.is_empty());
        Ok(hosts
            .into_iter()
            .filter(|h| {
                if let Some(g) = grp {
                    let h_grp = if h.group.trim().is_empty() {
                        "server"
                    } else {
                        h.group.trim()
                    };
                    if !h_grp.eq_ignore_ascii_case(g) {
                        return false;
                    }
                }
                if let Some(t) = tg {
                    if !h.tags.iter().any(|ht| ht.eq_ignore_ascii_case(t)) {
                        return false;
                    }
                }
                true
            })
            .collect())
    }

    pub async fn get_host(&self, id: &str) -> Result<SshHostConfig> {
        let needle = id.trim();
        let hosts = self.list_hosts().await?;
        hosts
            .into_iter()
            .find(|h| h.id == needle)
            .ok_or_else(|| anyhow!("SSH host '{}' not found", needle))
    }

    pub async fn upsert_host(&self, mut cfg: SshHostConfig) -> Result<SshHostConfig> {
        validate_and_normalize_host(&mut cfg)?;
        let _guard = self.lock.lock().await;
        let mut hosts = self.read_all_locked().await?;
        if let Some(existing) = hosts.iter_mut().find(|h| h.id == cfg.id) {
            *existing = cfg.clone();
        } else {
            hosts.push(cfg.clone());
        }
        self.write_all_locked(&hosts).await?;
        Ok(cfg)
    }

    pub async fn delete_host(&self, id: &str) -> Result<bool> {
        let needle = id.trim();
        let _guard = self.lock.lock().await;
        let mut hosts = self.read_all_locked().await?;
        let before = hosts.len();
        hosts.retain(|h| h.id != needle);
        if hosts.len() == before {
            return Ok(false);
        }
        self.write_all_locked(&hosts).await?;
        Ok(true)
    }

    pub async fn exec_on_host(
        &self,
        host_id: &str,
        command: &str,
        timeout_secs: Option<u64>,
    ) -> Result<SshExecResult> {
        let host = self.get_host(host_id).await?;
        if !host.enabled {
            return Err(anyhow!("SSH host '{}' is disabled", host.id));
        }
        if command.trim().is_empty() {
            return Err(anyhow!("SSH command cannot be empty"));
        }
        let secs = timeout_secs.unwrap_or(host.timeout_secs).clamp(3, 300);
        self.transport
            .exec(&host, command, Duration::from_secs(secs))
            .await
    }

    pub async fn probe_host(&self, cfg: &SshHostConfig) -> SshProbeReport {
        let t0 = Instant::now();
        let target = format!("{}@{}:{}", cfg.user, cfg.host, cfg.port);
        let group = if cfg.group.trim().is_empty() {
            default_ssh_group()
        } else {
            cfg.group.clone()
        };
        let dur = Duration::from_secs(cfg.timeout_secs.min(12).max(3));

        match self
            .transport
            .exec(cfg, "uname -srm && hostname", dur)
            .await
        {
            Ok(res) => {
                let latency_ms = t0.elapsed().as_millis() as u64;
                if res.timed_out {
                    SshProbeReport {
                        host_id: cfg.id.clone(),
                        name: cfg.name.clone(),
                        target,
                        group,
                        tags: cfg.tags.clone(),
                        ok: false,
                        latency_ms,
                        remote_banner: String::new(),
                        error: Some(if res.stderr.trim().is_empty() {
                            "SSH probe timed out".to_string()
                        } else {
                            res.stderr.trim().to_string()
                        }),
                    }
                } else if res.exit_code == 0 {
                    let banner = res
                        .stdout
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .collect::<Vec<_>>()
                        .join(" | ");
                    SshProbeReport {
                        host_id: cfg.id.clone(),
                        name: cfg.name.clone(),
                        target,
                        group,
                        tags: cfg.tags.clone(),
                        ok: true,
                        latency_ms,
                        remote_banner: banner,
                        error: None,
                    }
                } else {
                    let err_msg = if !res.stderr.trim().is_empty() {
                        res.stderr.trim().to_string()
                    } else {
                        format!("SSH exited with status {}", res.exit_code)
                    };
                    SshProbeReport {
                        host_id: cfg.id.clone(),
                        name: cfg.name.clone(),
                        target,
                        group,
                        tags: cfg.tags.clone(),
                        ok: false,
                        latency_ms,
                        remote_banner: String::new(),
                        error: Some(err_msg),
                    }
                }
            }
            Err(err) => SshProbeReport {
                host_id: cfg.id.clone(),
                name: cfg.name.clone(),
                target,
                group,
                tags: cfg.tags.clone(),
                ok: false,
                latency_ms: t0.elapsed().as_millis() as u64,
                remote_banner: String::new(),
                error: Some(format!("{:#}", err)),
            },
        }
    }

    pub async fn probe_fleet(
        &self,
        group: Option<&str>,
        tag: Option<&str>,
    ) -> Result<Vec<SshProbeReport>> {
        let hosts = self.list_hosts_filtered(group, tag).await?;
        let mut join_set = JoinSet::new();
        for host in hosts.into_iter().filter(|h| h.enabled) {
            let store = self.clone();
            join_set.spawn(async move { store.probe_host(&host).await });
        }
        let mut reports = Vec::new();
        while let Some(res) = join_set.join_next().await {
            if let Ok(r) = res {
                reports.push(r);
            }
        }
        reports.sort_by(|a, b| a.host_id.cmp(&b.host_id));
        Ok(reports)
    }
}

pub fn format_ssh_exec_output(res: &SshExecResult) -> String {
    let mut out = format!(
        "[SSH host={} exit_code={} timed_out={} duration_ms={}]",
        res.host_id, res.exit_code, res.timed_out, res.duration_ms
    );
    let stdout_t = res.stdout.trim_end();
    let stderr_t = res.stderr.trim_end();
    if !stdout_t.is_empty() {
        out.push('\n');
        out.push_str(stdout_t);
    }
    if !stderr_t.is_empty() {
        out.push_str("\n[stderr]\n");
        out.push_str(stderr_t);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn sample_host(id: &str) -> SshHostConfig {
        SshHostConfig {
            id: id.into(),
            name: "Synology NAS".into(),
            host: "192.168.1.50".into(),
            port: 2222,
            user: "admin".into(),
            identity_file: "/data/local/tmp/.ssh/id_ed25519".into(),
            verify_host_key: true,
            known_hosts_file: "/data/local/tmp/.ssh/known_hosts".into(),
            group: "NAS".into(),
            enabled: true,
            tags: vec!["storage".into(), "docker".into()],
            timeout_secs: 20,
            description: "Home NAS server".into(),
        }
    }

    #[test]
    fn m2_ssh_validates_host_blocks_option_injection_and_inline_keys() {
        let mut valid = sample_host("nas_1");
        validate_and_normalize_host(&mut valid).unwrap();
        assert_eq!(valid.group, "nas");

        // Bad id
        let mut bad_id = sample_host("x");
        assert!(validate_and_normalize_host(&mut bad_id).is_err());

        // Leading '-' in host / user / identity_file / known_hosts_file
        let mut opt_host = sample_host("bad_h");
        opt_host.host = "-oProxyCommand=id".into();
        assert!(validate_and_normalize_host(&mut opt_host).is_err());

        let mut space_host = sample_host("bad_h2");
        space_host.host = "10.0.0.1;id".into();
        assert!(validate_and_normalize_host(&mut space_host).is_err());

        let mut opt_user = sample_host("bad_u");
        opt_user.user = "-root".into();
        assert!(validate_and_normalize_host(&mut opt_user).is_err());

        let mut zero_port = sample_host("bad_p");
        zero_port.port = 0;
        assert!(validate_and_normalize_host(&mut zero_port).is_err());

        let mut inline_pem = sample_host("bad_k");
        inline_pem.identity_file = "-----BEGIN OPENSSH PRIVATE KEY-----".into();
        assert!(validate_and_normalize_host(&mut inline_pem).is_err());

        let mut opt_kh = sample_host("bad_kh");
        opt_kh.known_hosts_file = "-bad".into();
        assert!(validate_and_normalize_host(&mut opt_kh).is_err());

        let mut secret_desc = sample_host("bad_desc");
        secret_desc.description = "token sk-abcdefghijklmnopqrstuvwxyz123456".into();
        assert!(validate_and_normalize_host(&mut secret_desc).is_err());
    }

    #[test]
    fn m2_build_ssh_args_enforces_batchmode_pubkey_and_host_key_checks() {
        let strict_host = sample_host("nas_1");
        let args = build_ssh_args(&strict_host, "uname -a", 10).unwrap();
        assert!(args.contains(&"BatchMode=yes".to_string()));
        assert!(args.contains(&"PasswordAuthentication=no".to_string()));
        assert!(args.contains(&"KbdInteractiveAuthentication=no".to_string()));
        assert!(args.contains(&"IdentitiesOnly=yes".to_string()));
        assert!(args.contains(&"StrictHostKeyChecking=yes".to_string()));
        assert!(args.contains(&"UserKnownHostsFile=/data/local/tmp/.ssh/known_hosts".to_string()));
        let sep_pos = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(args[sep_pos + 1], "admin@192.168.1.50");
        assert_eq!(args[sep_pos + 2], "uname -a");

        let mut permissive = sample_host("dev_pc");
        permissive.verify_host_key = false;
        let args_perm = build_ssh_args(&permissive, "hostname", 10).unwrap();
        assert!(args_perm.contains(&"StrictHostKeyChecking=no".to_string()));
        assert!(args_perm.contains(&"UserKnownHostsFile=/dev/null".to_string()));
    }

    struct MockSshTransport;

    #[async_trait]
    impl SshTransport for MockSshTransport {
        async fn exec(
            &self,
            host: &SshHostConfig,
            command: &str,
            _timeout: Duration,
        ) -> Result<SshExecResult> {
            if host.id == "offline_pc" {
                return Err(anyhow!("Connection timed out"));
            }
            if command.contains("sleep_timeout") {
                return Ok(SshExecResult {
                    host_id: host.id.clone(),
                    exit_code: -1,
                    stdout: String::new(),
                    stderr: "SSH command timed out after 5s".into(),
                    duration_ms: 5000,
                    timed_out: true,
                });
            }
            if command == "uname -srm && hostname" {
                return Ok(SshExecResult {
                    host_id: host.id.clone(),
                    exit_code: 0,
                    stdout: format!("Linux 6.8.0 x86_64\n{}\n", host.id),
                    stderr: String::new(),
                    duration_ms: 18,
                    timed_out: false,
                });
            }
            Ok(SshExecResult {
                host_id: host.id.clone(),
                exit_code: 0,
                stdout: format!("ran '{}' on {}", command, host.host),
                stderr: String::new(),
                duration_ms: 25,
                timed_out: false,
            })
        }
    }

    #[tokio::test]
    async fn m2_ssh_store_crud_exec_disabled_timeout_and_probe_fleet() {
        let tmp = std::env::temp_dir().join(format!("mh_ssh_m2_{}", Uuid::new_v4()));
        let store = SshHostStore::with_transport(&tmp, Arc::new(MockSshTransport));

        store.upsert_host(sample_host("nas_main")).await.unwrap();

        let mut desktop = sample_host("desktop_mac");
        desktop.group = "desktop".into();
        desktop.host = "192.168.1.20".into();
        desktop.tags = vec!["macos".into()];
        store.upsert_host(desktop).await.unwrap();

        let mut disabled_host = sample_host("disabled_box");
        disabled_host.enabled = false;
        store.upsert_host(disabled_host).await.unwrap();

        let mut offline = sample_host("offline_pc");
        offline.group = "desktop".into();
        store.upsert_host(offline).await.unwrap();

        // Filter by group
        let nas_only = store.list_hosts_filtered(Some("nas"), None).await.unwrap();
        assert_eq!(nas_only.len(), 2); // nas_main + disabled_box

        // Exec on enabled host
        let res = store
            .exec_on_host("nas_main", "df -h", Some(15))
            .await
            .unwrap();
        assert_eq!(res.exit_code, 0);
        assert!(format_ssh_exec_output(&res).contains("ran 'df -h' on 192.168.1.50"));

        // Timeout result propagated cleanly
        let timed = store
            .exec_on_host("nas_main", "sleep_timeout", Some(5))
            .await
            .unwrap();
        assert!(timed.timed_out);
        assert_eq!(timed.exit_code, -1);

        // Disabled host rejected
        let dis_err = store
            .exec_on_host("disabled_box", "uname -a", None)
            .await
            .unwrap_err();
        assert!(dis_err.to_string().contains("disabled"));

        // Fleet probe skips disabled_box and captures offline error
        let reports = store.probe_fleet(None, None).await.unwrap();
        assert_eq!(reports.len(), 3);
        let nas_rep = reports.iter().find(|r| r.host_id == "nas_main").unwrap();
        assert!(nas_rep.ok);
        assert!(nas_rep.remote_banner.contains("Linux 6.8.0"));
        let off_rep = reports.iter().find(|r| r.host_id == "offline_pc").unwrap();
        assert!(!off_rep.ok);
        assert!(off_rep.error.as_deref().unwrap_or("").contains("Connection timed out"));

        assert!(store.delete_host("disabled_box").await.unwrap());
        assert!(!store.delete_host("nonexistent").await.unwrap());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
