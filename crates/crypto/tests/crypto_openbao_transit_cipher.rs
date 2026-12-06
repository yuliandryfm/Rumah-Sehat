//! Test integrasi enkripsi langsung Transit dengan kunci turunan (CR-048 B48-T5, ADR-032 butir 12 bagian 1,
//! KEPUTUSAN-1351) terhadap OpenBao 2.7.2 mode dev sungguhan. Butuh Docker; tanpa Docker test ini GAGAL.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::OpenBao;
use crypto::{CryptoError, TransitCipher, TransitConfig};
use foundation::new_id;

const KEY: &str = "idp-phone";
const PHONE: &[u8] = b"+6281200000000"; // nomor sintetis

fn setup() -> OpenBao {
    let bao = OpenBao::start();
    bao.bao_ok(&["secrets", "enable", "transit"]);
    bao.bao_ok(&[
        "write",
        "-f",
        &format!("transit/keys/{KEY}"),
        "type=aes256-gcm96",
        "derived=true",
    ]);
    bao
}

fn cipher(bao: &OpenBao) -> TransitCipher {
    TransitCipher::new(
        &bao.config(),
        TransitConfig {
            mount: "transit".into(),
            key_name: KEY.into(),
        },
    )
    .unwrap()
}

// trace: ADR-032 butir 12 bagian 1 (context = intent_id), KEPUTUSAN-1351
#[tokio::test(flavor = "multi_thread")]
async fn derived_key_round_trips_only_with_the_same_context() {
    let bao = setup();
    let c = cipher(&bao);
    let intent = new_id();
    let other = new_id();

    let ct = c.encrypt(PHONE, intent.as_bytes()).await.unwrap();
    assert!(ct.ciphertext.expose().starts_with("vault:v1:"));
    assert_eq!(ct.key_version, 1);
    assert!(!ct.ciphertext.expose().contains("6281200000000"));

    let pt = c
        .decrypt(ct.ciphertext.expose(), ct.key_version, intent.as_bytes())
        .await
        .unwrap();
    assert_eq!(pt.expose().as_slice(), PHONE);

    // NEGATIF: ciphertext dipindah ke niat lain tidak terbuka (kunci turunan berbeda).
    let moved = c
        .decrypt(ct.ciphertext.expose(), ct.key_version, other.as_bytes())
        .await;
    assert!(
        matches!(moved, Err(CryptoError::KmsRejected { .. })),
        "{moved:?}"
    );

    // Dua enkripsi plaintext yang sama berbeda (nonce acak).
    let ct2 = c.encrypt(PHONE, intent.as_bytes()).await.unwrap();
    assert_ne!(ct.ciphertext.expose(), ct2.ciphertext.expose());
}

// trace: ADR-032 butir 12 bagian 1 (pemisahan hak api encrypt / worker decrypt)
#[tokio::test(flavor = "multi_thread")]
async fn encrypt_only_token_cannot_decrypt_and_decrypt_only_token_cannot_encrypt() {
    let bao = setup();
    bao.bao_stdin(
        &["policy", "write", "enc", "-"],
        &format!("path \"transit/encrypt/{KEY}\" {{ capabilities = [\"update\"] }}\n"),
    );
    bao.bao_stdin(
        &["policy", "write", "dec", "-"],
        &format!("path \"transit/decrypt/{KEY}\" {{ capabilities = [\"update\"] }}\n"),
    );
    let token = |p: &str| {
        let out = bao.bao(&[
            "token",
            "create",
            "-policy",
            p,
            "-no-default-policy",
            "-field",
            "token",
        ]);
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let mk = |t: &str| {
        TransitCipher::new(
            &bao.config_with_token(t),
            TransitConfig {
                mount: "transit".into(),
                key_name: KEY.into(),
            },
        )
        .unwrap()
    };
    let enc = mk(&token("enc"));
    let dec = mk(&token("dec"));
    let intent = new_id();
    let ct = enc.encrypt(PHONE, intent.as_bytes()).await.unwrap();
    assert!(matches!(
        enc.decrypt(ct.ciphertext.expose(), 1, intent.as_bytes())
            .await,
        Err(CryptoError::KmsRejected { status: 403 })
    ));
    assert!(matches!(
        dec.encrypt(PHONE, intent.as_bytes()).await,
        Err(CryptoError::KmsRejected { status: 403 })
    ));
    let pt = dec
        .decrypt(ct.ciphertext.expose(), 1, intent.as_bytes())
        .await
        .unwrap();
    assert_eq!(pt.expose().as_slice(), PHONE);
}
