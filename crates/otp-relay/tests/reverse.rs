//! Reverse OTP di relay (ADR-037, CR-062): pembuatan, pencocokan pesan masuk, status sekali pakai dengan bukti, dan
//! skenario negatif (pengirim salah, kedaluwarsa, dipakai ulang, tantangan sesi lain, banjir pesan).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use otp_relay::reverse::{
    CloseReason, GLOBAL_INBOUND_PER_MINUTE, InboundClass, InboundMessage, MAX_STATUS_CHECKS,
    PER_SENDER, PROOF_PREFIX, ReverseOutcome, ReverseRequest, ReverseVerifier, SENDER_WINDOW,
    SimulatedMessage, Status, StatusRequest, extract_token, simulator,
};
use otp_relay::{CODE_TTL_SECONDS, DemoEnv, MacFields, MacKey, Purpose, RelayLimits};
use phone_id::LoginPhone;
use std::time::Duration;

const ACC: &str = "01890000-0000-7000-8000-000000000001";
const ACC2: &str = "01890000-0000-7000-8000-000000000002";
const PHONE: &str = "+6281234567890";
const OTHER: &str = "+6281299998888";

fn key() -> MacKey {
    MacKey::new("k1", &STANDARD.encode([9u8; 32])).unwrap()
}

fn verifier() -> ReverseVerifier {
    ReverseVerifier::new(
        simulator(DemoEnv::Local),
        RelayLimits {
            per_account: 100,
            per_number: 100,
            numbers_per_account: 3,
            global_per_minute: 100,
        },
    )
    .unwrap()
}

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn binding(n: u8) -> ([u8; 32], String) {
    let b = [n; 32];
    let h = crypto::sha256(&b);
    (b, hexs(&h))
}

fn req(account: &str, purpose: Purpose, n: u8) -> ReverseRequest {
    ReverseRequest {
        realm: "korporat".into(),
        account_ref: account.into(),
        expected_sender: PHONE.into(),
        purpose,
        binding_sha256: binding(n).1,
    }
}

struct Issued {
    id: String,
    token: String,
    salt: [u8; 16],
}

fn issue(v: &ReverseVerifier, account: &str, n: u8) -> Issued {
    match v.challenge(&key(), &req(account, Purpose::Login, n)) {
        ReverseOutcome::Issued(c) => {
            assert_eq!(c.sender_hint, "7890");
            assert_eq!(c.expires_in_s, CODE_TTL_SECONDS);
            assert_eq!(c.inbound_mode.as_str(), "simulator");
            Issued {
                id: c.challenge_id,
                token: c.token,
                salt: c.salt,
            }
        }
        o => panic!("{}", o.class()),
    }
}

fn status(v: &ReverseVerifier, id: &str, n: u8) -> Status {
    v.status(
        &key(),
        &StatusRequest {
            challenge_id: id.into(),
            binding: hexs(&binding(n).0),
        },
    )
}

fn msg(sender: &str, text: &str, id: &str) -> InboundMessage {
    InboundMessage {
        sender: LoginPhone::from_stored(sender),
        text: text.into(),
        provider_message_id: id.into(),
    }
}

fn text(token: &str) -> String {
    format!(
        "Kode verifikasi Ruang Sehat: {token}\nSaya sendiri yang sedang masuk ke Ruang Sehat Korporat."
    )
}

// trace: ADR-037 butir 3, 4, 5 (jalur sukses, bukti MAC, sekali pakai)
#[tokio::test(start_paused = true)]
async fn verified_once_with_proof_bound_to_subject() {
    let v = verifier();
    let c = issue(&v, ACC, 1);
    assert!(c.token.starts_with("RS-") && c.token.len() == 13);
    assert!(matches!(status(&v, &c.id, 1), Status::Pending { .. }));
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token), "m1")),
        InboundClass::Verified
    );
    let Status::Verified { proof, key_id } = status(&v, &c.id, 1) else {
        panic!("bukan verified")
    };
    assert_eq!(key_id, "k1");
    let expected = key().sign(
        &MacFields {
            salt: &c.salt,
            challenge_id: &c.id,
            realm: "korporat",
            account_ref: ACC,
            purpose: "login",
            recipient: PHONE,
        },
        &[PROOF_PREFIX, c.token.as_bytes()].concat(),
    );
    assert_eq!(proof, expected);
    // Bukti bukan MAC mode keluar untuk "kode" yang sama (pemisah domain rv1:).
    let outbound = key().sign(
        &MacFields {
            salt: &c.salt,
            challenge_id: &c.id,
            realm: "korporat",
            account_ref: ACC,
            purpose: "login",
            recipient: PHONE,
        },
        c.token.as_bytes(),
    );
    assert_ne!(proof, outbound);
    // Dipakai ulang: tidak ada lagi.
    assert!(matches!(
        status(&v, &c.id, 1),
        Status::Closed(CloseReason::Unknown)
    ));
    // Pesan yang sama dikirim ulang dengan ID baru: tidak ada tantangan.
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token), "m2")),
        InboundClass::NoChallenge
    );
}

// trace: ADR-037 butir 5.6, [USER] 2026-12-19 10:18 (nomor pengirim wajib sama)
#[tokio::test(start_paused = true)]
async fn wrong_sender_closes_challenge_without_verifying() {
    let v = verifier();
    let c = issue(&v, ACC, 1);
    assert_eq!(
        v.inbound(&msg(OTHER, &text(&c.token), "m1")),
        InboundClass::Mismatch
    );
    // Pemilik yang sah mengirim sesudahnya: tantangan sudah ditutup.
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token), "m2")),
        InboundClass::NoChallenge
    );
    assert!(matches!(
        status(&v, &c.id, 1),
        Status::Closed(CloseReason::Mismatch)
    ));
    assert!(matches!(
        status(&v, &c.id, 1),
        Status::Closed(CloseReason::Unknown)
    ));
}

// trace: ADR-037 butir 3 (umur 5 menit)
#[tokio::test(start_paused = true)]
async fn expired_challenge_is_not_verified() {
    let v = verifier();
    let c = issue(&v, ACC, 1);
    tokio::time::advance(Duration::from_secs(CODE_TTL_SECONDS)).await;
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token), "m1")),
        InboundClass::NoChallenge
    );
    assert!(matches!(status(&v, &c.id, 1), Status::Closed(_)));
}

// trace: ADR-037 butir 3 (verified lalu kedaluwarsa sebelum dibaca tetap tidak lolos)
#[tokio::test(start_paused = true)]
async fn verified_but_unread_until_expiry_is_gone() {
    let v = verifier();
    let c = issue(&v, ACC, 1);
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token), "m1")),
        InboundClass::Verified
    );
    tokio::time::advance(Duration::from_secs(CODE_TTL_SECONDS)).await;
    // Penyapuan saat pembuatan tantangan lain membuang entri yang lewat umur.
    let _ = issue(&v, ACC2, 2);
    assert!(matches!(
        status(&v, &c.id, 1),
        Status::Closed(CloseReason::Unknown)
    ));
}

// trace: ADR-037 butir 4 (pengikat sesi; tantangan sesi lain)
#[tokio::test(start_paused = true)]
async fn other_session_cannot_read_or_consume() {
    let v = verifier();
    let a = issue(&v, ACC, 1);
    let b = issue(&v, ACC2, 2);
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&a.token), "m1")),
        InboundClass::Verified
    );
    // Sesi B memakai ID A dengan pengikatnya sendiri, atau ID sendiri: tidak pernah verified.
    assert!(matches!(
        status(&v, &a.id, 2),
        Status::Closed(CloseReason::Unknown)
    ));
    assert!(matches!(status(&v, &b.id, 2), Status::Pending { .. }));
    // Pengikat salah tidak menghabiskan tantangan A.
    assert!(matches!(status(&v, &a.id, 1), Status::Verified { .. }));
}

// trace: ADR-037 butir 4 (satu tantangan aktif per akun)
#[tokio::test(start_paused = true)]
async fn new_challenge_supersedes_old_for_same_account() {
    let v = verifier();
    let old = issue(&v, ACC, 1);
    let new = issue(&v, ACC, 2);
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&old.token), "m1")),
        InboundClass::NoChallenge
    );
    assert!(matches!(
        status(&v, &old.id, 1),
        Status::Closed(CloseReason::Superseded)
    ));
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&new.token), "m2")),
        InboundClass::Verified
    );
}

// trace: ADR-037 butir 5.2 (idempotensi ID pesan), 5.3 (tanpa nomor, tanpa token, dua token)
#[tokio::test(start_paused = true)]
async fn duplicates_and_malformed_messages_are_ignored() {
    let v = verifier();
    let c = issue(&v, ACC, 1);
    assert_eq!(v.inbound(&msg(PHONE, "halo", "m1")), InboundClass::NoToken);
    assert_eq!(
        v.inbound(&msg(PHONE, "halo", "m1")),
        InboundClass::Duplicate
    );
    assert_eq!(
        v.inbound(&InboundMessage {
            sender: None,
            text: text(&c.token),
            provider_message_id: "m2".into(),
        }),
        InboundClass::NoSender
    );
    let two = format!("{} {}", c.token, "RS-3333333333");
    assert_eq!(v.inbound(&msg(PHONE, &two, "m3")), InboundClass::NoToken);
    assert_eq!(
        v.inbound(&msg(PHONE, &"x".repeat(2000), "m4")),
        InboundClass::Invalid
    );
    // Tantangan masih menunggu.
    assert!(matches!(status(&v, &c.id, 1), Status::Pending { .. }));
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token.to_lowercase()), "m5")),
        InboundClass::Verified
    );
}

// trace: ADR-037 butir 9 (banjir pesan per pengirim)
#[tokio::test(start_paused = true)]
async fn sender_flood_is_rate_limited() {
    let v = verifier();
    for i in 0..PER_SENDER {
        assert_eq!(
            v.inbound(&msg(OTHER, "spam", &format!("s{i}"))),
            InboundClass::NoToken
        );
    }
    let c = issue(&v, ACC, 1);
    // Pengirim yang membanjiri tidak dapat lagi menutup tantangan orang lain.
    assert_eq!(
        v.inbound(&msg(OTHER, &text(&c.token), "s-last")),
        InboundClass::RateLimited
    );
    assert!(matches!(status(&v, &c.id, 1), Status::Pending { .. }));
    // Sesudah jendela lewat, pengirim dilayani lagi.
    tokio::time::advance(Duration::from_secs(600)).await;
    let c2 = issue(&v, ACC2, 2);
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c2.token), "ok")),
        InboundClass::Verified
    );
}

// trace: ADR-037 butir 5.2 dan 9, TD-774 (ID pesan dicatat "sudah diproses" hanya sesudah lolos batas laju)
#[tokio::test(start_paused = true)]
async fn rate_limited_message_is_not_marked_seen_so_provider_retry_is_processed() {
    let v = verifier();
    // Anggaran global per menit habis oleh pengirim lain (masing-masing di bawah batas per pengirim).
    let mut sent = 0;
    let mut n = 0u32;
    while sent < GLOBAL_INBOUND_PER_MINUTE {
        let sender = format!("+62812000{n:05}");
        for j in 0..PER_SENDER.min(GLOBAL_INBOUND_PER_MINUTE - sent) {
            assert_eq!(
                v.inbound(&msg(&sender, "halo", &format!("g{n}-{j}"))),
                InboundClass::NoToken
            );
            sent += 1;
        }
        n += 1;
    }
    let c = issue(&v, ACC, 1);
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token), "retry-1")),
        InboundClass::RateLimited
    );
    // Coba ulang penyedia dengan ID yang sama saat masih dibatasi: tetap dibatasi, bukan duplikat.
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token), "retry-1")),
        InboundClass::RateLimited
    );
    assert!(matches!(status(&v, &c.id, 1), Status::Pending { .. }));
    // Sesudah jendela global lewat (tantangan masih berlaku), coba ulang yang sama diproses dan memverifikasi.
    tokio::time::advance(Duration::from_secs(61)).await;
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token), "retry-1")),
        InboundClass::Verified
    );
    // Baru sekarang ID itu tercatat: kiriman ulang berikutnya duplikat.
    assert_eq!(
        v.inbound(&msg(PHONE, &text(&c.token), "retry-1")),
        InboundClass::Duplicate
    );
    assert!(matches!(status(&v, &c.id, 1), Status::Verified { .. }));
}

// trace: TD-774 (batas per pengirim juga tidak mencatat ID pesan)
#[tokio::test(start_paused = true)]
async fn sender_limited_message_retry_is_not_duplicate() {
    let v = verifier();
    for i in 0..PER_SENDER {
        assert_eq!(
            v.inbound(&msg(OTHER, "spam", &format!("p{i}"))),
            InboundClass::NoToken
        );
    }
    assert_eq!(
        v.inbound(&msg(OTHER, "spam", "p-over")),
        InboundClass::RateLimited
    );
    assert_eq!(
        v.inbound(&msg(OTHER, "spam", "p-over")),
        InboundClass::RateLimited
    );
    tokio::time::advance(SENDER_WINDOW).await;
    assert_eq!(
        v.inbound(&msg(OTHER, "spam", "p-over")),
        InboundClass::NoToken
    );
    assert_eq!(
        v.inbound(&msg(OTHER, "spam", "p-over")),
        InboundClass::Duplicate
    );
}

// trace: ADR-037 butir 9 (pemeriksaan status per tantangan)
#[tokio::test(start_paused = true)]
async fn status_polling_is_bounded() {
    let v = verifier();
    let c = issue(&v, ACC, 1);
    for _ in 0..MAX_STATUS_CHECKS {
        assert!(matches!(status(&v, &c.id, 1), Status::Pending { .. }));
    }
    assert!(matches!(
        status(&v, &c.id, 1),
        Status::Closed(CloseReason::Exhausted)
    ));
}

// trace: ADR-037 butir 3 (bentuk permintaan tidak sah ditolak tanpa tantangan)
#[tokio::test(start_paused = true)]
async fn invalid_requests_are_rejected() {
    let v = verifier();
    let bad = [
        ReverseRequest {
            realm: "admin".into(),
            ..req(ACC, Purpose::Login, 1)
        },
        ReverseRequest {
            expected_sender: "081234567890".into(),
            ..req(ACC, Purpose::Login, 1)
        },
        ReverseRequest {
            account_ref: "0189ABCD-0000-7000-8000-000000000001".into(),
            ..req(ACC, Purpose::Login, 1)
        },
        ReverseRequest {
            binding_sha256: "ab".into(),
            ..req(ACC, Purpose::Login, 1)
        },
    ];
    for r in &bad {
        assert!(matches!(v.challenge(&key(), r), ReverseOutcome::Rejected));
    }
}

// trace: ADR-037 butir 7 (simulator memakai normalisasi nomor yang sama)
#[tokio::test(start_paused = true)]
async fn simulator_normalizes_typed_sender() {
    let v = verifier();
    let c = issue(&v, ACC, 1);
    let class = v.simulate(&SimulatedMessage {
        sender: "0812-3456-7890".into(),
        text: text(&c.token),
    });
    assert_eq!(class, InboundClass::Verified);
    let c2 = issue(&v, ACC2, 2);
    let class = v.simulate(&SimulatedMessage {
        sender: "+6599998888".into(),
        text: text(&c2.token),
    });
    assert_eq!(class, InboundClass::NoSender);
}

// trace: ADR-037 butir 3 (ekstraksi token)
#[test]
fn token_extraction_rules() {
    assert_eq!(extract_token("RS-3333333333"), Some("RS-3333333333".into()));
    assert_eq!(
        extract_token("kode: rs-3333333333."),
        Some("RS-3333333333".into())
    );
    // Simbol di luar alfabet (0, 1, I, L, O), panjang salah, atau menempel huruf lain.
    for t in [
        "RS-0345678 9AB",
        "RS-23456789A",
        "RS-3333333333C",
        "XRS-3333333333",
        "RS-2345678IAB",
        "",
    ] {
        assert_eq!(extract_token(t), None, "{t:?}");
    }
    assert_eq!(extract_token("RS-3333333333 RS-23456789AC"), None);
}
