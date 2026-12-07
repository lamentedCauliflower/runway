//! `RUNWAY_API_DECLARED_FILE`: the JSON file that declares the host's Admins,
//! Clients and API keys, read at every start and reconciled by `runway-api`
//! (ADR 0013). The file names credentials, never values; each password or key
//! comes from `$CREDENTIALS_DIRECTORY/<ID>`, as systemd's `LoadCredential`
//! hands it over.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use runway_storage::declared::{DeclaredAdmin, DeclaredApiKey, DeclaredClient};
use secrecy::SecretString;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const SETTING: &str = "RUNWAY_API_DECLARED_FILE";
const CREDENTIALS_DIRECTORY: &str = "CREDENTIALS_DIRECTORY";

/// A key of the format `runway-api` issues: 32 random bytes as 43 characters
/// of URL-safe base64 without padding.
const KEY_LENGTH: usize = 43;
const KEY_BYTES: usize = 32;

/// The file's shape. Both members are required and unknown members are refused,
/// so a mistyped declaration never passes for an empty one.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Declaration {
    admins: BTreeMap<String, DeclaredAdminEntry>,
    clients: BTreeMap<String, DeclaredClientEntry>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct DeclaredAdminEntry {
    #[serde(rename = "passwordCredential")]
    password_credential: String,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct DeclaredClientEntry {
    #[serde(rename = "keyCredentials")]
    key_credentials: Vec<String>,
}

/// The records the file declares, every secret resolved.
#[derive(Debug)]
pub struct Declared {
    pub admins: Vec<DeclaredAdmin>,
    pub clients: Vec<DeclaredClient>,
}

/// Read and validate the file, and resolve every declared password and key.
pub fn load(path: &Path) -> Result<Declared> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("{SETTING}: reading the file {}", path.display()))?;
    let declaration: Declaration = serde_json::from_str(&text)
        .with_context(|| format!("{SETTING}: parsing the file {}", path.display()))?;
    let credentials = std::env::var_os(CREDENTIALS_DIRECTORY)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);

    let admins = declaration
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
        .collect::<Result<Vec<_>>>()?;

    let clients = declaration
        .clients
        .into_iter()
        .map(|(name, entry)| {
            if !valid_client_name(&name) {
                bail!(
                    "{SETTING}: the Client name {name:?} is invalid: use one lower-case letter, \
                     then up to 62 of a-z, 0-9, '_' or '-'"
                );
            }
            let keys = entry
                .key_credentials
                .into_iter()
                .map(|id| {
                    validate_credential(&id, &format!("the Client {name:?}"))?;
                    let key = read_key(credentials.as_deref(), &id, &name)?;
                    Ok(DeclaredApiKey {
                        prefix: key[..8].to_string(),
                        hash: Sha256::digest(key.as_bytes()).to_vec(),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(DeclaredClient { name, keys })
        })
        .collect::<Result<Vec<_>>>()?;

    let mut seen: HashSet<&[u8]> = HashSet::new();
    for key in clients.iter().flat_map(|client| &client.keys) {
        if !seen.insert(&key.hash) {
            bail!("{SETTING}: the API key {} is declared twice", key.prefix);
        }
    }

    Ok(Declared { admins, clients })
}

/// A credential ID is one path component under `CREDENTIALS_DIRECTORY`.
fn validate_credential(id: &str, who: &str) -> Result<()> {
    if id.is_empty() || id.contains('/') || id == "." || id == ".." {
        bail!("{SETTING}: the credential ID {id:?} for {who} is not a single path component");
    }
    Ok(())
}

fn read_password(directory: Option<&Path>, id: &str, login: &str) -> Result<SecretString> {
    let bytes = read_credential(directory, id, &format!("the Admin {login:?}"))?;
    let password = String::from_utf8(bytes).with_context(|| {
        format!("{SETTING}: the credential {id:?} for the Admin {login:?} is not UTF-8")
    })?;
    if password.is_empty() {
        bail!("{SETTING}: the credential {id:?} for the Admin {login:?} is an empty password");
    }
    Ok(SecretString::from(password))
}

fn read_key(directory: Option<&Path>, id: &str, client: &str) -> Result<String> {
    let bytes = read_credential(directory, id, &format!("the Client {client:?}"))?;
    let key = String::from_utf8(bytes).with_context(|| {
        format!("{SETTING}: the credential {id:?} for the Client {client:?} is not UTF-8")
    })?;
    if !valid_key(&key) {
        bail!(
            "{SETTING}: the credential {id:?} for the Client {client:?} does not hold a valid \
             API key: use {KEY_LENGTH} characters of base64url without padding, {KEY_BYTES} bytes"
        );
    }
    Ok(key)
}

/// The value of one credential file, without the newline a file usually ends
/// in.
fn read_credential(directory: Option<&Path>, id: &str, who: &str) -> Result<Vec<u8>> {
    let Some(directory) = directory else {
        bail!(
            "{SETTING}: {who} needs the credential {id:?}, but {CREDENTIALS_DIRECTORY} is not set"
        );
    };
    let path = directory.join(id);
    let bytes = std::fs::read(&path).with_context(|| {
        format!(
            "{SETTING}: reading the credential {id:?} for {who} at {}",
            path.display()
        )
    })?;
    Ok(strip_one_newline(bytes))
}

fn valid_key(key: &str) -> bool {
    key.len() == KEY_LENGTH
        && URL_SAFE_NO_PAD
            .decode(key)
            .is_ok_and(|bytes| bytes.len() == KEY_BYTES)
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
    fn a_key_is_43_base64url_characters_of_32_bytes() {
        // 32 zero bytes, canonical base64url without padding.
        let valid = "A".repeat(43);
        assert!(valid_key(&valid));
        assert!(!valid_key(&valid[..42]));
        assert!(!valid_key(&format!("{valid}A")));
        assert!(!valid_key(&format!("{}+", &valid[..42])));
        assert!(!valid_key(&format!("{}/", &valid[..42])));
        assert!(!valid_key(&format!("{}=", &valid[..42])));
        // The last character carries two bits a 32-byte payload never sets.
        assert!(!valid_key(&format!("{}B", &valid[..42])));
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
