use laravel::model::model;
use laravel::time::Timestamp;
use ssh_key::public::KeyData;
use ssh_key::{HashAlg, PublicKey};

/// A public key the user signs in to SFTP with.
#[model]
pub struct SshKey {
    pub id: u64,
    pub user_id: u64,
    pub name: String,
    pub fingerprint: String,
    pub public_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A public key that passed our checks, in canonical OpenSSH form without its comment.
#[derive(Debug)]
pub struct ParsedKey {
    pub public_key: String,
    pub fingerprint: String,
}

impl SshKey {
    /// Parses a key in OpenSSH `authorized_keys` form (`ssh-ed25519 AAAA… comment`).
    pub fn parse(input: &str) -> Result<ParsedKey, &'static str> {
        let mut key = PublicKey::from_openssh(input.trim()).map_err(|_| "That isn't a valid OpenSSH public key.")?;

        match key.key_data() {
            KeyData::Dsa(_) => return Err("DSA keys are not supported."),
            KeyData::Rsa(rsa) if rsa_bits(rsa) < 2048 => return Err("RSA keys must be at least 2048 bits."),
            KeyData::Other(_) => return Err("That key type is not supported."),
            _ => {}
        }

        key.set_comment("");
        let public_key = key.to_openssh().map_err(|_| "That isn't a valid OpenSSH public key.")?;

        Ok(ParsedKey {
            public_key,
            fingerprint: fingerprint(&key),
        })
    }
}

/// The fingerprint SFTP logins are matched on.
pub fn fingerprint(key: &PublicKey) -> String {
    let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();

    fingerprint.trim_start_matches("SHA256:").to_owned()
}

fn rsa_bits(rsa: &ssh_key::public::RsaPublicKey) -> usize {
    let modulus = rsa.n.as_positive_bytes().unwrap_or_default();
    let leading_zeros = modulus.first().map_or(0, |byte| byte.leading_zeros() as usize);

    (modulus.len() * 8).saturating_sub(leading_zeros)
}
