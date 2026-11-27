use std::fs;
use std::path::PathBuf;

use buus_fury_pc::updater::{
    ReleaseManifest, Sha256, UpdateStatus, dir_is_writable, evaluate_manifest,
    find_macos_app_bundle, is_newer_version, linux_apply_script, macos_apply_script,
    sha256_bytes, sha256_file, sha256_hex, stage_verified_download_with, staged_artifact_path,
    verify_and_commit_staged_file, windows_apply_script,
};

fn unique_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "logmmo-upd-test-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("create test temp dir");
    dir
}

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

#[test]
fn pure_rust_sha256_matches_nist_fips_180_4_vectors() {
    // NIST empty string vector
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    // NIST "abc" one-block vector
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    // NIST 56-byte (two-block padding boundary) vector
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    // NIST 112-byte multi-block vector
    assert_eq!(
        sha256_hex(
            b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu"
        ),
        "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
    );
    // Streaming across arbitrary chunk sizes matches single-shot digest
    let mut hasher = Sha256::new();
    hasher.update(b"ab");
    hasher.update(b"");
    hasher.update(b"c");
    assert_eq!(hasher.finalize(), sha256_bytes(b"abc"));
}

#[test]
fn stage_verified_download_accepts_valid_and_reuses_cached_archive() {
    let cache_dir = unique_temp_dir("valid");
    let payload = b"LogMMO-DMG-binary-payload-v0.1.0-alpha.4";
    let expected_sha = sha256_hex(payload);
    let url = "https://github.com/4cecoder/logmmo/releases/download/v0.1.0-alpha.4/LogMMO-macOS-arm64.dmg";

    let mut download_calls = 0usize;
    let staged = stage_verified_download_with(
        &cache_dir,
        "0.1.0-alpha.4",
        url,
        &expected_sha.to_uppercase(),
        |_u, dest| {
            download_calls += 1;
            fs::write(dest, payload).map_err(|e| e.to_string())
        },
    )
    .expect("valid payload must verify and stage");

    assert_eq!(download_calls, 1);
    assert!(staged.is_file());
    assert_eq!(sha256_file(&staged).expect("hash staged"), expected_sha);

    // Second call with valid cached file must reuse cache without re-downloading.
    let cached = stage_verified_download_with(&cache_dir, "0.1.0-alpha.4", url, &expected_sha, |_, _| {
        download_calls += 1;
        Err("should not re-download cached verified archive".to_string())
    })
    .expect("cached verified file must be reused");
    assert_eq!(cached, staged);
    assert_eq!(download_calls, 1);

    let _ = fs::remove_dir_all(&cache_dir);
}

#[test]
fn stage_verified_download_rejects_and_deletes_corrupted_downloads() {
    let cache_dir = unique_temp_dir("corrupt");
    let expected_sha = sha256_hex(b"authentic-logmmo-release-archive");
    let url = "https://github.com/4cecoder/logmmo/releases/download/v0.1.0-alpha.4/LogMMO-Linux-x86_64.tar.gz";

    let err = stage_verified_download_with(&cache_dir, "0.1.0-alpha.4", url, &expected_sha, |_, dest| {
        fs::write(dest, b"tampered-or-truncated-archive").map_err(|e| e.to_string())
    })
    .expect_err("corrupted download must be rejected");
    assert!(err.contains("SHA-256 mismatch"), "unexpected error: {err}");

    let final_path = staged_artifact_path(&cache_dir, "0.1.0-alpha.4", url);
    assert!(!final_path.exists(), "corrupt final artifact must not exist");
    let entries: Vec<_> = fs::read_dir(&cache_dir)
        .expect("read cache dir")
        .filter_map(Result::ok)
        .collect();
    assert!(entries.is_empty(), "corrupt .part file must be cleaned up");

    // Also test direct commit helper deletes part + pre-existing target on mismatch.
    let part = cache_dir.join("bad.part");
    let target = cache_dir.join("bad.zip");
    fs::write(&part, b"corrupt-bytes").expect("write corrupt part");
    fs::write(&target, b"stale-bytes").expect("write stale target");
    let commit_err = verify_and_commit_staged_file(&part, &target, &expected_sha)
        .expect_err("verify_and_commit_staged_file must reject mismatch");
    assert!(commit_err.contains("SHA-256 mismatch"));
    assert!(!part.exists());
    assert!(!target.exists());

    let _ = fs::remove_dir_all(&cache_dir);
}

#[test]
fn macos_bundle_detection_and_apply_scripts_are_well_formed() {
    assert_eq!(
        find_macos_app_bundle(&PathBuf::from("/Applications/LogMMO.app/Contents/MacOS/logmmo-bin")),
        Some(PathBuf::from("/Applications/LogMMO.app"))
    );
    assert_eq!(
        find_macos_app_bundle(&PathBuf::from("/tmp/target/release/buus-fury-pc")),
        None
    );

    let temp_dir = unique_temp_dir("writable");
    assert!(dir_is_writable(&temp_dir));
    assert!(!dir_is_writable(&temp_dir.join("nonexistent-dir")));
    let _ = fs::remove_dir_all(&temp_dir);

    assert!(macos_apply_script().contains("hdiutil attach"));
    assert!(macos_apply_script().contains("ditto"));
    assert!(windows_apply_script().contains("Expand-Archive"));
    assert!(windows_apply_script().contains("LogMMO.exe"));
    assert!(linux_apply_script().contains("tar -xzf"));
}
