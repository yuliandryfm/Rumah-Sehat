//! Batas laju terdistribusi pendaftaran pasien dan kirim ulang verifikasi (F1-T50/F1-T51; US-101 AC2b; review
//! keamanan S2, KEPUTUSAN-497) terhadap Valkey efemeral (Docker). Tanpa Docker test GAGAL.
//!
//! Yang diuji: IPv6 diagregasi per /64 dan per /48; penolakan satu sumber atau satu /48 tidak menghabiskan anggaran
//! global (sehingga satu pemilik /48 tidak mengunci pendaftaran untuk semua orang); anggaran global menolak dengan
//! `first` sekali per jendela; penghitung dibagi antar instans; Valkey mati jatuh ke pembatas dalam proses.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod valkey_support;

use rs_backend::modules::identity::api::{
    DistributedLimiter, PatientRateDecision, PatientRateScope, RateLimitSettings,
};
use std::net::IpAddr;
use std::time::Duration;
use valkey_support::ValkeyContainer;

fn settings(per_source: u32, per_prefix48: u32, global: u32) -> RateLimitSettings {
    RateLimitSettings {
        per_source,
        per_prefix48,
        global,
        window: Duration::from_secs(3600),
    }
}

fn ip(s: &str) -> Option<IpAddr> {
    Some(s.parse().unwrap())
}

fn limiter(v: &ValkeyContainer, route: &'static str, s: RateLimitSettings) -> DistributedLimiter {
    DistributedLimiter::new(route, s, Some(v.client(Duration::from_secs(2))))
}

fn allowed(d: PatientRateDecision) -> bool {
    d == PatientRateDecision::Allowed
}

// trace: US-101 AC2b (agregasi IPv6 /64 per sumber dan /48 per situs), review keamanan S2
#[tokio::test]
async fn ipv6_is_limited_per_slash_64_and_aggregated_per_slash_48() {
    let v = ValkeyContainer::start();
    let l = limiter(&v, "/uji/ipv6", settings(2, 3, 1_000));
    // Dua alamat di /64 yang sama berbagi satu anggaran sumber (2).
    assert!(allowed(l.check(ip("2001:db8:1:1::1")).await));
    assert!(allowed(l.check(ip("2001:db8:1:1::2")).await));
    assert_eq!(
        l.check(ip("2001:db8:1:1::3")).await,
        PatientRateDecision::Limited {
            scope: PatientRateScope::Source,
            first: true
        }
    );
    // /64 berbeda di /48 yang sama: anggaran sumber baru, tetapi anggaran /48 (3) dihitung bersama.
    // Permintaan yang ditolak lapis sumber tidak menaikkan penghitung /48: baru dua yang lolos di /48 ini.
    assert!(allowed(l.check(ip("2001:db8:1:2::1")).await));
    assert_eq!(
        l.check(ip("2001:db8:1:3::1")).await,
        PatientRateDecision::Limited {
            scope: PatientRateScope::Prefix48,
            first: true
        },
        "pemilik /48 tidak mendapat anggaran baru dengan berganti /64"
    );
    // Penolakan berikutnya bukan yang pertama.
    assert_eq!(
        l.check(ip("2001:db8:1:4::1")).await,
        PatientRateDecision::Limited {
            scope: PatientRateScope::Prefix48,
            first: false
        }
    );
    // /48 lain dan IPv4 tidak terpengaruh.
    assert!(allowed(l.check(ip("2001:db8:2::1")).await));
    assert!(allowed(l.check(ip("203.0.113.9")).await));
}

// trace: review keamanan S2 (satu sumber atau /48 tidak boleh mengunci pendaftaran untuk semua orang)
#[tokio::test]
async fn one_abusive_source_or_prefix_cannot_exhaust_the_global_budget() {
    let v = ValkeyContainer::start();
    let l = limiter(&v, "/uji/global", settings(2, 4, 6));
    // Satu penyerang mengirim 200 permintaan: hanya 2 yang lolos dan dihitung global.
    let mut passed = 0;
    for _ in 0..200 {
        if allowed(l.check(ip("198.51.100.1")).await) {
            passed += 1;
        }
    }
    assert_eq!(passed, 2);
    // Satu /48 IPv6 berganti /64 terus: paling banyak 4 lolos (anggaran /48), 2 sudah ada dari sumber IPv4 di atas.
    let mut passed6 = 0;
    for n in 0..200u32 {
        if allowed(l.check(ip(&format!("2001:db8:9:{n:x}::1"))).await) {
            passed6 += 1;
        }
    }
    assert_eq!(passed6, 4);
    // Anggaran global (6) belum habis oleh penolakan: tersisa 0 tepat setelah 2 + 4 lolos, bukan jauh lebih awal.
    assert_eq!(
        l.check(ip("192.0.2.77")).await,
        PatientRateDecision::Limited {
            scope: PatientRateScope::Global,
            first: true
        },
        "anggaran global hanya dihabiskan oleh permintaan yang lolos"
    );
    assert_eq!(
        l.check(ip("192.0.2.78")).await,
        PatientRateDecision::Limited {
            scope: PatientRateScope::Global,
            first: false
        }
    );
}

// trace: review keamanan S2 (batas berlaku untuk semua instans api)
#[tokio::test]
async fn counters_are_shared_between_instances_and_routes_are_separate() {
    let v = ValkeyContainer::start();
    let s = settings(2, 20, 100);
    let a = limiter(&v, "/uji/register", s);
    let b = limiter(&v, "/uji/register", s);
    let other_route = limiter(&v, "/uji/resend", s);
    assert!(allowed(a.check(ip("203.0.113.5")).await));
    assert!(allowed(b.check(ip("203.0.113.5")).await));
    assert!(
        !allowed(a.check(ip("203.0.113.5")).await),
        "instans lain sudah memakai anggarannya"
    );
    assert!(!allowed(b.check(ip("203.0.113.5")).await));
    assert!(
        allowed(other_route.check(ip("203.0.113.5")).await),
        "rute lain punya anggaran sendiri"
    );
}

// trace: review keamanan S2 (Valkey mati: endpoint tetap melayani, batas per sumber dalam proses)
#[tokio::test]
async fn unavailable_valkey_falls_back_to_the_in_process_per_source_limit() {
    let down = valkey::Valkey::connect_lazy(&valkey::ValkeyConfig {
        url: valkey_support::dead_url(),
        op_timeout: Duration::from_millis(100),
    })
    .unwrap();
    let l = DistributedLimiter::new("/uji/down", settings(2, 20, 100), Some(down));
    assert!(allowed(l.check(ip("203.0.113.6")).await));
    assert!(allowed(l.check(ip("203.0.113.6")).await));
    assert!(!allowed(l.check(ip("203.0.113.6")).await));
    assert!(allowed(l.check(ip("203.0.113.7")).await));
}
