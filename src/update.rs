//! Updates from GitHub Releases: a background check at most once a day that
//! prints a notice, and `envault self-update`, which swaps the running binary
//! for the release built for this platform after checking its SHA-256.

use std::{
    fs,
    io::{IsTerminal, Write},
    path::PathBuf,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const REPOSITORY: &str = "adrum/envault-cli";
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// The release asset name for this build, e.g. `envault-aarch64-apple-darwin`.
pub fn asset_name() -> String {
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    format!("envault-{}{suffix}", env!("ENVAULT_TARGET"))
}

pub fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the package version is valid semver")
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CheckState {
    checked_at: u64,
    latest: Option<String>,
}

fn http() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent(concat!("envault-cli/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()?)
}

fn latest_release() -> Result<Release> {
    let response = http()?
        .get(format!(
            "https://api.github.com/repos/{REPOSITORY}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .context("couldn't reach GitHub")?;

    if !response.status().is_success() {
        bail!(
            "GitHub answered {} when looking for the latest release",
            response.status()
        );
    }
    Ok(response.json()?)
}

fn parse_tag(tag: &str) -> Result<Version> {
    Version::parse(tag.trim_start_matches('v'))
        .with_context(|| format!("release tag {tag:?} is not a version"))
}

fn state_path() -> Option<PathBuf> {
    crate::config::store_dir()
        .ok()
        .map(|dir| dir.join("update-check.json"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn update_checks_disabled() -> bool {
    std::env::var_os("ENVAULT_NO_UPDATE_CHECK").is_some()
        || std::env::var_os("CI").is_some()
        || !std::io::stderr().is_terminal()
}

/// How long the end of a command waits for a first-ever check to answer.
const FIRST_CHECK_WAIT: Duration = Duration::from_millis(1500);

/// An update check started when a command begins and reported when it ends.
pub struct Check {
    cached: Option<String>,
    refresh: Option<thread::JoinHandle<Option<String>>>,
}

/// Starts checking for a newer release: reads the last result and, when it's
/// over a day old (or there isn't one), asks GitHub in the background.
/// Returns None when checks are off (CI, ENVAULT_NO_UPDATE_CHECK, or output
/// that isn't a terminal).
pub fn start_check() -> Option<Check> {
    if update_checks_disabled() {
        return None;
    }
    let path = state_path()?;
    let state: CheckState = fs::read(&path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();

    let refresh = (now().saturating_sub(state.checked_at) >= CHECK_EVERY.as_secs()).then(|| {
        thread::spawn(move || {
            let release = latest_release().ok()?;
            let state = CheckState {
                checked_at: now(),
                latest: Some(release.tag_name.clone()),
            };
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&path, serde_json::to_vec(&state).unwrap_or_default());
            Some(release.tag_name)
        })
    });

    Some(Check {
        cached: state.latest,
        refresh,
    })
}

/// Ends a check: prints a notice after the command's output when a newer
/// release exists. Uses a fresh answer if one arrived, waiting briefly only
/// when there's no earlier result to fall back on. Never fails a command.
pub fn finish_check(check: Check) {
    let Check { cached, refresh } = check;

    let fresh = refresh.and_then(|handle| {
        if cached.is_none() {
            let deadline = std::time::Instant::now() + FIRST_CHECK_WAIT;
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(25));
            }
        }
        if handle.is_finished() {
            handle.join().ok().flatten()
        } else {
            None
        }
    });

    if let Some(notice) = fresh.or(cached).as_deref().and_then(notice_for) {
        eprintln!("\n{notice}");
    }
}

/// The notice for a release tag, when it's newer than this build.
fn notice_for(tag: &str) -> Option<String> {
    let latest = parse_tag(tag).ok()?;
    (latest > current()).then(|| {
        format!(
            "\x1b[33mA new version of the Envault CLI is available: {} → {latest}\x1b[0m\nRun \x1b[1menvault self-update\x1b[0m to update.",
            current()
        )
    })
}

/// Replaces this binary with the latest release, after checking the
/// download against the release's published SHA-256.
pub fn self_update() -> Result<()> {
    let release = latest_release()?;
    let latest = parse_tag(&release.tag_name)?;

    if latest <= current() {
        println!("You're on the latest version ({}).", current());
        return Ok(());
    }

    let name = asset_name();
    let find = |wanted: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name == wanted)
            .map(|a| a.browser_download_url.clone())
    };
    let binary_url = find(&name).with_context(|| {
        format!(
            "release {} has no build for this platform ({name})",
            release.tag_name
        )
    })?;
    let checksum_url = find(&format!("{name}.sha256"))
        .with_context(|| format!("release {} has no checksum for {name}", release.tag_name))?;

    println!("Updating Envault CLI {} → {latest}…", current());
    let client = http()?;
    let expected = client
        .get(checksum_url)
        .send()?
        .error_for_status()?
        .text()?;
    let expected = expected
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let bytes = client
        .get(binary_url)
        .timeout(Duration::from_secs(300))
        .send()?
        .error_for_status()?
        .bytes()?;

    let actual = format!("{:x}", Sha256::digest(&bytes));
    if actual != expected {
        bail!(
            "the download's checksum doesn't match the release ({actual} ≠ {expected}); nothing was changed"
        );
    }

    let mut temp = tempfile_in_exe_dir()?;
    temp.1.write_all(&bytes)?;
    drop(temp.1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temp.0, fs::Permissions::from_mode(0o755))?;
    }
    self_replace::self_replace(&temp.0).context(
        "couldn't replace the envault binary (check you can write to where it's installed)",
    )?;
    let _ = fs::remove_file(&temp.0);

    println!("Updated to {latest}.");
    Ok(())
}

/// A temporary file next to the current executable, so the final replace is
/// a rename on the same filesystem.
fn tempfile_in_exe_dir() -> Result<(PathBuf, fs::File)> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .context("the envault binary has no parent directory")?;
    let path = dir.join(format!(".envault-update-{}", std::process::id()));
    let file =
        fs::File::create(&path).with_context(|| format!("can't write to {}", dir.display()))?;
    Ok((path, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_parse_with_or_without_a_v() {
        assert_eq!(parse_tag("v1.2.3").unwrap(), Version::new(1, 2, 3));
        assert_eq!(parse_tag("0.4.0").unwrap(), Version::new(0, 4, 0));
        assert!(parse_tag("latest").is_err());
    }

    #[test]
    fn notices_only_mention_newer_releases() {
        let newer = format!("v{}.0.0", current().major + 1);
        assert!(notice_for(&newer).unwrap().contains("envault self-update"));
        assert!(notice_for(&format!("v{}", current())).is_none());
        assert!(notice_for("v0.0.1").is_none());
        assert!(notice_for("nonsense").is_none());
    }

    #[test]
    fn the_asset_name_includes_the_target() {
        assert!(asset_name().starts_with("envault-"));
        assert!(asset_name().contains(env!("ENVAULT_TARGET")));
    }
}
