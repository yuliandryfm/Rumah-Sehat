//! Tantangan: validasi, idempotensi, batas, dan pengirim gagal (A32-T3, ADR-032 butir 3-5).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crypto::{SecretBytes, secret_bytes};
use otp_relay::{
    Challenge, ChallengeRequest, MacFields, MacKey, OtpSender, Outcome, Purpose, Relay,
    RelayLimits, SendOutcome, SenderMode,
};
use phone_id::LoginPhone;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const KEY_B64: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const ACCOUNT: &str = "01890000-0000-7000-8000-000000000001";
const NUMBER: &str = "+6281234567890";
const CODE: &[u8] = b"ZZ9ZZ9";

#[derive(Clone)]
struct Fake {
    result: SendOutcome,
    delay: Duration,
    sent: Arc<AtomicUsize>,
    /// Nomor yang wajib diterima pengirim; `None` = tidak diperiksa.
    expect_to: Option<&'static str>,
}

impl Fake {
    fn new(result: SendOutcome) -> Self {
        Self {
            result,
            delay: Duration::ZERO,
            sent: Arc::default(),
            expect_to: Some(NUMBER),
        }
    }
}

impl OtpSender for Fake {
    fn mode(&self) -> SenderMode {
        SenderMode::Static
    }
    fn new_code(&self) -> Option<SecretBytes> {
        Some(secret_bytes(CODE.to_vec()))
    }
    async fn send(&self, recipient: &LoginPhone, _code: &SecretBytes) -> SendOutcome {
        if let Some(n) = self.expect_to {
            assert_eq!(recipient.expose(), n);
        }
        assert!(!format!("{recipient:?} {recipient}").contains("81234567"));
        self.sent.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        self.result
    }
}

fn relay(sender: Fake) -> Relay<Fake> {
    let limits = RelayLimits {
        per_account: 5,
        per_number: 10,
        numbers_per_account: 3,
        global_per_minute: 1000,
    };
    Relay::new(MacKey::new("k1", KEY_B64).unwrap(), sender, limits).unwrap()
}

fn req(purpose: Purpose, recipient: &str) -> ChallengeRequest {
    ChallengeRequest {
        realm: "korporat".into(),
        account_ref: ACCOUNT.into(),
        recipient: recipient.into(),
        purpose,
        locale: "id".into(),
    }
}

fn idem(i: usize) -> String {
    format!("{i:064x}")
}

fn issued(o: Outcome) -> (Challenge, bool) {
    match o {
        Outcome::Issued {
            challenge,
            replayed,
        } => (challenge, replayed),
        other => panic!("bukan Issued: {}", other.class()),
    }
}

#[tokio::test]
async fn mac_verifies_for_the_right_code_only() {
    let r = relay(Fake::new(SendOutcome::Accepted));
    let (c, replayed) = issued(r.challenge(&idem(1), &req(Purpose::Login, NUMBER)).await);
    assert!(!replayed);
    assert_eq!(c.expires_in_s, 300);
    assert_eq!(c.recipient_hint, "7890");
    let key = MacKey::new("k1", KEY_B64).unwrap();
    let f = MacFields {
        salt: &c.salt,
        challenge_id: &c.challenge_id,
        realm: "korporat",
        account_ref: ACCOUNT,
        purpose: "login",
        recipient: NUMBER,
    };
    assert_eq!(key.sign(&f, CODE), c.mac);
    assert_ne!(key.sign(&f, b"ZZ9ZZ8"), c.mac);
    let (d, _) = issued(r.challenge(&idem(2), &req(Purpose::Login, NUMBER)).await);
    assert!(c.salt != d.salt && c.challenge_id != d.challenge_id && c.mac != d.mac);
}

#[tokio::test]
async fn invalid_requests_never_reach_the_sender() {
    let fake = Fake::new(SendOutcome::Accepted);
    let r = relay(fake.clone());
    let ok = || req(Purpose::Login, NUMBER);
    let mut bad = Vec::new();
    // B48-T2: korporat dan pasien dilayani; B48-T4 (EN-17): nakes juga. admin belum beralih (TD-450), realm lain dan
    // bentuk lain ditolak.
    for realm in [
        "admin",
        "Nakes",
        "nakes ",
        "rme",
        "master",
        "Korporat",
        "Pasien",
        "pasien ",
        "",
        "korporat,pasien",
    ] {
        bad.push(ChallengeRequest {
            realm: realm.into(),
            ..ok()
        });
    }
    for number in [
        "081234567890",
        "6281234567890",
        "+62081234567890",
        "+6512345678",
        "",
        "+62",
        "+62812abc45678",
    ] {
        bad.push(req(Purpose::Login, number));
    }
    let upper = "01890000-0000-7000-8000-00000000000A";
    for account in ["", "x", "01890000000070008000000000000001", upper] {
        bad.push(ChallengeRequest {
            account_ref: account.into(),
            ..ok()
        });
    }
    bad.push(ChallengeRequest {
        locale: "en".into(),
        ..ok()
    });
    for (i, b) in bad.iter().enumerate() {
        assert!(
            matches!(r.challenge(&idem(i), b).await, Outcome::Rejected),
            "{i}"
        );
    }
    for key in ["", "abc", &"A".repeat(64), &"g".repeat(64), &"0".repeat(65)] {
        assert!(matches!(r.challenge(key, &ok()).await, Outcome::Rejected));
    }
    assert_eq!(fake.sent.load(Ordering::SeqCst), 0);
}

// trace: KEPUTUSAN-757 a-c (ulangan tidak memperpanjang umur kode; idempotensi paling lama umur kode)
#[tokio::test(start_paused = true)]
async fn replay_sends_once_and_never_outlives_the_code() {
    assert_eq!(otp_relay::IDEMPOTENCY_SECONDS, otp_relay::CODE_TTL_SECONDS);
    let fake = Fake::new(SendOutcome::Accepted);
    let r = relay(fake.clone());
    let (a, _) = issued(r.challenge(&idem(1), &req(Purpose::Login, NUMBER)).await);
    tokio::time::advance(Duration::from_secs(100)).await;
    let (b, replayed) = issued(r.challenge(&idem(1), &req(Purpose::Login, NUMBER)).await);
    assert!(replayed && a.mac == b.mac && a.challenge_id == b.challenge_id);
    assert_eq!(b.expires_in_s, 200);
    tokio::time::advance(Duration::from_millis(199_500)).await;
    let (c, replayed) = issued(r.challenge(&idem(1), &req(Purpose::Login, NUMBER)).await);
    assert!(replayed && c.challenge_id == a.challenge_id);
    assert!(
        c.expires_in_s > 0,
        "ulangan tidak pernah mengembalikan kode kedaluwarsa"
    );
    assert_eq!(fake.sent.load(Ordering::SeqCst), 1);
    // Tepat pada umur kode entri sudah dibuang: kunci yang sama menghasilkan tantangan baru, bukan ulangan.
    tokio::time::advance(Duration::from_millis(500)).await;
    let (d, replayed) = issued(r.challenge(&idem(1), &req(Purpose::Login, NUMBER)).await);
    assert!(!replayed && d.challenge_id != a.challenge_id && d.mac != a.mac);
    assert_eq!(d.expires_in_s, otp_relay::CODE_TTL_SECONDS);
    assert_eq!(fake.sent.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn same_key_with_a_different_body_is_refused() {
    let fake = Fake::new(SendOutcome::Accepted);
    let r = relay(fake.clone());
    issued(r.challenge(&idem(1), &req(Purpose::Login, NUMBER)).await);
    for other in [
        req(Purpose::Reset, NUMBER),
        req(Purpose::Login, "+6281234567891"),
    ] {
        assert!(matches!(
            r.challenge(&idem(1), &other).await,
            Outcome::Rejected
        ));
    }
    assert_eq!(fake.sent.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn in_flight_duplicate_is_unavailable_and_sends_once() {
    let mut fake = Fake::new(SendOutcome::Accepted);
    fake.delay = Duration::from_secs(1);
    let r = relay(fake.clone());
    let (k, q) = (idem(1), req(Purpose::Login, NUMBER));
    let (first, second) = tokio::join!(r.challenge(&k, &q), r.challenge(&k, &q));
    issued(first);
    assert!(matches!(second, Outcome::Unavailable));
    assert_eq!(fake.sent.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn cancelled_request_releases_its_key() {
    let mut fake = Fake::new(SendOutcome::Accepted);
    fake.delay = Duration::from_secs(60);
    let r = relay(fake);
    let (k, q) = (idem(1), req(Purpose::Login, NUMBER));
    let cut = tokio::time::timeout(Duration::from_secs(1), r.challenge(&k, &q)).await;
    assert!(cut.is_err());
    let (_, replayed) = issued(r.challenge(&k, &q).await);
    assert!(!replayed);
}

#[tokio::test]
async fn sender_failures_issue_no_challenge_and_still_count() {
    for (result, class) in [
        (SendOutcome::Temporary, "unavailable"),
        (SendOutcome::Permanent, "rejected"),
    ] {
        let r = relay(Fake::new(result));
        for i in 0..5 {
            let o = r.challenge(&idem(i), &req(Purpose::Login, NUMBER)).await;
            assert_eq!(o.class(), class);
        }
        let o = r.challenge(&idem(9), &req(Purpose::Login, NUMBER)).await;
        assert!(matches!(o, Outcome::Limited(_)));
    }
}

#[tokio::test]
async fn distinct_number_limit_covers_enroll_only() {
    // "Ubah nomor" tidak ada di kontrak (TD-157).
    assert!(serde_json::from_str::<Purpose>("\"change\"").is_err());
    let mut fake = Fake::new(SendOutcome::Accepted);
    fake.expect_to = None;
    let r = relay(fake);
    for i in 0..3 {
        issued(
            r.challenge(
                &idem(i),
                &req(Purpose::Enroll, &format!("+628123456780{i}")),
            )
            .await,
        );
    }
    let o = r
        .challenge(&idem(8), &req(Purpose::Enroll, "+6281234567809"))
        .await;
    assert!(matches!(o, Outcome::Limited(_)));
    issued(
        r.challenge(&idem(9), &req(Purpose::Login, "+6281234567809"))
            .await,
    );
}

fn req_as(account: &str, purpose: Purpose) -> ChallengeRequest {
    ChallengeRequest {
        account_ref: account.into(),
        ..req(purpose, NUMBER)
    }
}

// trace: KEPUTUSAN-785 (S1 review keamanan d3ae443): akun lain tidak dapat menghabiskan kuota login pemilik nomor
#[tokio::test]
async fn enroll_from_other_accounts_cannot_exhaust_the_owners_login_quota() {
    let r = relay(Fake::new(SendOutcome::Accepted));
    let attackers = [
        "01890000-0000-7000-8000-0000000000a1",
        "01890000-0000-7000-8000-0000000000a2",
        "01890000-0000-7000-8000-0000000000a3",
    ];
    let mut i = 0;
    // Dua akun penyerang, masing-masing 5 kiriman enroll (batas per akun), ke nomor terverifikasi korban.
    for a in &attackers[..2] {
        for _ in 0..5 {
            i += 1;
            issued(r.challenge(&idem(i), &req_as(a, Purpose::Enroll)).await);
        }
    }
    // Anggaran enroll nomor itu habis, juga untuk akun penyerang ketiga.
    i += 1;
    let o = r
        .challenge(&idem(i), &req_as(attackers[2], Purpose::Enroll))
        .await;
    assert!(matches!(o, Outcome::Limited(_)), "{}", o.class());
    // Login dan reset pemilik nomor tetap terkirim.
    for p in [Purpose::Login, Purpose::Reset, Purpose::Login] {
        i += 1;
        issued(r.challenge(&idem(i), &req_as(ACCOUNT, p)).await);
    }
}

fn req_in(realm: &str, purpose: Purpose) -> ChallengeRequest {
    ChallengeRequest {
        realm: realm.into(),
        ..req(purpose, NUMBER)
    }
}

// trace: CR-048 B48-T2 (KEPUTUSAN-1340): realm pasien dilayani dengan kontrak yang sama; realm masuk MAC, jadi MAC
// tantangan pasien tidak cocok dengan bidang korporat walau akun, nomor, tujuan, dan kode sama
#[tokio::test]
async fn pasien_realm_is_served_and_bound_into_the_mac() {
    let fake = Fake::new(SendOutcome::Accepted);
    let r = relay(fake.clone());
    let (c, _) = issued(
        r.challenge(&idem(1), &req_in("pasien", Purpose::Enroll))
            .await,
    );
    assert_eq!(fake.sent.load(Ordering::SeqCst), 1);
    let key = MacKey::new("k1", KEY_B64).unwrap();
    let fields = |realm| MacFields {
        salt: &c.salt,
        challenge_id: &c.challenge_id,
        realm,
        account_ref: ACCOUNT,
        purpose: "enroll",
        recipient: NUMBER,
    };
    assert_eq!(key.sign(&fields("pasien"), CODE), c.mac);
    assert_ne!(key.sign(&fields("korporat"), CODE), c.mac);
}

// trace: CR-048 B48-T4 (EN-17 bagian backend, KEPUTUSAN-1497): realm nakes dilayani sejak realm dibuat; realm masuk MAC,
// jadi MAC tantangan nakes tidak cocok dengan bidang pasien walau akun, nomor, tujuan, dan kode sama
#[tokio::test]
async fn nakes_realm_is_served_and_bound_into_the_mac() {
    let fake = Fake::new(SendOutcome::Accepted);
    let r = relay(fake.clone());
    let (c, _) = issued(
        r.challenge(&idem(2), &req_in("nakes", Purpose::Login))
            .await,
    );
    assert_eq!(fake.sent.load(Ordering::SeqCst), 1);
    let key = MacKey::new("k1", KEY_B64).unwrap();
    let fields = |realm| MacFields {
        salt: &c.salt,
        challenge_id: &c.challenge_id,
        realm,
        account_ref: ACCOUNT,
        purpose: "login",
        recipient: NUMBER,
    };
    assert_eq!(key.sign(&fields("nakes"), CODE), c.mac);
    assert_ne!(key.sign(&fields("pasien"), CODE), c.mac);
}

// trace: B48-T2: kunci idempotensi yang sama untuk realm lain = isi lain, ditolak tanpa kirim kedua
#[tokio::test]
async fn same_key_for_another_realm_is_refused() {
    let fake = Fake::new(SendOutcome::Accepted);
    let r = relay(fake.clone());
    issued(
        r.challenge(&idem(7), &req_in("korporat", Purpose::Login))
            .await,
    );
    assert!(matches!(
        r.challenge(&idem(7), &req_in("pasien", Purpose::Login))
            .await,
        Outcome::Rejected
    ));
    assert_eq!(fake.sent.load(Ordering::SeqCst), 1);
}

// trace: B48-T2: batas per akun dihitung per realm (ID akun sama di dua realm tidak saling menghabiskan), batas per
// nomor lintas realm (melindungi pemilik nomor dari banjir kiriman lewat realm mana pun)
#[tokio::test(start_paused = true)]
async fn account_limit_is_per_realm_and_number_limit_spans_realms() {
    let r = relay(Fake::new(SendOutcome::Accepted));
    let mut i = 100;
    for _ in 0..5 {
        i += 1;
        issued(
            r.challenge(&idem(i), &req_in("korporat", Purpose::Login))
                .await,
        );
    }
    i += 1;
    assert!(matches!(
        r.challenge(&idem(i), &req_in("korporat", Purpose::Login))
            .await,
        Outcome::Limited(_)
    ));
    for _ in 0..5 {
        i += 1;
        issued(
            r.challenge(&idem(i), &req_in("pasien", Purpose::Login))
                .await,
        );
    }
    // Sepuluh kiriman ke nomor yang sama (kelas login/reset) dalam 24 jam: kiriman berikutnya dari realm mana pun
    // ditolak, juga sesudah jendela per akun lewat.
    tokio::time::advance(Duration::from_secs(16 * 60)).await;
    for realm in ["korporat", "pasien"] {
        i += 1;
        assert!(
            matches!(
                r.challenge(&idem(i), &req_in(realm, Purpose::Login)).await,
                Outcome::Limited(_)
            ),
            "{realm}"
        );
    }
}
