//! Public GitHub releases. Only the exact assets for a stable numeric tag are
//! accepted. Use Rosnička's existing OpenSSH trust root and signing namespace.
mod desktop;
pub mod install;

use anyhow::{Context, Result, ensure};
pub use desktop::Updater;
use reqwest::blocking::Client;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use ssh_key::{PublicKey, SshSig};
use std::{
    io::Read,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

pub const SUPPORTED: bool = cfg!(all(windows, target_arch = "x86_64"));
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const PUBLIC_KEY: &str = include_str!("../../assets/release.pub");
const METADATA_LIMIT: u64 = 2 * 1024 * 1024;
const ARCHIVE_LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
}

struct Update {
    version: Version,
    archive: Asset,
    checksums: Asset,
    signature: Asset,
}

enum Check {
    Unpublished,
    Current,
    Available(Update),
}

fn select(release: Release, current: &Version) -> Result<Check> {
    let version = Version::parse(&release.tag_name)?;
    ensure!(
        !release.draft && !release.prerelease && version.pre.is_empty() && version.build.is_empty(),
        "Expected a stable release"
    );
    if version <= *current {
        return Ok(Check::Current);
    }
    let mut assets = release.assets;
    let mut take = |name: &str, limit| -> Result<Asset> {
        let i = assets
            .iter()
            .position(|a| a.name == name)
            .with_context(|| format!("Release {version} is missing {name}"))?;
        let asset = assets.swap_remove(i);
        ensure!((1..=limit).contains(&asset.size), "Invalid size for {name}");
        Ok(asset)
    };
    Ok(Check::Available(Update {
        archive: take(
            &format!("rosnicka-{version}-windows-x64.zip"),
            ARCHIVE_LIMIT,
        )?,
        checksums: take("SHA256SUMS", METADATA_LIMIT)?,
        signature: take("SHA256SUMS.ssh", METADATA_LIMIT)?,
        version,
    }))
}

fn client(timeout: u64) -> Result<Client> {
    Ok(Client::builder()
        .https_only(true)
        .user_agent(concat!("rosnicka/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(timeout))
        .build()?)
}

fn check() -> Result<Check> {
    ensure!(SUPPORTED, "Updates require Windows x64");
    let response = client(15)?
        .get("https://api.github.com/repos/vojtech-homola/rosnicka/releases/latest")
        .send()
        .map_err(reqwest::Error::without_url)?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Check::Unpublished);
    }
    let mut bytes = Vec::new();
    response
        .error_for_status()
        .map_err(reqwest::Error::without_url)?
        .take(METADATA_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= METADATA_LIMIT,
        "Release metadata too large"
    );
    select(serde_json::from_slice(&bytes)?, &Version::parse(CURRENT)?)
}

fn read_asset(mut reader: impl Read, size: u64, progress: &AtomicU64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 65536];
    loop {
        let n = reader.read(&mut chunk).context("Download interrupted")?;
        if n == 0 {
            break;
        }
        ensure!(
            (bytes.len() + n) as u64 <= size,
            "Download exceeds expected size"
        );
        bytes.extend_from_slice(&chunk[..n]);
        progress.store(bytes.len() as u64, Ordering::Relaxed);
    }
    ensure!(bytes.len() as u64 == size, "Incomplete download");
    Ok(bytes)
}

impl Update {
    fn download(&self, progress: &AtomicU64) -> Result<Vec<u8>> {
        let client = client(180)?;
        let fetch = |asset: &Asset, count| {
            let url = format!(
                "{REPOSITORY}/releases/download/{}/{}",
                self.version, asset.name
            );
            let response = client
                .get(url)
                .send()
                .and_then(|r| r.error_for_status())
                .map_err(reqwest::Error::without_url)?;
            read_asset(response, asset.size, count)
        };
        let unused = AtomicU64::default();
        let sums = fetch(&self.checksums, &unused)?;
        let signature = fetch(&self.signature, &unused)?;
        verify_manifest(PUBLIC_KEY, &sums, &signature).context("Invalid release signature")?;
        let bytes = fetch(&self.archive, progress)?;
        verify_archive(&sums, &self.archive.name, &bytes)?;
        Ok(bytes)
    }
}

fn verify_manifest(key: &str, sums: &[u8], signature: &[u8]) -> Result<()> {
    PublicKey::from_openssh(key.trim())?.verify(
        "rosnicka-release",
        sums,
        &SshSig::from_pem(signature)?,
    )?;
    Ok(())
}

fn verify_archive(sums: &[u8], name: &str, bytes: &[u8]) -> Result<()> {
    let expected = format!("{:x}  {name}", Sha256::digest(bytes));
    ensure!(
        std::str::from_utf8(sums)?
            .lines()
            .any(|line| line == expected),
        "The package does not match the signed release"
    );
    Ok(())
}

pub fn command() -> Result<()> {
    match check()? {
        Check::Unpublished => println!("No releases published yet."),
        Check::Current => println!("Rosnička {CURRENT} is up to date."),
        Check::Available(update) => {
            println!("Downloading Rosnička {}…", update.version);
            let bytes = update.download(&AtomicU64::default())?;
            install::launch(&bytes, &update.version, true)?;
            println!(
                "Verified Rosnička {}. The helper will install and restart it.",
                update.version
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            assets: [
                "rosnicka-1.10.0-windows-x64.zip",
                "SHA256SUMS",
                "SHA256SUMS.ssh",
            ]
            .map(|name| Asset {
                name: name.into(),
                size: 10,
            })
            .into(),
        }
    }

    #[test]
    fn only_newer_stable_versions_with_matching_assets() {
        let current = Version::new(1, 9, 0);
        for tag in ["1.9.0", "1.8.9"] {
            assert!(matches!(select(release(tag), &current), Ok(Check::Current)));
        }
        let newer = || release("1.10.0");
        assert!(matches!(select(newer(), &current), Ok(Check::Available(_))));
        for tag in ["v1.10.0", "1.10.0-beta", "1.10.0+build", "1.11.0"] {
            assert!(select(release(tag), &current).is_err());
        }
        assert!(
            select(
                Release {
                    draft: true,
                    ..newer()
                },
                &current
            )
            .is_err()
        );
        assert!(
            select(
                Release {
                    prerelease: true,
                    ..newer()
                },
                &current
            )
            .is_err()
        );
        let mut bad = newer();
        bad.assets.pop();
        assert!(select(bad, &current).is_err());
        let mut bad = newer();
        bad.assets[0].size = ARCHIVE_LIMIT + 1;
        assert!(select(bad, &current).is_err());
    }

    #[test]
    fn download_checks_length_and_reports_progress() {
        let count = AtomicU64::default();
        let data = [42; 70_000];
        assert_eq!(read_asset(&data[..], 70_000, &count).unwrap(), data);
        assert_eq!(count.load(Ordering::Relaxed), 70_000);
        assert!(read_asset(&data[..], 69_999, &count).is_err());
        assert!(read_asset(&data[..], 70_001, &count).is_err());
    }

    #[test]
    fn updater_and_installer_keep_the_original_release_key() -> Result<()> {
        // A release can be downloaded directly by clients that skipped every intervening version.
        let public = PublicKey::from_openssh(PUBLIC_KEY.trim())?;
        assert_eq!(
            public.fingerprint(ssh_key::HashAlg::Sha256).to_string(),
            "SHA256:TCSIC06L2fxICbbJHiOGgL5OqNtMEzYRSeUkuVjhVa0"
        );
        let key = PUBLIC_KEY.split_whitespace().nth(1).unwrap();
        assert!(include_str!("../../install.ps1").contains(&format!("rosnicka ssh-ed25519 {key}")));
        Ok(())
    }

    #[test]
    fn openssh_signature_binds_the_exact_manifest_and_package() -> Result<()> {
        // Match scripts/sign.ps1 with a disposable signing key.
        use std::{fs, process::Command};
        let root = tempfile::tempdir()?;
        let name = "rosnicka-1.10.0-windows-x64.zip";
        let bytes = b"synthetic release";
        let sums = format!("{:x}  {name}\n", Sha256::digest(bytes));
        fs::write(root.path().join("SHA256SUMS"), &sums)?;
        for args in [
            &[
                "-q", "-t", "ed25519", "-C", "test", "-N", "", "-f", "test-key",
            ][..],
            &[
                "-q",
                "-Y",
                "sign",
                "-f",
                "test-key",
                "-n",
                "rosnicka-release",
                "SHA256SUMS",
            ],
        ] {
            assert!(
                Command::new("ssh-keygen")
                    .current_dir(root.path())
                    .args(args)
                    .status()?
                    .success()
            );
        }
        let public = fs::read_to_string(root.path().join("test-key.pub"))?;
        let signature = fs::read(root.path().join("SHA256SUMS.sig"))?;
        let sums = sums.as_bytes();
        verify_manifest(&public, sums, &signature)?;
        assert!(verify_manifest(PUBLIC_KEY, sums, &signature).is_err());
        assert!(verify_manifest(&public, sums.trim_ascii_end(), &signature).is_err());
        verify_archive(sums, name, bytes)?;
        assert!(verify_archive(sums, name, b"tampered").is_err());
        assert!(verify_archive(sums, "rosnicka-1.11.0-windows-x64.zip", bytes).is_err());
        Ok(())
    }
}
