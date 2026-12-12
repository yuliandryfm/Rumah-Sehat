//! ADR-030 langkah 3 (T1, CR-026, KEPUTUSAN-305): rahasia klien Keycloak `manage-users` worker IdP hanya dapat
//! dibaca identitas OpenBao `worker`. Policy sungguhan dari `infra/openbao/policies/` dimuat ke OpenBao mode dev
//! efemeral (Docker, image dari `infra/local/compose.yaml`); token per identitas dibuat dari policy itu. Tanpa
//! Docker test GAGAL (tidak dilewati).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "../../../crates/crypto/tests/common/mod.rs"]
mod bao;

use observability::EnvSource;
use rs_backend::modules::identity::api::{
    IdpRealm, IdpSecretError, IdpWorkerConfig, load_idp_credentials,
};
use std::path::Path;

const KV_PATH: &str = "rs/keycloak/korporat/idp-worker";
const SECRET: &str = "rahasia-sintetis-klien-idp-worker-0123456789";

fn policy(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../infra/openbao/policies")
        .join(format!("{name}.hcl"));
    std::fs::read_to_string(p).expect("berkas policy terbaca")
}

fn token_for(b: &bao::OpenBao, policy_name: &str) -> String {
    let out = b.bao(&[
        "token",
        "create",
        "-policy",
        policy_name,
        "-no-default-policy",
        "-field",
        "token",
    ]);
    assert!(out.status.success(), "token create gagal");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn worker_config(b: &bao::OpenBao, token: &str) -> IdpWorkerConfig {
    IdpWorkerConfig::load(&EnvSource::from_pairs([
        ("IDP_WORKER_REALMS", "korporat"),
        ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18080"),
        ("OPENBAO_ADDR", b.address.as_str()),
        ("OPENBAO_TOKEN", token),
        ("IDP_WORKER_KV_PATH_KORPORAT", KV_PATH),
    ]))
    .unwrap()
}

// trace: ADR-030 langkah 3, "policy OpenBao api ditolak membaca path rahasia"
#[tokio::test]
async fn only_the_worker_identity_can_read_the_manage_users_secret() {
    let b = bao::OpenBao::start();
    b.bao_stdin(&["policy", "write", "rs-api", "-"], &policy("rs-api"));
    b.bao_stdin(&["policy", "write", "rs-worker", "-"], &policy("rs-worker"));
    b.bao_ok(&[
        "kv",
        "put",
        "-mount=secret",
        KV_PATH,
        &format!("client_secret={SECRET}"),
    ]);
    b.bao_ok(&[
        "kv",
        "put",
        "-mount=secret",
        "ruang-sehat/blind-index/nik",
        "v1=sintetis",
    ]);

    // Identitas api: policy tidak memuat path rahasia worker → ditolak (gagal-tertutup).
    let api_token = token_for(&b, "rs-api");
    let denied = load_idp_credentials(&worker_config(&b, &api_token)).await;
    assert_eq!(denied.err(), Some(IdpSecretError::OpenBao));
    // Pembacaan langsung lewat klien KV juga ditolak (bukan sekadar field kosong).
    assert!(
        crypto::read_kv_secret(&b.config_with_token(&api_token), "secret", KV_PATH)
            .await
            .is_err()
    );
    // Policy api tetap memberi kebutuhannya sendiri (pembanding: penolakan di atas karena path, bukan token rusak).
    assert!(
        crypto::read_kv_secret(
            &b.config_with_token(&api_token),
            "secret",
            "ruang-sehat/blind-index/nik"
        )
        .await
        .is_ok()
    );

    // Identitas worker: hanya path rahasianya sendiri.
    let worker_token = token_for(&b, "rs-worker");
    let creds = load_idp_credentials(&worker_config(&b, &worker_token))
        .await
        .unwrap();
    let c = creds.get(&IdpRealm::Korporat).unwrap();
    assert_eq!(c.client_id, "rs-backend-idp-worker");
    assert_eq!(c.secret.expose(), SECRET);
    assert!(!format!("{c:?}").contains(SECRET));
    assert!(
        crypto::read_kv_secret(
            &b.config_with_token(&worker_token),
            "secret",
            "ruang-sehat/blind-index/nik"
        )
        .await
        .is_err()
    );

    // Entri tanpa field rahasia = gagal start, bukan rahasia kosong.
    b.bao_ok(&["kv", "put", "-mount=secret", KV_PATH, "lain=x"]);
    assert_eq!(
        load_idp_credentials(&worker_config(&b, &worker_token))
            .await
            .err(),
        Some(IdpSecretError::MissingField)
    );
}

// trace: review keamanan S3 (F1-T50): kunci SES email aplikasi hanya di entri khusus worker, terpisah dari relay
#[tokio::test]
async fn notice_ses_key_is_readable_by_the_worker_only_and_never_shares_the_relay_entry() {
    const NOTICE: &str = "rs/ses/notice-worker";
    const RELAY: &str = "ruang-sehat/ses/email-relay";
    let b = bao::OpenBao::start();
    b.bao_stdin(&["policy", "write", "rs-api", "-"], &policy("rs-api"));
    b.bao_stdin(&["policy", "write", "rs-worker", "-"], &policy("rs-worker"));
    for path in [NOTICE, RELAY] {
        b.bao_ok(&[
            "kv",
            "put",
            "-mount=secret",
            path,
            "access_key_id=AKIASINTETIS",
            "secret_access_key=rahasia-sintetis-ses",
        ]);
    }
    let worker = token_for(&b, "rs-worker");
    let api = token_for(&b, "rs-api");
    // Worker: entri khusus terbaca; entri relay tidak.
    assert!(
        crypto::read_kv_secret(&b.config_with_token(&worker), "secret", NOTICE)
            .await
            .is_ok()
    );
    assert!(
        crypto::read_kv_secret(&b.config_with_token(&worker), "secret", RELAY)
            .await
            .is_err(),
        "worker tidak boleh membaca kunci relay"
    );
    // Api: tidak membaca keduanya.
    for path in [NOTICE, RELAY] {
        assert!(
            crypto::read_kv_secret(&b.config_with_token(&api), "secret", path)
                .await
                .is_err(),
            "{path}"
        );
    }
    // Worker hanya baca: tulis ditolak.
    let out = b.bao_as(
        &worker,
        &["kv", "put", "-mount=secret", NOTICE, "access_key_id=x"],
    );
    assert!(!out.status.success());
}

// trace: CR-059: kredensial SMTP email aplikasi hanya di entri khusus worker, terpisah dari entri relay (pola S3)
#[tokio::test]
async fn notice_smtp_credentials_are_readable_by_the_worker_only_and_never_share_the_relay_entry() {
    const NOTICE: &str = "rs/smtp/notice-worker";
    const RELAY: &str = "ruang-sehat/smtp/email-relay";
    let b = bao::OpenBao::start();
    b.bao_stdin(&["policy", "write", "rs-api", "-"], &policy("rs-api"));
    b.bao_stdin(&["policy", "write", "rs-worker", "-"], &policy("rs-worker"));
    for path in [NOTICE, RELAY] {
        b.bao_ok(&[
            "kv",
            "put",
            "-mount=secret",
            path,
            "username=noreply@uji.invalid",
            "password=sandi-sintetis-smtp",
        ]);
    }
    let worker = token_for(&b, "rs-worker");
    let api = token_for(&b, "rs-api");
    let loaded =
        smtp_submit::load_from_openbao(&b.config_with_token(&worker), "secret", NOTICE).await;
    assert_eq!(loaded.unwrap().password.expose(), "sandi-sintetis-smtp");
    assert!(
        smtp_submit::load_from_openbao(&b.config_with_token(&worker), "secret", RELAY)
            .await
            .is_err(),
        "worker tidak boleh membaca kredensial relay"
    );
    for path in [NOTICE, RELAY] {
        assert!(
            crypto::read_kv_secret(&b.config_with_token(&api), "secret", path)
                .await
                .is_err(),
            "{path}"
        );
    }
    let out = b.bao_as(
        &worker,
        &["kv", "put", "-mount=secret", NOTICE, "username=x"],
    );
    assert!(!out.status.success());
}

// trace: CR-048 B48-T5, ADR-032 butir 12 bagian 1, KEPUTUSAN-1351: kunci `idp-phone` api hanya `encrypt`, worker hanya
// `decrypt`, context = ID niat (policy sungguhan dari repo).
#[tokio::test]
async fn phone_buffer_key_api_only_encrypts_and_worker_only_decrypts_bound_to_the_intent() {
    use rs_backend::modules::identity::api::{
        PhoneCryptoError, PhoneOpener, PhoneSealer, SealedPhone, TransitPhoneCrypto,
    };
    let b = bao::OpenBao::start();
    b.bao_ok(&["secrets", "enable", "transit"]);
    b.bao_ok(&[
        "write",
        "-f",
        "transit/keys/idp-phone",
        "type=aes256-gcm96",
        "derived=true",
    ]);
    b.bao_stdin(&["policy", "write", "rs-api", "-"], &policy("rs-api"));
    b.bao_stdin(&["policy", "write", "rs-worker", "-"], &policy("rs-worker"));
    let mk = |token: &str| {
        TransitPhoneCrypto::new(
            &b.config_with_token(token),
            "transit".into(),
            "idp-phone".into(),
        )
        .unwrap()
    };
    let api_token = token_for(&b, "rs-api");
    let api = mk(&api_token);
    let worker = mk(&token_for(&b, "rs-worker"));
    let phone = phone_id::normalize_login("0812 0000 0000").unwrap(); // nomor sintetis
    let intent = foundation::new_id();

    api.probe_encrypt().await.unwrap();
    let sealed = api.seal(&phone, intent).await.unwrap();
    assert!(!sealed.ciphertext.expose().contains("81200000000"));

    // NEGATIF: api tidak dapat membuka; worker tidak dapat mengenkripsi.
    assert_eq!(
        api.open(&sealed, intent).await.err(),
        Some(PhoneCryptoError::Unavailable)
    );
    assert_eq!(
        worker.seal(&phone, intent).await.err(),
        Some(PhoneCryptoError::Unavailable)
    );
    assert!(worker.probe_encrypt().await.is_err());

    // Worker membuka dengan ID niat yang sama.
    let opened = worker.open(&sealed, intent).await.unwrap();
    assert_eq!(opened.expose(), phone.expose());

    // NEGATIF: ciphertext dipindah ke niat lain tidak terbuka.
    let moved = SealedPhone {
        ciphertext: foundation::Sensitive::new(sealed.ciphertext.expose().clone()),
        key_version: sealed.key_version,
    };
    assert_eq!(
        worker.open(&moved, foundation::new_id()).await.err(),
        Some(PhoneCryptoError::Unavailable)
    );

    // NEGATIF: api tidak dapat membuat datakey dari kunci `idp-phone` (hanya `encrypt`).
    let out = b.bao_as(
        &api_token,
        &["write", "-f", "transit/datakey/plaintext/idp-phone"],
    );
    assert!(!out.status.success());
}
