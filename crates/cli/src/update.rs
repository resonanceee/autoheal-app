//! Linux "Update now" (the app asks when the user clicks it, never on its own): this root service installs the newest
//! .deb from autoheal.app. Windows and macOS update through Tauri's updater in the app instead (app/src-tauri/src/update.rs);
//! for a .deb that one only installs behind a password prompt.
//!
//! latest.json (Tauri's updater manifest, written by tools/latest-json.sh) names the package under `linux-<arch>-deb` with
//! its minisign signature by the release key (app/src-tauri/updater.pub, the key every update is checked with). The
//! signature's trusted comment must carry the announced version (`tauri signer sign --app-version`) and that version must
//! be newer than this one, so an older signed package can't be passed off as an update. Any local user may ask: all it
//! can install is the newest signed release. apt installs it in a systemd unit of its own, because the package's postinst
//! restarts this service and would otherwise take the install down with it.

use serde_json::Value;

/// Where updates come from; a test build (AUTOHEAL_UPDATE_BASE at build time) points at its own server.
pub const BASE: &str = match option_env!("AUTOHEAL_UPDATE_BASE") {
    Some(b) => b,
    None => "https://autoheal.app",
};
/// The release key, as Tauri writes it (base64 of the minisign .pub); a test build signs with a key of its own.
pub const PUBKEY: &str = match option_env!("AUTOHEAL_UPDATE_PUBKEY") {
    Some(k) => k,
    None => include_str!("../../../app/src-tauri/updater.pub"),
};

/// The update `manifest` offers for `platform` when it is newer than `running`: (version, url, signature).
pub fn pick(manifest: &Value, platform: &str, running: &str) -> Result<Option<(String, String, String)>, String> {
    let version = manifest["version"].as_str().ok_or("latest.json has no version")?.trim_start_matches('v');
    if !newer(version, running) {
        return Ok(None);
    }
    let p = &manifest["platforms"][platform];
    let (Some(url), Some(sig)) = (p["url"].as_str(), p["signature"].as_str()) else {
        return Err(format!("latest.json has no {platform} package"));
    };
    if !url.starts_with(&format!("{BASE}/")) {
        return Err(format!("not on {BASE}: {url}"));
    }
    Ok(Some((version.into(), url.into(), sig.into())))
}

/// `a` > `b`, both x.y.z (what every release is); anything else is never newer.
pub fn newer(a: &str, b: &str) -> bool {
    let parse = |v: &str| v.split('.').map(|p| p.parse::<u64>().ok()).collect::<Option<Vec<_>>>().filter(|v| v.len() == 3);
    matches!((parse(a), parse(b)), (Some(a), Some(b)) if a > b)
}

/// Checks `data` against a Tauri updater `signature` (base64 of the minisign .sig) by `pubkey` (base64 of the .pub), and
/// that it was signed for `version`.
pub fn verify(data: &[u8], signature: &str, pubkey: &str, version: &str) -> Result<(), String> {
    use base64::Engine;
    let text = |b64: &str| {
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).map_err(|e| e.to_string())?;
        String::from_utf8(bytes).map_err(|e| e.to_string())
    };
    let key = minisign_verify::PublicKey::decode(&text(pubkey)?).map_err(|e| format!("update key: {e}"))?;
    let sig = minisign_verify::Signature::decode(&text(signature)?).map_err(|e| format!("update signature: {e}"))?;
    key.verify(data, &sig, false).map_err(|e| format!("the update's signature doesn't match: {e}"))?;
    // The trusted comment is covered by the signature just checked.
    let signed = sig.trusted_comment().split('\t').find_map(|f| f.strip_prefix("version:"));
    if signed != Some(version) {
        return Err(format!("the update was signed for {signed:?}, not {version}"));
    }
    Ok(())
}

/// Downloads, checks and installs the newest package: `{"current": true}` when this is it. When apt is done, the
/// package's postinst restarts this service, usually before this answers; the app then waits for the new version.
#[cfg(target_os = "linux")]
pub fn install() -> Result<Value, String> {
    use serde_json::json;
    let get = |url: &str| ureq::get(url).call().map_err(|e| format!("{url}: {e}"));
    let manifest = get(&format!("{BASE}/latest.json"))?.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let manifest: Value = serde_json::from_str(&manifest).map_err(|e| format!("latest.json: {e}"))?;
    // Tauri's arch names: x86_64, aarch64.
    let platform = format!("linux-{}-deb", std::env::consts::ARCH);
    let Some((version, url, sig)) = pick(&manifest, &platform, env!("CARGO_PKG_VERSION"))? else {
        return Ok(json!({"current": true}));
    };
    if PUBKEY.trim().is_empty() {
        return Err("this build has no update key".into());
    }
    let deb = get(&url)?.body_mut().with_config().limit(256 << 20).read_to_vec().map_err(|e| format!("{url}: {e}"))?;
    verify(&deb, &sig, PUBKEY, &version)?;
    let dir = autoheal_core::data_dir().join("update");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("autoheal.deb");
    std::fs::write(&file, &deb).map_err(|e| e.to_string())?;
    // --wait: apt's answer. One unit name: a second click while one runs is refused rather than run twice.
    let out = std::process::Command::new("/usr/bin/systemd-run")
        .args(["--wait", "--collect", "--quiet", "--unit=autoheal-update", "--setenv=DEBIAN_FRONTEND=noninteractive"])
        .args(["/usr/bin/apt-get", "install", "-y", "-o", "DPkg::Lock::Timeout=120"])
        .arg(&file)
        .output()
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&file);
    if !out.status.success() {
        return Err(format!("apt could not install Autoheal {version} (journalctl -u autoheal-update): {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(json!({"installing": version}))
}

#[cfg(not(target_os = "linux"))]
pub fn install() -> Result<Value, String> {
    Err("not here: the app installs updates itself on this system".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // A throwaway test key (not the release key) and its signature of DATA, made with
    // `tauri signer sign --app-version 0.5.99`.
    const TEST_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDM2MzAxNDU3REQ0Q0MyQzkKUldUSndremRWeFF3Tm11VVBlelppVC9vYkg4VHJzRFQvNkV5VXQyd0lxTzlPUUFiQmVEbm5qNDgK";
    const TEST_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUSndremRWeFF3TnZ3Q0dEbVZ1UHNMbEFKK2lkckplQlVHNVh0cEJTS0pGUzdSQW9wWC8vVXJhZ044d0hXMk5JcHBXWVlyS2RUNUU1eVFqSFZlWmYyWUV4SG5XNGZCMmc0PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk2NDA4NDg2CWZpbGU6ZGF0YS50eHQJdmVyc2lvbjowLjUuOTkKN3pFdHJMVmRJYm5tMmNGaHY2ZzJ1bVprcXFtc2YxRjNSSlB4OE5KT24zeVRrazlDR1VKS3JVSXYxeTlNMkNvRmROUnNmSFFFdmswODRpZjhnOTBxRHc9PQo=";
    const DATA: &[u8] = b"Autoheal update test package\n";

    #[test]
    fn a_signed_package_is_accepted_only_as_signed() {
        assert_eq!(verify(DATA, TEST_SIG, TEST_KEY, "0.5.99"), Ok(()));
        assert!(verify(b"Autoheal update test package!\n", TEST_SIG, TEST_KEY, "0.5.99").unwrap_err().contains("doesn't match"));
        assert!(verify(DATA, TEST_SIG, TEST_KEY, "0.6.0").unwrap_err().contains("signed for"), "another version");
        assert!(verify(DATA, "bm90IGEgc2lnbmF0dXJl", TEST_KEY, "0.5.99").is_err(), "not a signature");
        if !PUBKEY.trim().is_empty() {
            assert!(verify(DATA, TEST_SIG, PUBKEY, "0.5.99").is_err(), "the release key never accepts the test key's signature");
        }
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("0.5.10", "0.5.9"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(!newer("0.5.0", "0.5.0"));
        assert!(!newer("0.4.9", "0.5.0"));
        assert!(!newer("0.6", "0.5.0"));
        assert!(!newer("0.6.0-beta", "0.5.0"));
    }

    #[test]
    fn the_manifest_offers_only_a_newer_package_from_our_site() {
        let m = |version: &str, url: &str| {
            json!({"version": version, "platforms": {
                "linux-x86_64-deb": {"url": url, "signature": "sig"},
                "windows-x86_64": {"url": format!("{BASE}/download/setup.exe"), "signature": "s"}}})
        };
        let ours = format!("{BASE}/download/Autoheal_0.5.1_amd64.deb");
        assert_eq!(pick(&m("v0.5.1", &ours), "linux-x86_64-deb", "0.5.0"), Ok(Some(("0.5.1".into(), ours.clone(), "sig".into()))));
        assert_eq!(pick(&m("0.5.0", &ours), "linux-x86_64-deb", "0.5.0"), Ok(None));
        assert!(pick(&m("0.5.1", &ours), "linux-aarch64-deb", "0.5.0").unwrap_err().contains("no linux-aarch64-deb"));
        assert!(pick(&m("0.5.1", "https://example.com/a.deb"), "linux-x86_64-deb", "0.5.0").unwrap_err().contains("not on"));
        assert!(pick(&m("0.5.1", &format!("{BASE}.example.com/a.deb")), "linux-x86_64-deb", "0.5.0").is_err());
        assert!(pick(&json!({}), "linux-x86_64-deb", "0.5.0").is_err());
    }
}
