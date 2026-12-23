use std::io;
use std::process::Stdio;

pub const DOWNLOADS: &str = "https://github.com/novakr12/reticle/releases/latest";
const LATEST: &str = "https://api.github.com/repos/novakr12/reticle/releases/latest";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UpdateCheck {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(String),
    Failed(String),
}

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
}

fn parse_version(raw: &str) -> Option<[u64; 3]> {
    let trimmed = raw.strip_prefix('v').unwrap_or(raw);
    let mut parts = trimmed.split('.');
    let mut out = [0u64; 3];
    for slot in &mut out {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

fn compare(current: &str, answer: &[u8]) -> Option<UpdateCheck> {
    let release: Release = serde_json::from_slice(answer).ok()?;
    let have = parse_version(current)?;
    let latest = parse_version(&release.tag_name)?;
    if latest > have {
        Some(UpdateCheck::Available(format!(
            "{}.{}.{}",
            latest[0], latest[1], latest[2]
        )))
    } else {
        Some(UpdateCheck::UpToDate)
    }
}

async fn fetch_latest() -> io::Result<Vec<u8>> {
    let mut command = tokio::process::Command::new("curl");
    command
        .args([
            "--fail",
            "--silent",
            "--max-time",
            "10",
            "--max-filesize",
            "1000000",
            "--proto",
            "=https",
            "--user-agent",
            "reticle",
            "--header",
            "Accept: application/vnd.github+json",
            LATEST,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);
    let output = command.output().await?;
    if !output.status.success() {
        return Err(io::Error::other("curl failed"));
    }
    Ok(output.stdout)
}

pub async fn check(current: &str) -> UpdateCheck {
    match fetch_latest().await {
        Ok(answer) => compare(current, &answer)
            .unwrap_or_else(|| UpdateCheck::Failed("Couldn't check for updates.".to_string())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            UpdateCheck::Failed("Install curl to check for updates.".to_string())
        }
        Err(_) => UpdateCheck::Failed("Couldn't check for updates.".to_string()),
    }
}

pub fn open_downloads() -> io::Result<()> {
    let program = if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(DOWNLOADS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_higher_version_counts_as_an_update() {
        let current = "0.1.9";
        assert_eq!(
            compare(current, br#"{"tag_name": "v0.1.10"}"#),
            Some(UpdateCheck::Available("0.1.10".to_string()))
        );
        assert_eq!(
            compare(current, br#"{"tag_name": "v0.1.9"}"#),
            Some(UpdateCheck::UpToDate)
        );
        assert_eq!(
            compare(current, br#"{"tag_name": "v0.1.8"}"#),
            Some(UpdateCheck::UpToDate)
        );
        assert_eq!(
            compare(current, br#"{"tag_name": "v1.0.0"}"#),
            Some(UpdateCheck::Available("1.0.0".to_string()))
        );
        assert_eq!(compare(current, b"not json"), None);
        assert_eq!(compare(current, br#"{"tag_name": "nightly"}"#), None);
        assert_eq!(compare(current, br#"{"tag_name": "v0.2"}"#), None);
        assert_eq!(compare(current, br#"{"tag_name": "v0.2.0-beta"}"#), None);
    }
}
