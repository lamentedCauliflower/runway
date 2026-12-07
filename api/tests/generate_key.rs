//! `runway-api`'s subcommands: `generate-key` prints one fresh API key on
//! stdout, and a wrong invocation, of either subcommand, prints a usage error.

use std::process::Stdio;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tokio::process::Command;

/// The real binary with a clean environment: a usage error needs no settings.
fn command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_runway-api"));
    command.env_clear().env("RUST_LOG", "warn");
    command
}

async fn run(args: &[&str]) -> std::process::Output {
    command()
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .expect("the runway-api binary starts")
}

#[tokio::test]
async fn generate_key_prints_one_fresh_key_without_settings() {
    let first = run(&["generate-key"]).await;
    assert!(
        first.status.success(),
        "generate-key exits 0: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let stdout = String::from_utf8(first.stdout).expect("generate-key prints UTF-8");
    let key = stdout
        .strip_suffix('\n')
        .expect("generate-key ends its one line with a newline");
    assert!(
        !key.contains('\n'),
        "generate-key prints exactly one line: {stdout:?}"
    );
    assert_eq!(key.len(), 43, "the key is 43 characters: {key:?}");
    assert!(
        key.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "the key is base64url: {key:?}"
    );
    let bytes = URL_SAFE_NO_PAD
        .decode(key)
        .expect("the key decodes as base64url without padding");
    assert_eq!(bytes.len(), 32, "the key is 32 random bytes");

    let second = run(&["generate-key"]).await;
    assert!(second.status.success(), "the second generate-key exits 0");
    assert_ne!(
        String::from_utf8(second.stdout).expect("generate-key prints UTF-8"),
        stdout,
        "two runs print different keys"
    );
}

#[tokio::test]
async fn generate_key_with_an_extra_argument_is_a_usage_error() {
    let output = run(&["generate-key", "extra"]).await;
    assert!(!output.status.success(), "an extra argument exits non-zero");
    assert!(
        output.stdout.is_empty(),
        "a usage error prints nothing on stdout: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .to_lowercase()
            .contains("usage: runway-api generate-key"),
        "a usage error names the usage on stderr: {stderr:?}"
    );
}

#[tokio::test]
async fn create_admin_without_a_login_is_a_usage_error() {
    let output = run(&["create-admin"]).await;
    assert!(!output.status.success(), "a missing login exits non-zero");
    assert!(
        output.stdout.is_empty(),
        "a usage error prints nothing on stdout: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .to_lowercase()
            .contains("usage: runway-api create-admin"),
        "a usage error names the usage on stderr: {stderr:?}"
    );
}
