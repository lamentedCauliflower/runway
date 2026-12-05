//! `RUNWAY_API_DECLARED_FILE`: the JSON file that declares the host's Admins,
//! read at every start and reconciled by `runway-api` (ADR 0013). The file names
//! credentials, never values; each password comes from
//! `$CREDENTIALS_DIRECTORY/<ID>`, as systemd's `LoadCredential` hands it over.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use runway_storage::declared::DeclaredAdmin;
use serde::Deserialize;

const SETTING: &str = "RUNWAY_API_DECLARED_FILE";
const CREDENTIALS_DIRECTORY: &str = "CREDENTIALS_DIRECTORY";

/// The file's shape. Both members are required and unknown members are refused,
/// so a mistyped declaration never passes for an empty one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    admins: BTreeMap<String, DeclaredAdminEntry>,
    clients: BTreeMap<String, DeclaredClient>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclaredAdminEntry {
    #[serde(rename = "passwordCredential")]
    password_credential: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclaredClient {
    #[serde(rename = "keyCredentials")]
    key_credentials: Vec<String>,
}

/// Read and validate the file, and resolve every declared Admin's password.
pub fn load(path: &Path) -> Result<Vec<DeclaredAdmin>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("{SETTING}: reading the file {}", path.display()))?;
    let declaration: Declaration = serde_json::from_str(&text)
        .with_context(|| format!("{SETTING}: parsing the file {}", path.display()))?;
    // This ticket parses the Clients but does not reconcile them yet; their
    // names and credential IDs are still checked so a bad declaration fails
    // before anything is written.
    for (name, client) in &declaration.clients {
        if !valid_client_name(name) {
            bail!(
                "{SETTING}: the Client name {name:?} is invalid: use one lower-case letter, \
                 then up to 62 of a-z, 0-9, '_' or '-'"
            );
        }
        for id in &client.key_credentials {
            validate_credential(id, &format!("the Client {name:?}"))?;
        }
    }

    let credentials = std::env::var_os(CREDENTIALS_DIRECTORY)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    declaration
        .admins
        .into_iter()
        .map(|(login, entry)| {
            let id = entry.password_credential;
            if !valid_login(&login) {
                bail!(
                    "{SETTING}: the Admin login {login:?} of the credential {id:?} is invalid: \
                     use one lower-case letter, then up to 62 of a-z, 0-9, '.', '_' or '-'"
                );
            }
            validate_credential(&id, &format!("the Admin {login:?}"))?;
            let password = read_password(credentials.as_deref(), &id, &login)?;
            Ok(DeclaredAdmin { login, password })
        })
        .collect()
}

/// A credential ID is one path component under `CREDENTIALS_DIRECTORY`.
fn validate_credential(id: &str, who: &str) -> Result<()> {
    if id.is_empty() || id.contains('/') || id == "." || id == ".." {
        bail!("{SETTING}: the credential ID {id:?} for {who} is not a single path component");
    }
    Ok(())
}

fn read_password(directory: Option<&Path>, id: &str, login: &str) -> Result<String> {
    let Some(directory) = directory else {
        bail!(
            "{SETTING}: the Admin {login:?} needs the credential {id:?}, but \
             {CREDENTIALS_DIRECTORY} is not set"
        );
    };
    let path = directory.join(id);
    let bytes = std::fs::read(&path).with_context(|| {
        format!(
            "{SETTING}: reading the credential {id:?} for the Admin {login:?} at {}",
            path.display()
        )
    })?;
    let password = String::from_utf8(strip_one_newline(bytes)).with_context(|| {
        format!("{SETTING}: the credential {id:?} for the Admin {login:?} is not UTF-8")
    })?;
    if password.is_empty() {
        bail!("{SETTING}: the credential {id:?} for the Admin {login:?} is an empty password");
    }
    Ok(password)
}

/// A credential file usually ends in a newline, which is not part of its value;
/// exactly one `\n` or `\r\n` is removed.
fn strip_one_newline(mut bytes: Vec<u8>) -> Vec<u8> {
    if bytes.ends_with(b"\r\n") {
        bytes.truncate(bytes.len() - 2);
    } else if bytes.ends_with(b"\n") {
        bytes.pop();
    }
    bytes
}

/// The `login_name` domain of 0008: one lower-case ASCII letter, then up to 62
/// of `a-z`, `0-9`, `.`, `_` or `-`.
fn valid_login(login: &str) -> bool {
    let mut chars = login.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && login.len() <= 63
        && chars
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// The `client_name` domain of 0009: one lower-case ASCII letter, then up to 62
/// of `a-z`, `0-9`, `_` or `-`.
fn valid_client_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && name.len() <= 63
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_match_the_login_name_domain() {
        assert!(valid_login("alice"));
        assert!(valid_login("a.b_c-d0"));
        assert!(valid_login(&format!("a{}", "a".repeat(62))));
        assert!(!valid_login(""));
        assert!(!valid_login("Alice"));
        assert!(!valid_login("0alice"));
        assert!(!valid_login(&format!("a{}", "a".repeat(63))));
        assert!(!valid_login("alice/bob"));
    }

    #[test]
    fn client_names_match_the_client_name_domain() {
        assert!(valid_client_name("frontend"));
        assert!(valid_client_name("a_b-c0"));
        assert!(valid_client_name(&format!("a{}", "a".repeat(62))));
        assert!(!valid_client_name(""));
        assert!(!valid_client_name("Frontend"));
        assert!(!valid_client_name("front.end"));
        assert!(!valid_client_name(&format!("a{}", "a".repeat(63))));
    }

    #[test]
    fn a_credential_id_is_one_path_component() {
        for id in ["admin-password.alice", ".hidden", "..hidden"] {
            validate_credential(id, "the Admin \"alice\"").expect(id);
        }
        for id in ["", ".", "..", "admin/password"] {
            assert!(
                validate_credential(id, "the Admin \"alice\"").is_err(),
                "{id:?} is not a single path component"
            );
        }
    }

    #[test]
    fn exactly_one_trailing_newline_is_removed() {
        assert_eq!(strip_one_newline(b"password".to_vec()), b"password");
        assert_eq!(strip_one_newline(b"password\n".to_vec()), b"password");
        assert_eq!(strip_one_newline(b"password\r\n".to_vec()), b"password");
        assert_eq!(strip_one_newline(b"password\n\n".to_vec()), b"password\n");
        assert_eq!(strip_one_newline(b"\n".to_vec()), b"");
    }
}
