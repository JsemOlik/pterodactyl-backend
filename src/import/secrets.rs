//! Reading the secrets the PHP panel encrypted with its `APP_KEY`.

use laravel::crypt::{Cipher, Encrypter};

/// The PHP panel's encrypter. Laravel PHP writes the same payloads as this framework, but `Crypt::encrypt`
/// serializes the value first, so a string comes back as `s:<length>:"<value>";`.
pub struct Secrets(Encrypter);

impl Secrets {
    pub fn new(app_key: &str) -> laravel::Result<Self> {
        Encrypter::new(app_key.trim(), Cipher::Aes256Cbc)
            .map(Self)
            .map_err(|error| laravel::Error::msg(format!("The old panel's APP_KEY isn't valid: {error}")))
    }

    /// The value, or `None` for an encrypted PHP `null`.
    pub fn decrypt(&self, payload: &str) -> Result<Option<String>, String> {
        let plain = self
            .0
            .decrypt_string(payload)
            .map_err(|_| "it couldn't be decrypted with this APP_KEY".to_owned())?;

        Ok(unserialize(&plain))
    }
}

/// A PHP-serialized string or `null`. Anything else is taken as the value itself, as `encryptString` writes it.
fn unserialize(value: &str) -> Option<String> {
    if value == "N;" {
        return None;
    }
    let serialized = value
        .strip_prefix("s:")
        .and_then(|rest| rest.split_once(':'))
        .and_then(|(length, rest)| {
            Some((
                length.parse::<usize>().ok()?,
                rest.strip_prefix('"')?.strip_suffix("\";")?,
            ))
        })
        .filter(|(length, inner)| inner.len() == *length);

    Some(serialized.map_or(value, |(_, inner)| inner).to_owned())
}

#[cfg(test)]
mod tests {
    use super::unserialize;

    #[test]
    fn php_strings_and_nulls_are_unwrapped() {
        assert_eq!(unserialize(r#"s:5:"hello";"#).as_deref(), Some("hello"));
        assert_eq!(unserialize(r#"s:7:"a";"b;c";"#).as_deref(), Some(r#"a";"b;c"#));
        assert_eq!(unserialize("N;"), None);
        assert_eq!(unserialize("plain").as_deref(), Some("plain"));
        // The length counts bytes, as PHP does.
        assert_eq!(unserialize(r#"s:2:"é";"#).as_deref(), Some("é"));
        assert_eq!(unserialize(r#"s:9:"short";"#).as_deref(), Some(r#"s:9:"short";"#));
    }
}
