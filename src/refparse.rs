use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TotpMode {
    Code,
    Uri,
}

#[derive(Debug)]
pub struct SecretRef {
    vault: String,
    item: String,
    field: Option<String>,
    totp: Option<TotpMode>,
}

impl SecretRef {
    pub fn new(
        vault: String,
        item: String,
        field: Option<String>,
        totp: Option<&str>,
    ) -> Result<Self, String> {
        check_component("vault", &vault)?;
        check_component("item", &item)?;
        if let Some(f) = &field {
            check_component("field", f)?;
        }
        let totp = match totp {
            None => None,
            Some("code") => Some(TotpMode::Code),
            Some("uri") => Some(TotpMode::Uri),
            Some(other) => {
                return Err(format!(
                    "invalid totp mode {other:?}: expected \"code\" or \"uri\""
                ));
            }
        };
        if totp.is_some() && field.is_none() {
            return Err("totp mode requires a field".to_string());
        }
        Ok(SecretRef {
            vault,
            item,
            field,
            totp,
        })
    }

    pub fn pass_uri(&self) -> String {
        let mut uri = format!("pass://{}/{}", enc(&self.vault), enc(&self.item));
        if let Some(f) = &self.field {
            uri.push('/');
            uri.push_str(&enc(f));
        }
        match self.totp {
            Some(TotpMode::Code) => uri.push_str("?totp=code"),
            Some(TotpMode::Uri) => uri.push_str("?totp=uri"),
            None => {}
        }
        uri
    }
}

fn enc(s: &str) -> String {
    utf8_percent_encode(s, COMPONENT).to_string()
}

fn check_component(label: &str, s: &str) -> Result<(), String> {
    if s.is_empty() {
        return Err(format!("{label} must not be empty"));
    }
    if s.len() > 512 {
        return Err(format!("{label} exceeds 512 bytes"));
    }
    if s.chars().any(char::is_control) {
        return Err(format!("{label} contains control characters"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(
        vault: &str,
        item: &str,
        field: Option<&str>,
        totp: Option<&str>,
    ) -> Result<String, String> {
        SecretRef::new(
            vault.to_string(),
            item.to_string(),
            field.map(str::to_string),
            totp,
        )
        .map(|r| r.pass_uri())
    }

    #[test]
    fn plain_field_ref() {
        assert_eq!(
            make("Vault", "db", Some("password"), None).unwrap(),
            "pass://Vault/db/password"
        );
    }

    #[test]
    fn item_ref_without_field() {
        assert_eq!(make("Vault", "db", None, None).unwrap(), "pass://Vault/db");
    }

    #[test]
    fn spaces_and_specials_are_encoded() {
        assert_eq!(
            make("My Vault", "spaced item", Some("api key"), None).unwrap(),
            "pass://My%20Vault/spaced%20item/api%20key"
        );
        assert_eq!(
            make("V", "a/b", Some("x?y"), None).unwrap(),
            "pass://V/a%2Fb/x%3Fy"
        );
    }

    #[test]
    fn totp_modes() {
        assert_eq!(
            make("V", "i", Some("totp"), Some("code")).unwrap(),
            "pass://V/i/totp?totp=code"
        );
        assert_eq!(
            make("V", "i", Some("totp"), Some("uri")).unwrap(),
            "pass://V/i/totp?totp=uri"
        );
        assert!(make("V", "i", Some("totp"), Some("nope")).is_err());
        assert!(make("V", "i", None, Some("code")).is_err());
    }

    #[test]
    fn rejects_bad_components() {
        assert!(make("", "i", None, None).is_err());
        assert!(make("V", "", None, None).is_err());
        assert!(make("V", "i", Some(""), None).is_err());
        assert!(make("V", "i\n", None, None).is_err());
        assert!(make(&"x".repeat(513), "i", None, None).is_err());
    }
}
