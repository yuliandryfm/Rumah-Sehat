//! Kredensial AUTH SMTP dari OpenBao KV v2 (CR-059, pola `ses`) terhadap OpenBao mode dev sekali pakai (image dari
//! infra/local/compose.yaml). Kredensial sintetis; tidak ada rahasia di repo. Docker wajib ada: bila tidak, test
//! GAGAL (tidak dilewati).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

// Perlengkapan OpenBao efemeral yang sama dengan test crate crypto (satu sumber, tanpa salinan).
#[path = "../../crypto/tests/common/mod.rs"]
mod openbao;

use smtp_submit::{CredentialsError, FIELD_PASSWORD, SmtpError, load_from_openbao};

const USER: &str = "noreply@uji.invalid";
const PASS: &str = "sandi-uji-SINTETIS-123";

#[tokio::test]
async fn credentials_are_loaded_from_kv_and_validated() {
    let bao = openbao::OpenBao::start();
    bao.bao_ok(&[
        "kv",
        "put",
        "secret/ruang-sehat/smtp/email-relay",
        &format!("username={USER}"),
        &format!("password={PASS}"),
    ]);
    let c = load_from_openbao(&bao.config(), "secret", "ruang-sehat/smtp/email-relay")
        .await
        .unwrap();
    assert_eq!(c.username, USER);
    assert_eq!(c.password.expose(), PASS);
    assert!(!format!("{c:?}").contains("SINTETIS") && !format!("{c:?}").contains(USER));

    // Field hilang, bentuk salah, path tidak ada, token salah: gagal tanpa nilai di galat.
    bao.bao_ok(&[
        "kv",
        "put",
        "secret/smtp/tanpa-sandi",
        &format!("username={USER}"),
    ]);
    assert_eq!(
        load_from_openbao(&bao.config(), "secret", "smtp/tanpa-sandi")
            .await
            .err(),
        Some(CredentialsError::MissingField(FIELD_PASSWORD))
    );
    bao.bao_ok(&[
        "kv",
        "put",
        "secret/smtp/nama-berspasi",
        "username=nama berspasi",
        &format!("password={PASS}"),
    ]);
    let e = load_from_openbao(&bao.config(), "secret", "smtp/nama-berspasi")
        .await
        .err()
        .unwrap();
    assert_eq!(
        e,
        CredentialsError::Invalid(SmtpError::InvalidConfig("username"))
    );
    assert!(!format!("{e} {e:?}").contains("berspasi") && !format!("{e} {e:?}").contains(PASS));
    assert!(matches!(
        load_from_openbao(&bao.config(), "secret", "smtp/tidak-ada").await,
        Err(CredentialsError::OpenBao(_))
    ));
    assert!(matches!(
        load_from_openbao(
            &bao.config_with_token("token-salah"),
            "secret",
            "ruang-sehat/smtp/email-relay"
        )
        .await,
        Err(CredentialsError::OpenBao(_))
    ));
}
