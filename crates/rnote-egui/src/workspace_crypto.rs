use anyhow::{Result, anyhow, ensure};
use chacha20poly1305::{AeadInOut, KeyInit, XChaCha20Poly1305, XNonce, aead::Generate};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"RNOTE-E1";
pub type Secret = Zeroizing<[u8; 32]>;

pub fn parse(input: &str) -> Result<Secret> {
    ensure!(
        input.len() == 64 && input.bytes().all(|b| b.is_ascii_hexdigit()),
        "Enter the 64 hexadecimal digits of your document key"
    );
    let mut key = Zeroizing::new([0; 32]);
    for (i, b) in key.iter_mut().enumerate() {
        *b = u8::from_str_radix(&input[2 * i..2 * i + 2], 16)?
    }
    Ok(key)
}
fn context(path: &str, rev: u64) -> Vec<u8> {
    [MAGIC.as_slice(), &rev.to_be_bytes(), path.as_bytes()].concat()
}
pub fn seal(key: &Secret, path: &str, rev: u64, mut bytes: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(bytes.len() <= 128 << 20, "Document exceeds 128 MiB");
    let nonce = XNonce::generate();
    let cipher = XChaCha20Poly1305::new((&**key).into());
    cipher
        .encrypt_in_place(&nonce, &context(path, rev), &mut bytes)
        .map_err(|_| anyhow!("Encryption failed"))?;
    bytes.extend_from_slice(&nonce);
    bytes.splice(..0, MAGIC.iter().copied());
    Ok(bytes)
}
pub fn open(key: &Secret, path: &str, rev: u64, mut bytes: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(
        bytes.starts_with(MAGIC) && bytes.len() > 48,
        "Expected an encrypted snapshot"
    );
    let nonce = XNonce::try_from(&bytes[bytes.len() - 24..])?;
    bytes.truncate(bytes.len() - 24);
    bytes.drain(..8);
    XChaCha20Poly1305::new((&**key).into())
        .decrypt_in_place(&nonce, &context(path, rev), &mut bytes)
        .map_err(|_| anyhow!("Wrong document key or changed snapshot"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_round_trips() {
        let key = parse(&"ab".repeat(32)).unwrap();
        for i in 1..=128u64 {
            let path = format!("Équipe/{i}.rnote");
            let data = (0..i)
                .flat_map(|_| XNonce::generate().to_vec())
                .collect::<Vec<_>>();
            let a = seal(&key, &path, i, data.clone()).unwrap();
            let b = seal(&key, &path, i, data.clone()).unwrap();
            assert_ne!(a, b);
            let mut changed = a.clone();
            changed[8] ^= 1;
            assert!(open(&key, &path, i, changed).is_err());
            assert!(open(&key, &path, i + 1, b).is_err());
            assert!(open(&key, "other.rnote", i, a.clone()).is_err());
            assert!(open(&parse(&"cd".repeat(32)).unwrap(), &path, i, a.clone()).is_err());
            assert_eq!(open(&key, &path, i, a).unwrap(), data);
        }
    }
}
