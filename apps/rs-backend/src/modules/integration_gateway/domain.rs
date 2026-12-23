//! Aturan kontrak Partner Integration API v1 (US-1401, US-1402; ADR-014 butir 4 dan 7): batas pesan, format kunci
//! idempotensi, hash permintaan, dan validasi slot. Semua isian satu pesan diperiksa sebelum apa pun diterapkan; satu
//! isian salah menolak seluruh pesan (ADR-014 butir 4, US-1402 AC2). Galat hanya memuat nama isian dan kode aturan,
//! tidak pernah nilai dari pesan rekanan.

use crate::modules::catalog::api::SlotUpsert;
use envelope::FieldError;
use std::collections::HashSet;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Batas badan pesan masuk (ADR-014 butir 7: batas ukuran pesan). Angka teknis: snapshot 2.000 slot muat di dalamnya.
pub const MAX_BODY_BYTES: usize = 512 * 1024;
/// Batas jumlah butir (simpan + hapus) satu pesan perubahan slot.
pub const MAX_CHANGE_ITEMS: usize = 500;
/// Batas jumlah slot satu snapshot layanan.
pub const MAX_SNAPSHOT_ITEMS: usize = 2_000;
/// Batas atas kuota dan sisa kuota per slot (pengaman nilai, bukan aturan bisnis).
pub const MAX_QUOTA: i64 = 100_000;
/// Masa simpan kunci idempotensi pesan masuk (ADR-014 butir 4, DD A18.3).
pub const IDEMPOTENCY_TTL: time::Duration = time::Duration::days(7);
/// Panjang maksimum kunci idempotensi.
pub const MAX_IDEMPOTENCY_KEY_LEN: usize = 128;
/// Panjang maksimum ID rekanan (slot dan layanan).
pub const MAX_EXTERNAL_ID_LEN: usize = 64;

/// Kunci idempotensi sah: 1-128 karakter ASCII terlihat (`!` sampai `~`), sama dengan CHECK DD A18.3.
pub fn valid_idempotency_key(raw: &str) -> bool {
    (1..=MAX_IDEMPOTENCY_KEY_LEN).contains(&raw.len())
        && raw.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// ID rekanan sah: huruf, angka, `.`, `_`, `:`, `-`, diawali huruf atau angka, 1-64 karakter (aman di path tanpa
/// pengodean; sama dengan CHECK DD A7.4).
pub fn valid_external_id(raw: &str) -> bool {
    let mut bytes = raw.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    raw.len() <= MAX_EXTERNAL_ID_LEN
        && first.is_ascii_alphanumeric()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

/// Bentuk baku ID layanan dari rekanan (TD-1080 butir 2, KEPUTUSAN-2061): ID berbentuk UUID bertanda hubung
/// (36 karakter, huruf besar atau kecil) disimpan dalam huruf kecil, sama dengan cara Ruang Sehat menuliskan ID pilihan
/// layanan, sehingga slot rekanan yang mengirim UUID huruf besar tetap terpetakan ke pilihan layanannya. ID lain
/// (milik sistem rekanan sendiri) tidak diubah. Hanya untuk ID yang sudah lolos [`valid_external_id`].
pub fn canonical_service_external_id(raw: &str) -> String {
    let b = raw.as_bytes();
    let uuid_shaped = b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        });
    if uuid_shaped {
        raw.to_ascii_lowercase()
    } else {
        raw.to_owned()
    }
}

/// Hash permintaan untuk kunci idempotensi (KEPUTUSAN-126): SHA-256 atas metode, path persis, dan byte badan asli,
/// sehingga kunci yang sama untuk path atau isi lain menjadi konflik `3006`.
pub fn request_hash(method: &str, path: &str, body: &[u8]) -> [u8; 32] {
    let mut buf = Vec::with_capacity(method.len() + path.len() + body.len() + 2);
    buf.extend_from_slice(method.as_bytes());
    buf.push(b'\n');
    buf.extend_from_slice(path.as_bytes());
    buf.push(b'\n');
    buf.extend_from_slice(body);
    crypto::sha256(&buf)
}

/// Satu slot di pesan rekanan sebelum validasi.
#[derive(Debug, Clone)]
pub struct RawSlot<'a> {
    /// `external_id`.
    pub external_id: &'a str,
    /// `service_external_id` (untuk snapshot diambil dari path).
    pub service_external_id: &'a str,
    /// `start_at` (RFC 3339 dengan offset).
    pub start_at: &'a str,
    /// `end_at` (RFC 3339 dengan offset).
    pub end_at: &'a str,
    /// `capacity`.
    pub capacity: Option<i64>,
    /// `available_count`.
    pub available_count: Option<i64>,
}

fn err(field: String, code: &str, message: &str) -> FieldError {
    FieldError::new(field, code, message)
}

fn instant(raw: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(raw, &Rfc3339).ok()
}

fn quota(v: Option<i64>, field: String, errors: &mut Vec<FieldError>) -> Option<i32> {
    match v {
        None => None,
        Some(n) if (0..=MAX_QUOTA).contains(&n) => i32::try_from(n).ok(),
        Some(_) => {
            errors.push(err(field, "out_of_range", "Harus 0 sampai 100000"));
            None
        }
    }
}

/// Memvalidasi satu slot; `prefix` = jalur isian (misalnya `upserts[3]`). `service_field` = nama isian layanan di
/// pesan, `None` bila layanan dari path (sudah divalidasi pemanggil).
fn slot(
    raw: &RawSlot<'_>,
    prefix: &str,
    service_field: Option<&str>,
    errors: &mut Vec<FieldError>,
) -> Option<SlotUpsert> {
    let before = errors.len();
    if !valid_external_id(raw.external_id) {
        errors.push(err(
            format!("{prefix}.external_id"),
            "invalid_format",
            "ID slot tidak valid",
        ));
    }
    if let Some(f) = service_field
        && !valid_external_id(raw.service_external_id)
    {
        errors.push(err(
            format!("{prefix}.{f}"),
            "invalid_format",
            "ID layanan tidak valid",
        ));
    }
    let start = instant(raw.start_at);
    if start.is_none() {
        errors.push(err(
            format!("{prefix}.start_at"),
            "invalid_format",
            "Waktu RFC 3339 dengan zona tidak valid",
        ));
    }
    let end = instant(raw.end_at);
    if end.is_none() {
        errors.push(err(
            format!("{prefix}.end_at"),
            "invalid_format",
            "Waktu RFC 3339 dengan zona tidak valid",
        ));
    }
    if let (Some(s), Some(e)) = (start, end)
        && e <= s
    {
        errors.push(err(
            format!("{prefix}.end_at"),
            "invalid_range",
            "Waktu selesai harus setelah waktu mulai",
        ));
    }
    let capacity = quota(raw.capacity, format!("{prefix}.capacity"), errors);
    let available = quota(
        raw.available_count,
        format!("{prefix}.available_count"),
        errors,
    );
    if let (Some(c), Some(a)) = (capacity, available)
        && a > c
    {
        errors.push(err(
            format!("{prefix}.available_count"),
            "exceeds_capacity",
            "Sisa kuota melebihi kuota",
        ));
    }
    if errors.len() != before {
        return None;
    }
    Some(SlotUpsert {
        external_id: raw.external_id.to_owned(),
        service_external_id: canonical_service_external_id(raw.service_external_id),
        start_at: start?,
        end_at: end?,
        capacity,
        available_count: available,
    })
}

/// Pesan perubahan slot yang lolos validasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotChanges {
    /// Slot yang disimpan.
    pub upserts: Vec<SlotUpsert>,
    /// ID slot rekanan yang dihapus.
    pub removals: Vec<String>,
}

/// Memvalidasi pesan perubahan slot: 1-500 butir, ID slot tidak berulang di seluruh pesan.
pub fn slot_changes(
    upserts: &[RawSlot<'_>],
    removals: &[&str],
) -> Result<SlotChanges, Vec<FieldError>> {
    let mut errors = Vec::new();
    let total = upserts.len() + removals.len();
    if total == 0 || total > MAX_CHANGE_ITEMS {
        return Err(vec![err(
            "$".to_owned(),
            "invalid_size",
            "Pesan harus berisi 1 sampai 500 butir",
        )]);
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(upserts.len());
    for (i, raw) in upserts.iter().enumerate() {
        let prefix = format!("upserts[{i}]");
        if !seen.insert(raw.external_id) {
            errors.push(err(
                format!("{prefix}.external_id"),
                "duplicate",
                "ID slot berulang di pesan ini",
            ));
        }
        if let Some(s) = slot(raw, &prefix, Some("service_external_id"), &mut errors) {
            out.push(s);
        }
    }
    for (i, id) in removals.iter().enumerate() {
        let field = format!("removals[{i}].external_id");
        if !valid_external_id(id) {
            errors.push(err(field, "invalid_format", "ID slot tidak valid"));
        } else if !seen.insert(id) {
            errors.push(err(field, "duplicate", "ID slot berulang di pesan ini"));
        }
    }
    if errors.is_empty() {
        Ok(SlotChanges {
            upserts: out,
            removals: removals.iter().map(|s| (*s).to_owned()).collect(),
        })
    } else {
        Err(errors)
    }
}

/// Memvalidasi snapshot slot satu layanan: 0-2.000 slot, ID slot tidak berulang. `service_external_id` sudah
/// diperiksa pemanggil (path).
pub fn slot_snapshot(slots: &[RawSlot<'_>]) -> Result<Vec<SlotUpsert>, Vec<FieldError>> {
    if slots.len() > MAX_SNAPSHOT_ITEMS {
        return Err(vec![err(
            "slots".to_owned(),
            "invalid_size",
            "Snapshot paling banyak 2000 slot",
        )]);
    }
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(slots.len());
    for (i, raw) in slots.iter().enumerate() {
        let prefix = format!("slots[{i}]");
        if !seen.insert(raw.external_id) {
            errors.push(err(
                format!("{prefix}.external_id"),
                "duplicate",
                "ID slot berulang di pesan ini",
            ));
        }
        if let Some(s) = slot(raw, &prefix, None, &mut errors) {
            out.push(s);
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw<'a>(id: &'a str, start: &'a str, end: &'a str) -> RawSlot<'a> {
        RawSlot {
            external_id: id,
            service_external_id: "svc-1",
            start_at: start,
            end_at: end,
            capacity: Some(10),
            available_count: Some(3),
        }
    }

    const S: &str = "2027-03-01T09:00:00+07:00";
    const E: &str = "2027-03-01T09:30:00+07:00";

    #[test]
    fn idempotency_key_and_external_id_formats() {
        assert!(valid_idempotency_key("a"));
        assert!(valid_idempotency_key(&"k".repeat(128)));
        assert!(!valid_idempotency_key(&"k".repeat(129)));
        assert!(!valid_idempotency_key(""));
        assert!(!valid_idempotency_key("ada spasi"));
        assert!(!valid_idempotency_key("kunci\u{e9}"));
        assert!(valid_external_id("SLOT-2027.03:01_a"));
        assert!(!valid_external_id(""));
        assert!(!valid_external_id("-awal"));
        assert!(!valid_external_id("a/b"));
        assert!(!valid_external_id(&"a".repeat(65)));
    }

    // trace: TD-1080 butir 2, KEPUTUSAN-2061 (UUID pilihan layanan huruf besar tetap terpetakan)
    #[test]
    fn uuid_shaped_service_ids_are_lowercased_and_other_ids_are_kept() {
        let upper = "0193A1B2-C3D4-7E5F-8A9B-0C1D2E3F4A5B";
        assert_eq!(
            canonical_service_external_id(upper),
            "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"
        );
        let lower = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
        assert_eq!(canonical_service_external_id(lower), lower);
        // Bukan bentuk UUID bertanda hubung: ID milik rekanan dibiarkan apa adanya (huruf tidak diubah).
        for keep in [
            "SVC-Umum",
            "0193A1B2C3D47E5F8A9B0C1D2E3F4A5B",
            "0193A1B2-C3D4-7E5F-8A9B-0C1D2E3F4A5",
            "0193A1B2-C3D4-7E5F-8A9B-0C1D2E3F4A5BX",
            "0193A1B2:C3D4-7E5F-8A9B-0C1D2E3F4A5B",
            "0193A1B2-C3D4-7E5F-8A9B-0C1D2E3F4A5G",
        ] {
            assert_eq!(canonical_service_external_id(keep), keep);
        }
        let mut r = raw("s1", S, E);
        r.service_external_id = upper;
        let c = slot_changes(&[r.clone()], &[]).unwrap();
        assert_eq!(c.upserts[0].service_external_id, lower);
        assert_eq!(slot_snapshot(&[r]).unwrap()[0].service_external_id, lower);
    }

    #[test]
    fn hash_binds_method_path_and_body() {
        let h = request_hash("POST", "/partner/v1/slot-changes", b"{}");
        assert_eq!(h, request_hash("POST", "/partner/v1/slot-changes", b"{}"));
        assert_ne!(h, request_hash("PUT", "/partner/v1/slot-changes", b"{}"));
        assert_ne!(h, request_hash("POST", "/partner/v1/slot-changez", b"{}"));
        assert_ne!(h, request_hash("POST", "/partner/v1/slot-changes", b"{ }"));
    }

    #[test]
    fn valid_changes_are_converted_without_the_partner_id() {
        let c = slot_changes(&[raw("s1", S, E)], &["s2"]).unwrap();
        assert_eq!(c.upserts.len(), 1);
        assert_eq!(c.upserts[0].capacity, Some(10));
        assert_eq!(c.removals, vec!["s2".to_owned()]);
    }

    #[test]
    fn one_invalid_item_rejects_the_whole_message_with_field_paths_only() {
        let mut bad = raw("s2", E, S);
        bad.available_count = Some(11);
        let errors =
            slot_changes(&[raw("s1", S, E), bad, raw("s1", S, E)], &["s1", "x/y"]).unwrap_err();
        let fields: Vec<_> = errors
            .iter()
            .map(|e| (e.field.as_str(), e.code.as_str()))
            .collect();
        assert_eq!(
            fields,
            vec![
                ("upserts[1].end_at", "invalid_range"),
                ("upserts[1].available_count", "exceeds_capacity"),
                ("upserts[2].external_id", "duplicate"),
                ("removals[0].external_id", "duplicate"),
                ("removals[1].external_id", "invalid_format"),
            ]
        );
        // Nilai dari pesan tidak pernah ikut di galat.
        assert!(errors.iter().all(|e| !e.message.contains("x/y")));
    }

    #[test]
    fn size_limits_and_formats() {
        assert!(slot_changes(&[], &[]).is_err());
        let many: Vec<&str> = (0..501).map(|_| "s").collect();
        assert_eq!(
            slot_changes(&[], &many).unwrap_err()[0].code,
            "invalid_size"
        );
        let mut r = raw("s1", "2027-03-01 09:00", E);
        r.capacity = Some(-1);
        let errors = slot_changes(&[r], &[]).unwrap_err();
        let codes: Vec<_> = errors
            .iter()
            .map(|e| (e.field.as_str(), e.code.as_str()))
            .collect();
        assert_eq!(
            codes,
            vec![
                ("upserts[0].start_at", "invalid_format"),
                ("upserts[0].capacity", "out_of_range")
            ]
        );
        // Waktu tanpa offset ditolak (instan harus jelas, ADR-017).
        assert!(slot_changes(&[raw("s1", "2027-03-01T09:00:00", E)], &[]).is_err());
        assert_eq!(slot_snapshot(&[]).unwrap(), vec![]);
        assert!(slot_snapshot(&[raw("a", S, E), raw("a", S, E)]).is_err());
    }
}
