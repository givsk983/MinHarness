use super::MAX_SDK_ARCHIVE_BYTES;
use crate::geek::{shared_github_client, validate_github_repo};
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::path::Path;
use tokio::io::AsyncWriteExt;

pub struct StreamedReleaseAsset {
    pub repo: String,
    pub tag: String,
    pub asset_name: String,
    pub download_url: String,
    pub expected_sha256: Option<String>,
    pub bytes_written: usize,
}

#[derive(Deserialize)]
struct GhReleaseMeta {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GhReleaseAsset>,
}

#[derive(Deserialize)]
struct GhReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// Stream a GitHub release asset directly to `dest_file` on disk (up to `MAX_SDK_ARCHIVE_BYTES`)
/// without holding the full archive in memory.
pub async fn stream_download_github_release_to_file(
    repo: &str,
    asset_pattern: Option<&str>,
    github_proxy: Option<&str>,
    dest_file: &Path,
) -> Result<StreamedReleaseAsset> {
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

    let release: GhReleaseMeta = resp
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
                (n.ends_with(".tar.gz") || n.ends_with(".tgz") || n.ends_with(".zip"))
                    && !n.contains("debug")
                    && !n.contains("source")
            })
            .or_else(|| release.assets.first())
    };

    let Some(asset) = chosen else {
        let avail: Vec<&str> = release.assets.iter().map(|a| a.name.as_str()).collect();
        return Err(anyhow!(
            "no asset matching {:?} in {} {}. Available: {}",
            asset_pattern,
            slug,
            release.tag_name,
            avail.join(", ")
        ));
    };

    if asset.size as usize > MAX_SDK_ARCHIVE_BYTES {
        return Err(anyhow!(
            "asset '{}' is {} bytes (>250MB safety cap)",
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

    if let Some(parent) = dest_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut file = tokio::fs::File::create(dest_file)
        .await
        .with_context(|| format!("failed to create {}", dest_file.display()))?;

    let mut bytes_written: usize = 0;
    while let Some(chunk) = dl
        .chunk()
        .await
        .context("failed while streaming SDK archive")?
    {
        bytes_written = bytes_written.saturating_add(chunk.len());
        if bytes_written > MAX_SDK_ARCHIVE_BYTES {
            drop(file);
            let _ = tokio::fs::remove_file(dest_file).await;
            return Err(anyhow!(
                "download exceeded 250MB safety cap for '{}'",
                asset.name
            ));
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;

    let expected_sha256 = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64);

    Ok(StreamedReleaseAsset {
        repo: slug,
        tag: release.tag_name,
        asset_name: asset.name.clone(),
        download_url: effective_url,
        expected_sha256,
        bytes_written,
    })
}
