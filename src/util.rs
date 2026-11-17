//! Utility functions, ported from core/util.py.

use base64::Engine;
use md5::Digest;
use sha2::Sha256;

/// md5 hex digest of a string (core/util.py md5).
pub fn md5_str(code: &str) -> String {
    let mut h = md5::Md5::new();
    h.update(code.as_bytes());
    hex::encode(h.finalize())
}

/// sha256 hex digest (used by api_user token).
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

/// sha256 digest bytes (used by game login token, before b64).
pub fn sha256_digest(data: &[u8]) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().to_vec()
}

pub fn md5_digest(data: &[u8]) -> Vec<u8> {
    let mut h = md5::Md5::new();
    h.update(data);
    h.finalize().to_vec()
}

/// MD5 of a file's content, streamed (core/util.py get_file_md5).
pub fn file_md5(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = md5::Md5::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Timestamp of local midnight today, in seconds (core/util.py get_today_timestamp).
pub fn get_today_timestamp() -> i64 {
    let now = chrono::Local::now();
    let date = now.date_naive();
    // Naive local midnight → unix timestamp using local offset of "now".
    // (Around DST transitions this matches mktime-of-today closely enough,
    //  and neither CN nor typical deploy timezones have DST.)
    let midnight = date.and_hms_opt(0, 0, 0).unwrap();
    let offset = now.offset().fix();
    midnight.and_utc().timestamp() - offset.local_minus_utc() as i64
}

use chrono::Offset;

/// Parse a version string like "v2.12.1.23" into integer components (core/util.py parse_version).
pub fn parse_version(s: &str) -> Vec<i64> {
    let s_number: String = s
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    s_number
        .split('.')
        .filter(|x| !x.is_empty())
        .filter_map(|x| x.parse::<i64>().ok())
        .collect()
}

/// Compare two parsed versions: returns Ordering.
pub fn version_cmp(a: &[i64], b: &[i64]) -> std::cmp::Ordering {
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => continue,
            o => return o,
        }
    }
    std::cmp::Ordering::Equal
}

/// Join path parts with a separator (core/util.py join_path).
pub fn join_path(parts: &[&str], sep: &str, start_sep: bool, end_sep: bool) -> String {
    let trimmed: Vec<&str> = parts
        .iter()
        .map(|p| p.trim_matches(|c: char| sep.contains(c)))
        .collect();
    let joined = trimmed.join(sep);
    let mut path = joined;
    if path.is_empty() {
        return if start_sep || end_sep {
            sep.to_string()
        } else {
            String::new()
        };
    }
    if start_sep {
        path = format!("{sep}{path}");
    }
    if end_sep {
        path = format!("{path}{sep}");
    }
    path
}

/// Nginx secure link md5 (core/util.py secure_link_md5).
pub fn secure_link_md5(plaintext: &str) -> String {
    let digest = md5_digest(plaintext.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

pub fn b64_encode(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

pub fn b64_decode(data: &str) -> Result<Vec<u8>, base64::DecodeError> {
    base64::engine::general_purpose::STANDARD.decode(data)
}

// ---- AES-GCM-128 (core/util.py aes_gcm_128_encrypt/decrypt) ----

pub struct AesGcmResult {
    pub iv: [u8; 12],
    pub ciphertext: Vec<u8>,
    pub tag: [u8; 16],
}

pub fn aes_gcm_128_encrypt(key: &[u8], plaintext: &[u8], associated_data: &[u8]) -> AesGcmResult {
    use aes_gcm::aead::Aead;
    use aes_gcm::{Aes128Gcm, KeyInit, Nonce};

    let cipher = Aes128Gcm::new_from_slice(&key[..16]).expect("key must be 16 bytes");
    let iv_bytes = rand_bytes(12);
    let nonce = Nonce::from_slice(&iv_bytes[..12]);
    let ct_with_tag = cipher
        .encrypt(
            nonce,
            aes_gcm::aead::Payload {
                msg: plaintext,
                aad: associated_data,
            },
        )
        .expect("encryption failure");
    let split = ct_with_tag.len() - 16;
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&ct_with_tag[split..]);
    let mut iv = [0u8; 12];
    iv.copy_from_slice(&iv_bytes);
    AesGcmResult {
        iv,
        ciphertext: ct_with_tag[..split].to_vec(),
        tag,
    }
}

pub fn aes_gcm_128_decrypt(
    key: &[u8],
    associated_data: &[u8],
    iv: &[u8],
    ciphertext: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>, String> {
    use aes_gcm::aead::Aead;
    use aes_gcm::{Aes128Gcm, KeyInit, Nonce};

    let cipher = Aes128Gcm::new_from_slice(&key[..16]).map_err(|e| e.to_string())?;
    let mut nonce_bytes = [0u8; 12];
    if iv.len() != 12 {
        return Err("iv length must be 12".into());
    }
    nonce_bytes.copy_from_slice(iv);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let mut ct_with_tag = ciphertext.to_vec();
    ct_with_tag.extend_from_slice(tag);
    cipher
        .decrypt(
            nonce,
            aes_gcm::aead::Payload {
                msg: &ct_with_tag,
                aad: associated_data,
            },
        )
        .map_err(|e| format!("aes-gcm decrypt failure: {e}"))
}

/// Fill a random pool (os urandom).
pub fn rand_bytes(n: usize) -> Vec<u8> {
    use rand::RngCore;
    let mut buf = vec![0u8; n];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    buf
}

/// Python random.randint(min, max) equivalent (inclusive).
pub fn rand_range(min: i64, max: i64) -> i64 {
    use rand::Rng;
    if max < min {
        return min;
    }
    rand::thread_rng().gen_range(min..=max)
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
