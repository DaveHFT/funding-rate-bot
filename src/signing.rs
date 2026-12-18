use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Hex-encoded HMAC-SHA256 of `payload`.
pub fn hmac_sha256_hex(secret: &str, payload: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(payload.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Bybit v5 signature: HMAC-SHA256 over `timestamp + api_key + recv_window + payload`,
/// where the payload is the JSON body for POST and the query string for GET.
pub fn sign_request(
    secret: &str,
    api_key: &str,
    recv_window: &str,
    ts: i64,
    payload: &str,
) -> String {
    let message = format!("{ts}{}{recv_window}{}", api_key.trim(), payload.trim());
    hmac_sha256_hex(secret.trim(), &message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4231_test_case_2() {
        assert_eq!(
            hmac_sha256_hex("Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn signs_in_bybit_order() {
        let body = r#"{"category":"linear"}"#;
        assert_eq!(
            sign_request("secret", "key", "20000", 1700000000000, body),
            hmac_sha256_hex("secret", &format!("1700000000000key20000{body}"))
        );
    }
}
