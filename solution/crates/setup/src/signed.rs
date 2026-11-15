//! Signed, expiring values for dialog `state` and button `context`. Mattermost hands them back
//! unchanged, so a dialog submission can only finish what this service started, for the person
//! it was opened for.

use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;

/// Dialogs and buttons stay valid this long (a setup card button: as long as the card lives).
pub const DIALOG_SECS: u64 = 30 * 60;

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn mac(key: &[u8], data: &str) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    m.update(data.as_bytes());
    hex::encode(m.finalize().into_bytes())
}

/// `value` plus an expiry `exp` (unix seconds; 0 = never), encoded and signed.
pub fn sign(key: &[u8], mut value: Value, valid_secs: u64) -> String {
    value["exp"] = Value::from(if valid_secs == 0 { 0 } else { now() + valid_secs });
    let data = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string());
    format!("{data}.{}", mac(key, &data))
}

/// The value, if the signature holds and it hasn't expired.
pub fn verify(key: &[u8], signed: &str) -> Option<Value> {
    let (data, sig) = signed.rsplit_once('.')?;
    let expected = mac(key, data);
    // Constant-time comparison.
    if expected.len() != sig.len() || expected.bytes().zip(sig.bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)) != 0 {
        return None;
    }
    let value: Value = serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(data).ok()?).ok()?;
    let exp = value["exp"].as_u64().unwrap_or(0);
    (exp == 0 || exp >= now()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signed_values_round_trip_and_tampering_fails() {
        let s = sign(b"k", json!({ "a": "edit", "u": "lee" }), 60);
        assert_eq!(verify(b"k", &s).unwrap()["a"], "edit");
        assert!(verify(b"other", &s).is_none());
        let (data, sig) = s.rsplit_once('.').unwrap();
        let forged = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json!({ "a": "edit", "u": "mallory", "exp": 0 }).to_string());
        assert!(verify(b"k", &format!("{forged}.{sig}")).is_none());
        assert!(verify(b"k", &format!("{data}.00")).is_none());
    }

    #[test]
    fn expired_values_fail() {
        let mut v = json!({ "a": "edit" });
        v["exp"] = json!(1);
        let data = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
        let s = format!("{data}.{}", mac(b"k", &data));
        assert!(verify(b"k", &s).is_none());
    }
}
