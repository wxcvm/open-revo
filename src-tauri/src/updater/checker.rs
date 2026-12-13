// OpenRevo - Auto Updater Checker
// Pure ASCII compliant

use std::time::Duration;
use semver::Version;
use super::types::{ReleaseManifest, UpdateCheckResult};

pub const DEFAULT_GITHUB_URL: &str = "https://github.com/wxcvm/open-revo/releases/latest/download/latest.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistributionType {
    Installer,
    Portable,
}

/// Detects whether current running binary is an installed copy or portable copy
pub fn detect_distribution_type() -> DistributionType {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(parent) = exe_path.parent() {
            if parent.join("uninstall.exe").exists() || parent.join("uninst.exe").exists() {
                return DistributionType::Installer;
            }
            let path_str = parent.to_string_lossy().to_lowercase();
            if path_str.contains("program files") {
                return DistributionType::Installer;
            }
        }
    }
    DistributionType::Portable
}

/// Creates a standard ureq agent configured with timeouts and native TLS
pub fn create_http_agent(timeout_ms: u64) -> ureq::Agent {
    let mut builder = ureq::builder()
        .timeout_connect(Duration::from_millis(timeout_ms))
        .timeout_read(Duration::from_millis(timeout_ms))
        .user_agent("OpenRevo-Updater");

    match ureq::native_tls::TlsConnector::new() {
        Ok(tls) => {
            builder = builder.tls_connector(std::sync::Arc::new(tls));
        }
        Err(e) => {
            crate::log_error!("UPDATER", "Failed to initialize native TLS connector: {}", e);
        }
    }

    builder.build()
}

/// Single manifest fetch helper with timeout and branch fallback (master <-> main)
fn fetch_single_manifest(url: &str, timeout_ms: u64) -> Result<ReleaseManifest, String> {
    let agent = create_http_agent(timeout_ms);

    let try_fetch = |target: &str| -> Result<Option<ReleaseManifest>, String> {
        let resp = match agent.get(target).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(404, _)) => return Ok(None),
            Err(e) => return Err(format!("Network request failed: {}", e)),
        };

        if resp.status() == 404 {
            return Ok(None);
        }

        if resp.status() != 200 {
            return Err(format!("Server returned HTTP {}", resp.status()));
        }

        resp.into_json::<ReleaseManifest>()
            .map(Some)
            .map_err(|e| format!("Failed to parse release manifest JSON: {}", e))
    };

    // 1. Primary attempt
    if let Some(manifest) = try_fetch(url)? {
        return Ok(manifest);
    }

    // 2. Branch fallback: master <-> main
    let alt_url = if url.contains("/raw/master/") {
        Some(url.replace("/raw/master/", "/raw/main/"))
    } else if url.contains("/raw/main/") {
        Some(url.replace("/raw/main/", "/raw/master/"))
    } else {
        None
    };

    if let Some(alt) = alt_url {
        crate::log_info!("UPDATER", "URL 404 encountered, attempting alternative branch: {}", alt);
        if let Some(manifest) = try_fetch(&alt)? {
            return Ok(manifest);
        }
    }

    Err(format!("Network request failed: {}: status code 404", url))
}

/// The fork publishes the manifest with the matching binaries, never on the upstream channel.
pub fn release_manifest() -> Result<(String, ReleaseManifest), String> {
    let manifest = fetch_single_manifest(DEFAULT_GITHUB_URL, 15000)?;
    Ok(("github".to_string(), manifest))
}

/// Checks whether an update is available based strictly on SemVer
pub fn evaluate_update(
    local_version: &str,
    _local_commit: &str,
    manifest: &ReleaseManifest,
) -> bool {
    let local_v = match Version::parse(local_version) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let remote_v = match Version::parse(&manifest.version) {
        Ok(v) => v,
        Err(_) => return false,
    };

    // Strict semantic version bump (remote_v > local_v)
    remote_v > local_v
}

fn check_for_updates_sync(_preferred_source: Option<&str>) -> Result<UpdateCheckResult, String> {
    let (chosen_source, manifest) = release_manifest()?;

    let local_version = env!("CARGO_PKG_VERSION");
    let local_commit = option_env!("OPENREVO_GIT_COMMIT").unwrap_or("");
    let dist_type = detect_distribution_type();

    let has_update = evaluate_update(local_version, local_commit, &manifest);

    // Pick suitable asset
    let (asset_key, asset_info) = if dist_type == DistributionType::Installer {
        manifest.assets.get("installer")
            .map(|a| ("installer".to_string(), a))
            .or_else(|| manifest.assets.get("binary_only").map(|a| ("binary_only".to_string(), a)))
            .or_else(|| manifest.assets.get("portable").map(|a| ("portable".to_string(), a)))
            .ok_or_else(|| "No compatible installer asset found in manifest".to_string())?
    } else {
        manifest.assets.get("binary_only")
            .map(|a| ("binary_only".to_string(), a))
            .or_else(|| manifest.assets.get("portable").map(|a| ("portable".to_string(), a)))
            .or_else(|| manifest.assets.get("installer").map(|a| ("installer".to_string(), a)))
            .ok_or_else(|| "No compatible portable asset found in manifest".to_string())?
    };

    let download_url = asset_info.sources.github.clone();
    let expected = format!("https://github.com/wxcvm/open-revo/releases/download/v{}/{}", manifest.version, asset_info.filename);
    if download_url != expected || asset_info.filename.contains(['/', '\\']) || asset_info.filename.contains("..") ||
        asset_info.sha256.len() != 64 || !asset_info.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Unexpected release asset or checksum".into());
    }

    let display_ver = if !manifest.display_version.is_empty() {
        manifest.display_version.clone()
    } else if !manifest.commit.is_empty() {
        format!("v{}-{}", manifest.version, manifest.commit)
    } else {
        format!("v{}", manifest.version)
    };

    Ok(UpdateCheckResult {
        has_update,
        current_version: local_version.to_string(),
        current_commit: local_commit.to_string(),
        latest_version: manifest.version,
        latest_commit: manifest.commit,
        display_version: display_ver,
        notes: manifest.notes,
        chosen_source,
        asset_type: asset_key,
        filename: asset_info.filename.clone(),
        download_url,
        size: asset_info.size,
        sha256: asset_info.sha256.clone(),
    })
}

/// Main entry point for checking updates (asynchronous wrapper using spawn_blocking)
pub async fn check_for_updates(preferred_source: Option<String>) -> Result<UpdateCheckResult, String> {
    tokio::task::spawn_blocking(move || {
        check_for_updates_sync(preferred_source.as_deref())
    })
    .await
    .map_err(|e| format!("Worker thread error: {}", e))?
}



