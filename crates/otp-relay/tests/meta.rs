//! Adaptor WhatsApp Cloud API (Meta) untuk reverse OTP (KEPUTUSAN-1849, ADR-037 butir 8, TD-774): verifikasi
//! langganan, tanda tangan atas badan mentah, penguraian payload, jendela replay, deduplikasi, dan nomor `from`.
//! Payload sintetis berbentuk contoh dokumentasi Meta `[SRC-1981, usulan]`; rahasia uji sengaja berentropi rendah.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crypto::HmacSha256Key;
use otp_relay::meta::{MetaClass, MetaWebhook, Parsed, WebhookOutcome, parse};
use otp_relay::reverse::{
    InboundClass, ReverseOutcome, ReverseRequest, ReverseVerifier, Status, StatusRequest,
    meta_cloud_api,
};
use otp_relay::{MacKey, Purpose, RelayLimits};

const SECRET: &[u8] = b"app-secret-uji-1111";
const VERIFY: &[u8] = b"verify-uji-2222";
const ACC: &str = "01890000-0000-7000-8000-000000000001";
const PHONE: &str = "+6281234567890";
const NOW: u64 = 1_796_000_000;

fn hook() -> MetaWebhook {
    MetaWebhook::new(SECRET, VERIFY).unwrap()
}

fn sign(body: &[u8]) -> String {
    let tag = HmacSha256Key::for_external_secret(SECRET)
        .unwrap()
        .sign(body);
    format!(
        "sha256={}",
        tag.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

fn verifier() -> ReverseVerifier {
    ReverseVerifier::new(
        meta_cloud_api(),
        RelayLimits {
            per_account: 100,
            per_number: 100,
            numbers_per_account: 3,
            global_per_minute: 100,
        },
    )
    .unwrap()
}

fn key() -> MacKey {
    MacKey::new("k1", &STANDARD.encode([9u8; 32])).unwrap()
}

fn binding() -> ([u8; 32], String) {
    let b = [1u8; 32];
    let h = crypto::sha256(&b);
    (b, h.iter().map(|x| format!("{x:02x}")).collect())
}

fn issue(v: &ReverseVerifier) -> (String, String) {
    let r = ReverseRequest {
        realm: "korporat".into(),
        account_ref: ACC.into(),
        expected_sender: PHONE.into(),
        purpose: Purpose::Login,
        binding_sha256: binding().1,
    };
    match v.challenge(&key(), &r) {
        ReverseOutcome::Issued(c) => {
            assert_eq!(c.inbound_mode.as_str(), "provider");
            (c.challenge_id, c.token)
        }
        o => panic!("{}", o.class()),
    }
}

fn status(v: &ReverseVerifier, id: &str) -> Status {
    let b = binding().0;
    v.status(
        &key(),
        &StatusRequest {
            challenge_id: id.into(),
            binding: b.iter().map(|x| format!("{x:02x}")).collect(),
        },
    )
}

/// Payload pesan teks masuk berbentuk contoh dokumentasi (nilai sintetis).
fn text_payload(from: &str, id: &str, ts: u64, body: &str) -> String {
    serde_json::json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "id": "1111111111",
            "changes": [{
                "field": "messages",
                "value": {
                    "messaging_product": "whatsapp",
                    "metadata": { "display_phone_number": "6281100000000", "phone_number_id": "2222222222" },
                    "contacts": [{ "profile": { "name": "Uji Sintetis" }, "wa_id": from }],
                    "messages": [{
                        "from": from,
                        "id": id,
                        "timestamp": ts.to_string(),
                        "type": "text",
                        "text": { "body": body }
                    }]
                }
            }]
        }]
    })
    .to_string()
}

// trace: SRC-1976 verifikasi langganan GET
#[test]
fn subscription_requires_mode_token_and_numeric_challenge() {
    let h = hook();
    assert_eq!(
        h.subscribe(
            Some("subscribe"),
            Some("verify-uji-2222"),
            Some("1158201444")
        ),
        Some("1158201444".to_string())
    );
    assert_eq!(
        h.subscribe(Some("subscribe"), Some("verify-uji-2223"), Some("1")),
        None
    );
    assert_eq!(
        h.subscribe(Some("unsubscribe"), Some("verify-uji-2222"), Some("1")),
        None
    );
    assert_eq!(
        h.subscribe(Some("subscribe"), Some("verify-uji-2222"), Some("<script>")),
        None
    );
    assert_eq!(h.subscribe(Some("subscribe"), None, Some("1")), None);
    assert_eq!(
        h.subscribe(
            Some("subscribe"),
            Some("verify-uji-2222"),
            Some(&"9".repeat(65))
        ),
        None
    );
    assert!(MetaWebhook::new(SECRET, b"").is_err());
    assert!(MetaWebhook::new(b"", VERIFY).is_err());
    assert_eq!(format!("{h:?}"), "MetaWebhook(..)");
}

// trace: SRC-1976 X-Hub-Signature-256 atas badan mentah, sebelum diurai
#[test]
fn signature_is_checked_on_raw_body_before_parsing() {
    let h = hook();
    let v = verifier();
    let body = text_payload("6281234567890", "wamid.uji1", NOW, "halo");
    let good = sign(body.as_bytes());
    assert!(h.signature_valid(Some(&good), body.as_bytes()));
    assert!(h.signature_valid(
        Some(&good.to_uppercase().replace("SHA256=", "sha256=")),
        body.as_bytes()
    ));
    // Badan diubah satu byte (mis. spasi JSON): tanda tangan lama tidak berlaku, walau JSON-nya setara.
    let altered = body.replacen('{', "{ ", 1);
    for (hdr, raw) in [
        (Some(good.as_str()), altered.as_bytes()),
        (None, body.as_bytes()),
        (Some(good.trim_start_matches("sha256=")), body.as_bytes()),
        (Some("sha1=00"), body.as_bytes()),
        (Some("sha256=zz"), body.as_bytes()),
        (Some("sha256="), body.as_bytes()),
    ] {
        assert_eq!(h.handle(&v, hdr, raw, NOW), WebhookOutcome::Unauthorized);
    }
    // Tanda tangan dengan rahasia lain.
    let other = HmacSha256Key::for_external_secret(b"app-secret-uji-1112")
        .unwrap()
        .sign(body.as_bytes());
    let other = format!(
        "sha256={}",
        other.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    assert_eq!(
        h.handle(&v, Some(&other), body.as_bytes(), NOW),
        WebhookOutcome::Unauthorized
    );
    // Badan melebihi batas: ditolak sebelum HMAC.
    let big = vec![b' '; otp_relay::meta::MAX_WEBHOOK_BODY + 1];
    assert!(!h.signature_valid(Some(&sign(&big)), &big));
    // JSON rusak tetapi bertanda tangan sah: diterima (200) tanpa diproses.
    let junk = b"{not json";
    assert_eq!(
        h.handle(&v, Some(&sign(junk)), junk, NOW),
        WebhookOutcome::Accepted(vec![MetaClass::Malformed])
    );
}

// trace: KEPUTUSAN-1845 (pengirim sama persis), ADR-037 butir 5, SRC-1976 (deduplikasi)
#[test]
fn signed_text_from_registered_number_verifies_once_and_retry_is_duplicate() {
    let h = hook();
    let v = verifier();
    let (id, token) = issue(&v);
    let body = text_payload(
        "6281234567890",
        "wamid.uji2",
        NOW,
        &format!("Kode verifikasi Ruang Sehat: {token}"),
    );
    assert_eq!(
        h.handle(&v, Some(&sign(body.as_bytes())), body.as_bytes(), NOW + 2),
        WebhookOutcome::Accepted(vec![MetaClass::Inbound(InboundClass::Verified)])
    );
    // Coba ulang Meta (ID sama): duplikat.
    assert_eq!(
        h.handle(&v, Some(&sign(body.as_bytes())), body.as_bytes(), NOW + 3),
        WebhookOutcome::Accepted(vec![MetaClass::Inbound(InboundClass::Duplicate)])
    );
    assert!(matches!(status(&v, &id), Status::Verified { .. }));
}

// trace: KEPUTUSAN-1845 (nomor lain menutup tantangan)
#[test]
fn signed_text_from_other_number_closes_challenge() {
    let h = hook();
    let v = verifier();
    let (id, token) = issue(&v);
    let body = text_payload("6281299998888", "wamid.uji3", NOW, &token);
    assert_eq!(
        h.handle(&v, Some(&sign(body.as_bytes())), body.as_bytes(), NOW),
        WebhookOutcome::Accepted(vec![MetaClass::Inbound(InboundClass::Mismatch)])
    );
    assert!(matches!(status(&v, &id), Status::Closed(_)));
}

// trace: ADR-037 butir 8 (jendela replay timestamp)
#[test]
fn replay_window_from_timestamp() {
    let h = hook();
    let v = verifier();
    let (id, token) = issue(&v);
    for (ts, idm) in [(NOW - 301, "wamid.lama"), (NOW + 61, "wamid.masa-depan")] {
        let body = text_payload("6281234567890", idm, ts, &token);
        assert_eq!(
            h.handle(&v, Some(&sign(body.as_bytes())), body.as_bytes(), NOW),
            WebhookOutcome::Accepted(vec![MetaClass::Stale])
        );
    }
    let no_ts = br#"{"object":"whatsapp_business_account","entry":[{"changes":[{"field":"messages","value":{"messages":[{"from":"6281234567890","id":"wamid.x","type":"text","text":{"body":"RS-3333333333"}}]}}]}]}"#;
    assert_eq!(
        h.handle(&v, Some(&sign(no_ts)), no_ts, NOW),
        WebhookOutcome::Accepted(vec![MetaClass::Stale])
    );
    assert!(matches!(status(&v, &id), Status::Pending { .. }));
}

// trace: SRC-1981 (status, jenis lain, BSUID tanpa from), ADR-037 R-1
#[test]
fn statuses_other_types_and_missing_sender_are_ignored() {
    let statuses = br#"{"object":"whatsapp_business_account","entry":[{"changes":[{"field":"messages","value":{"messaging_product":"whatsapp","statuses":[{"id":"wamid.s","status":"delivered","timestamp":"1796000000","recipient_id":"6281234567890"}]}}]}]}"#;
    assert!(parse(statuses, NOW).is_empty());
    let image = format!(
        r#"{{"object":"whatsapp_business_account","entry":[{{"changes":[{{"field":"messages","value":{{"messages":[{{"from":"6281234567890","id":"wamid.i","timestamp":"{NOW}","type":"image","image":{{"id":"1"}}}}]}}}}]}}]}}"#
    );
    assert!(matches!(
        parse(image.as_bytes(), NOW).as_slice(),
        [Parsed::Skipped(MetaClass::NotText)]
    ));
    let other_field = br#"{"object":"whatsapp_business_account","entry":[{"changes":[{"field":"account_update","value":{}}]}]}"#;
    assert!(parse(other_field, NOW).is_empty());
    let page = br#"{"object":"page","entry":[]}"#;
    assert!(matches!(
        parse(page, NOW).as_slice(),
        [Parsed::Skipped(MetaClass::Malformed)]
    ));
    // Tanpa from (hanya BSUID), negara lain, dan bentuk lokal: tanpa nomor pengirim.
    for from in [
        None,
        Some("16505551234"),
        Some("081234567890"),
        Some("62-812"),
    ] {
        let from_json = from.map_or(String::new(), |f| format!(r#""from":"{f}","#));
        let body = format!(
            r#"{{"object":"whatsapp_business_account","entry":[{{"changes":[{{"field":"messages","value":{{"messages":[{{{from_json}"from_user_id":"US.1","id":"wamid.b","timestamp":"{NOW}","type":"text","text":{{"body":"RS-3333333333"}}}}]}}}}]}}]}}"#
        );
        match parse(body.as_bytes(), NOW).as_slice() {
            [Parsed::Message(m)] => assert!(m.sender.is_none(), "{from:?}"),
            _ => panic!("{from:?}"),
        }
    }
    // Nomor +62 dinormalkan ke bentuk simpan.
    let ok = text_payload("6281234567890", "wamid.n", NOW, "x");
    match parse(ok.as_bytes(), NOW).as_slice() {
        [Parsed::Message(m)] => assert_eq!(m.sender.as_ref().map(|s| s.expose()), Some(PHONE)),
        _ => panic!("pesan teks"),
    }
}

// trace: KEPUTUSAN-1849 (simulator tidak ada pada mode penyedia)
#[test]
fn provider_mode_refuses_simulated_messages() {
    let v = verifier();
    let _ = issue(&v);
    assert_eq!(
        v.simulate(&otp_relay::reverse::SimulatedMessage {
            sender: PHONE.into(),
            text: "RS-3333333333".into(),
        }),
        InboundClass::Invalid
    );
}

// trace: TD-785 (meta.rs:113 lama: satu pesan tanpa `id` menggugurkan seluruh batch)
#[test]
fn one_malformed_item_does_not_drop_the_batch() {
    let h = hook();
    let v = verifier();
    let (id, token) = issue(&v);
    let body = format!(
        r#"{{"object":"whatsapp_business_account","entry":[
            {{"changes":"bukan-larik"}},
            {{"changes":[{{"field":"messages","value":{{"messages":{{"bukan":"larik"}}}}}}]}},
            {{"changes":[{{"field":"messages","value":{{"messages":[
                {{"from":"6281234567890","timestamp":"{NOW}","type":"text","text":{{"body":"{token}"}}}},
                {{"from":"6281234567890","id":"","timestamp":"{NOW}","type":"text","text":{{"body":"{token}"}}}},
                {{"from":"6281234567890","id":7,"timestamp":"{NOW}","type":"text","text":{{"body":"{token}"}}}},
                {{"from":"6281234567890","id":"wamid.t","timestamp":"{NOW}","type":"text","text":{{"isi":"lain"}}}},
                "bukan-objek",
                {{"from":"6281234567890","id":"wamid.ok","timestamp":"{NOW}","type":"text","text":{{"body":"{token}"}}}}
            ]}}}}]}}]}}"#
    );
    assert_eq!(
        h.handle(&v, Some(&sign(body.as_bytes())), body.as_bytes(), NOW),
        WebhookOutcome::Accepted(vec![
            MetaClass::Malformed,
            MetaClass::Malformed,
            MetaClass::Malformed,
            MetaClass::Malformed,
            MetaClass::Malformed,
            MetaClass::Malformed,
            MetaClass::Malformed,
            MetaClass::Inbound(InboundClass::Verified),
        ])
    );
    assert!(matches!(status(&v, &id), Status::Verified { .. }));
}

// trace: ADR-037 butir 8a (rahasia dari konfigurasi: verify token >= 32 karakter tampak, App Secret <= 256 byte)
#[test]
fn config_secrets_are_checked_and_header_shape_is_checked_without_body() {
    let strong = b"verify-token-uji-sintetis-0000000000";
    assert!(MetaWebhook::from_config(SECRET, strong).is_ok());
    for (secret, token) in [
        (SECRET, VERIFY),
        (SECRET, b"verify token uji sintetis 00000000000".as_slice()),
        (b"".as_slice(), strong.as_slice()),
        (&[b'a'; 257][..], strong.as_slice()),
    ] {
        assert!(MetaWebhook::from_config(secret, token).is_err());
    }
    use otp_relay::meta::signature_header_well_formed as shape;
    assert!(shape(&format!("sha256={}", "a".repeat(64))));
    assert!(shape(&format!("sha256={}", "A".repeat(64))));
    for bad in [
        String::new(),
        "sha256=".into(),
        format!("sha256={}", "a".repeat(63)),
        format!("sha256={}", "a".repeat(65)),
        format!("sha256={}", "g".repeat(64)),
        format!("SHA256={}", "a".repeat(64)),
        format!("sha1={}", "a".repeat(64)),
    ] {
        assert!(!shape(&bad), "{bad}");
    }
}
