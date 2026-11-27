use buus_fury_pc::updater::{
    ReleaseManifest, UpdateStatus, evaluate_manifest, is_newer_version,
};

#[test]
fn semver_ordering_handles_prereleases_and_releases() {
    assert!(is_newer_version("0.1.0-alpha.1", "0.1.0-alpha.2"));
    assert!(is_newer_version("0.1.0-alpha.2", "0.1.0-alpha.10"));
    assert!(is_newer_version("0.1.0-alpha.9", "0.1.0"));
    assert!(is_newer_version("0.1.0", "0.2.0-alpha.1"));
    assert!(!is_newer_version("0.1.0", "0.1.0"));
    assert!(!is_newer_version("0.1.0", "0.1.0-alpha.9"));
}

#[test]
fn evaluate_manifest_picks_platform_artifact_when_newer() {
    let json = r#"{
        "version": "0.1.0-alpha.2",
        "tag": "v0.1.0-alpha.2",
        "platforms": {
            "macos_arm64": {
                "url": "https://github.com/4cecoder/logmmo/releases/download/v0.1.0-alpha.2/LogMMO-macOS-arm64.dmg",
                "sha256": "deadbeef",
                "size_bytes": 1234
            },
            "windows_x86_64": {
                "url": "https://github.com/4cecoder/logmmo/releases/download/v0.1.0-alpha.2/LogMMO-Windows-x86_64.zip",
                "sha256": "cafebabe",
                "size_bytes": 5678
            },
            "linux_x86_64": {
                "url": "https://github.com/4cecoder/logmmo/releases/download/v0.1.0-alpha.2/LogMMO-Linux-x86_64.tar.gz",
                "sha256": "feedface",
                "size_bytes": 9012
            }
        }
    }"#;
    let manifest: ReleaseManifest = serde_json::from_str(json).expect("valid manifest");
    assert_eq!(
        evaluate_manifest(&manifest, "0.1.0-alpha.1", "macos_arm64"),
        UpdateStatus::Available {
            version: "0.1.0-alpha.2".to_string(),
            download_url: "https://github.com/4cecoder/logmmo/releases/download/v0.1.0-alpha.2/LogMMO-macOS-arm64.dmg".to_string(),
            sha256: "deadbeef".to_string(),
        }
    );
    assert_eq!(
        evaluate_manifest(&manifest, "0.1.0-alpha.1", "windows_x86_64"),
        UpdateStatus::Available {
            version: "0.1.0-alpha.2".to_string(),
            download_url: "https://github.com/4cecoder/logmmo/releases/download/v0.1.0-alpha.2/LogMMO-Windows-x86_64.zip".to_string(),
            sha256: "cafebabe".to_string(),
        }
    );
    assert_eq!(
        evaluate_manifest(&manifest, "0.1.0-alpha.1", "linux_x86_64"),
        UpdateStatus::Available {
            version: "0.1.0-alpha.2".to_string(),
            download_url: "https://github.com/4cecoder/logmmo/releases/download/v0.1.0-alpha.2/LogMMO-Linux-x86_64.tar.gz".to_string(),
            sha256: "feedface".to_string(),
        }
    );
    assert_eq!(
        evaluate_manifest(&manifest, "0.1.0-alpha.2", "macos_arm64"),
        UpdateStatus::UpToDate
    );
}
