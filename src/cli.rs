use std::fmt;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::{Mutex, Semaphore};

#[derive(Debug, Clone)]
pub enum CliError {
    NotFound(String),
    Auth(String),
    Timeout,
    Failed(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CliError::NotFound(m) => write!(f, "not found: {m}"),
            CliError::Auth(m) => write!(f, "proton session unavailable: {m}"),
            CliError::Timeout => write!(f, "pass-cli timed out"),
            CliError::Failed(m) => write!(f, "pass-cli failed: {m}"),
        }
    }
}

impl std::error::Error for CliError {}

const AUTH_PATTERNS: &[&str] = &[
    "requires an authenticated client",
    "session has been invalidated",
    "please log in again",
];

const NOT_FOUND_PATTERNS: &[&str] = &["not found", "could not find", "does not exist"];

impl CliError {
    fn from_stderr(stderr: &str) -> Self {
        let msg = summarize(stderr);
        let hay = stderr.to_lowercase();
        if AUTH_PATTERNS.iter().any(|p| hay.contains(p)) {
            CliError::Auth(msg)
        } else if NOT_FOUND_PATTERNS.iter().any(|p| hay.contains(p)) {
            CliError::NotFound(msg)
        } else {
            CliError::Failed(msg)
        }
    }
}

fn summarize(stderr: &str) -> String {
    let mut s = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    if s.len() > 300 {
        let mut cut = 300;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push('…');
    }
    if s.is_empty() {
        s = "no error output".to_string();
    }
    s
}

pub struct PassCli {
    path: String,
    timeout: Duration,
    sem: Semaphore,
    login_lock: Mutex<()>,
    login_gen: AtomicU64,
}

impl PassCli {
    pub fn new(path: String, timeout: Duration, concurrency: usize) -> Self {
        PassCli {
            path,
            timeout,
            sem: Semaphore::new(concurrency),
            login_lock: Mutex::new(()),
            login_gen: AtomicU64::new(0),
        }
    }

    async fn run(&self, args: &[&str]) -> Result<Vec<u8>, CliError> {
        let _permit = self.sem.acquire().await.expect("semaphore closed");
        let child = tokio::process::Command::new(&self.path)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| CliError::Failed(format!("failed to spawn {}: {e}", self.path)))?;
        let out = tokio::time::timeout(self.timeout, child.wait_with_output())
            .await
            .map_err(|_| CliError::Timeout)?
            .map_err(|e| CliError::Failed(format!("pass-cli i/o error: {e}")))?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(CliError::from_stderr(&String::from_utf8_lossy(&out.stderr)))
        }
    }

    pub async fn login(&self) -> Result<(), CliError> {
        self.require_pat()?;
        let _guard = self.login_lock.lock().await;
        self.run(&["login"]).await?;
        self.login_gen.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn require_pat(&self) -> Result<(), CliError> {
        const PAT_ENV: &str = "PROTON_PASS_PERSONAL_ACCESS_TOKEN";
        if std::env::var_os(PAT_ENV).is_none_or(|v| v.is_empty()) {
            return Err(CliError::Auth(format!(
                "{PAT_ENV} is not set; cannot establish a session"
            )));
        }
        Ok(())
    }

    async fn recover_auth(&self, seen_gen: u64) -> Result<(), CliError> {
        self.require_pat()?;
        let _guard = self.login_lock.lock().await;
        if self.login_gen.load(Ordering::SeqCst) != seen_gen {
            return Ok(());
        }
        self.run(&["login"]).await?;
        self.login_gen.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn authed(&self, args: &[&str]) -> Result<Vec<u8>, CliError> {
        let seen_gen = self.login_gen.load(Ordering::SeqCst);
        match self.run(args).await {
            Err(CliError::Auth(_)) => {
                self.recover_auth(seen_gen).await?;
                self.run(args).await
            }
            other => other,
        }
    }

    pub async fn test(&self) -> Result<(), CliError> {
        self.authed(&["test"]).await.map(|_| ())
    }

    pub async fn view_field(&self, uri: &str) -> Result<Vec<u8>, CliError> {
        let mut out = self.authed(&["item", "view", uri]).await?;
        if out.last() == Some(&b'\n') {
            out.pop();
        }
        Ok(out)
    }

    pub async fn view_item_json(&self, uri: &str) -> Result<serde_json::Value, CliError> {
        let out = self
            .authed(&["item", "view", uri, "--output", "json"])
            .await?;
        serde_json::from_slice(&out)
            .map_err(|e| CliError::Failed(format!("unparseable item JSON from pass-cli: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_stderr() {
        assert!(matches!(
            CliError::from_stderr("Error: This operation requires an authenticated client"),
            CliError::Auth(_)
        ));
        assert!(matches!(
            CliError::from_stderr(
                "Your session has been invalidated and you have been logged out automatically.\nPlease log in again with: pass login"
            ),
            CliError::Auth(_)
        ));
        assert!(matches!(
            CliError::from_stderr("Error finding item: Item not found"),
            CliError::NotFound(_)
        ));
        assert!(matches!(
            CliError::from_stderr("Could not find item with name db"),
            CliError::NotFound(_)
        ));
        assert!(matches!(
            CliError::from_stderr("Field does not exist: nope"),
            CliError::NotFound(_)
        ));
        assert!(matches!(
            CliError::from_stderr("error sending request for url"),
            CliError::Failed(_)
        ));
    }

    #[test]
    fn summarize_collapses_and_caps() {
        assert_eq!(summarize("a\n\n  b  \n"), "a; b");
        assert_eq!(summarize(""), "no error output");
        let long = summarize(&"x".repeat(500));
        assert!(long.chars().count() <= 301);
        assert!(long.ends_with('…'));
    }
}
