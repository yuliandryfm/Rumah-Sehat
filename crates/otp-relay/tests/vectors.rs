//! Vektor MAC bersama dengan provider Keycloak (KEPUTUSAN-755).
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use otp_relay::{MacFields, MacKey};

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

// trace: KEPUTUSAN-755
#[test]
fn shared_mac_vectors_match() {
    let all: Vec<std::collections::HashMap<String, String>> =
        serde_json::from_str(include_str!("../vectors/mac.json")).unwrap();
    assert_eq!(all.len(), 9);
    for v in all {
        let salt = hex(&v["salt"]);
        let mac = MacKey::new("k1", &STANDARD.encode(hex(&v["key"])))
            .unwrap()
            .sign(
                &MacFields {
                    salt: &salt,
                    challenge_id: &v["challenge_id"],
                    realm: &v["realm"],
                    account_ref: &v["account_ref"],
                    purpose: &v["purpose"],
                    recipient: &v["recipient"],
                },
                v["code"].as_bytes(),
            );
        assert_eq!(mac.to_vec(), hex(&v["mac"]));
    }
}
