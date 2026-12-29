//! SQL pencarian tenaga kesehatan oleh pasien (US-303): hanya tabel milik modul `practitioner` (`health_worker` A4.1,
//! `health_worker_license` A4.2, `consultation_rate` A4.5, `consultation_slot` A4.8). Syarat tampil di tabel modul ini
//! (bagian "siap melayani" AB-54 yang datanya milik modul ini) sama untuk daftar, detail, dan slot:
//!
//! - profil belum terhapus (ADR-003) dan `verification_status = 'approved'` (terverifikasi, US-203 AC1; US-202 AC2:
//!   Menunggu verifikasi/Ditolak tidak tampil);
//! - izin berlaku: STR yang disetujui, dan SIP yang disetujui dengan tanggal berakhir hari ini atau sesudahnya menurut
//!   tanggal WIB (US-204 AC2; tanggal pembanding sama dengan pendaftaran US-202 AC3);
//! - klinik penaung termasuk `clinics` (klinik yang tampil, dari `catalog::api`);
//! - per jenis (chat/video): tarif berlaku = baris `consultation_rate` terbaru dengan `effective_from <= now()` (pola
//!   berlaku-mulai DD §0.8; jenis tanpa tarif tidak dapat dipesan, US-301 AC2), dan slot terdekat = slot kosong
//!   (`booked_order_id IS NULL`, tidak terhapus) yang masih dapat dipesan menurut [`SlotRule`] (batas waktu
//!   `min(start + PB-02, end − PB-03) >= now + M`, KEPUTUSAN-2282/TD-1204; tidak sedang ditahan pesanan lain, TD-1002;
//!   durasi kelipatan menit penuh dan paling lama batas pemesanan, sama dengan `slot_minutes` pemesanan).
//!   Slot yang sudah mulai tetapi masih sebelum batas itu tetap tampil (sama dengan pemesanan, ADR-038 Q2 = C). Slot
//!   terdekat satu jenis hanya dibaca bila
//!   tarif berlakunya tidak melebihi tarif tertinggi yang harga bayarnya dapat dihitung di klinik itu
//!   ([`ClinicFilter::max_fee_idr`]), supaya slot terdekat kartu (kunci urutan) sama dengan hasil pemeriksaan harga
//!   pemanggil (KEPUTUSAN-2023);
//! - profesi bertanda PPN `exempt` (KEPUTUSAN-2287; profesi lain ditolak pemesanan `3213`, jadi tidak ditawarkan);
//! - minimal satu jenis punya tarif berlaku **dan** slot yang dapat dipesan (US-303 AC1).
//!
//! Status akun aktif (modul `identity`) dan harga bayar (margin modul `catalog`) diperiksa pemanggil. Kolom data
//! pribadi tenaga kesehatan selain nama (telepon, nomor STR/SIP, berkas) tidak pernah dibaca di sini.

use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Satu tenaga kesehatan yang lolos syarat tabel modul ini beserta tarif berlaku dan slot terdekat per jenis. Kolom
/// tarif dan slot satu jenis `None` bila jenis itu tidak punya tarif berlaku; slot `None` bila tanpa slot kosong di
/// masa depan atau tarifnya tidak dapat diberi harga bayar.
pub(super) struct CandidateRow {
    pub(super) id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) full_name: String,
    pub(super) profession: String,
    pub(super) chat_fee_idr: Option<i64>,
    pub(super) chat_duration_minutes: Option<i32>,
    pub(super) chat_next_start_at: Option<OffsetDateTime>,
    pub(super) video_fee_idr: Option<i64>,
    pub(super) video_duration_minutes: Option<i32>,
    pub(super) video_next_start_at: Option<OffsetDateTime>,
    /// Slot kosong terdekat di antara kedua jenis (kunci urutan pertama).
    pub(super) next_slot_start_at: OffsetDateTime,
}

/// Klinik yang tampil beserta tarif tertinggi yang harga bayarnya dapat dihitung (indeks sejajar).
pub(super) struct ClinicFilter<'a> {
    pub(super) ids: &'a [Uuid],
    pub(super) max_fee_idr: &'a [i64],
}

/// Posisi keyset `(slot terdekat, nama, ID)` baris terakhir yang sudah dibaca, dibawa utuh oleh cursor.
pub(super) struct After<'a> {
    pub(super) next_slot_start_at: OffsetDateTime,
    pub(super) full_name: &'a str,
    pub(super) id: Uuid,
}

/// Syarat slot dan profesi yang dapat dipesan, dari modul pemilik aturannya (US-304; TD-1002, TD-1204): batas waktu
/// `ordering::api::ConsultationSlotCutoff`, slot yang sedang ditahan, dan profesi bertanda PPN `exempt`.
pub(super) struct SlotRule<'a> {
    /// PB-02 dalam mikrodetik.
    pub(super) patient_late_us: i64,
    /// PB-03 dalam mikrodetik.
    pub(super) practitioner_late_us: i64,
    /// Slot tampil bila `min(start + PB-02, end − PB-03) >= min_deadline`.
    pub(super) min_deadline: OffsetDateTime,
    /// Batas bawah `start_at` untuk indeks (`min_deadline − PB-02`; tidak mengubah hasil).
    pub(super) earliest_start: OffsetDateTime,
    /// Slot yang penahanannya masih menghalangi pemesanan.
    pub(super) blocked_slots: &'a [Uuid],
    /// Durasi slot terpanjang yang dapat dipesan dalam mikrodetik; durasi juga wajib kelipatan menit penuh (sama dengan
    /// pemesanan `slot_minutes`, TD-1002).
    pub(super) max_slot_duration_us: i64,
    /// Kode profesi yang dapat dipesan (tanda PPN `exempt`).
    pub(super) professions: &'a [String],
}

/// Filter yang sudah divalidasi. Pola nama `ILIKE` sudah di-escape dan dibungkus `%...%`.
pub(super) struct CandidateSearch<'a> {
    /// Syarat slot dan profesi yang dapat dipesan.
    pub(super) rule: &'a SlotRule<'a>,
    /// Klinik penaung yang tampil untuk pasien.
    pub(super) clinics: ClinicFilter<'a>,
    /// Nilai kolom `profession`; `None` = semua jenis.
    pub(super) profession: Option<&'a str>,
    pub(super) name_pattern: Option<&'a str>,
    /// Hanya satu tenaga kesehatan (detail); `None` = daftar.
    pub(super) only_id: Option<Uuid>,
    /// Posisi terakhir yang sudah dibaca; urutan `(next_slot_start_at, full_name, id)`.
    pub(super) after: Option<After<'a>>,
    pub(super) fetch: i64,
}

/// Tenaga kesehatan yang lolos syarat di atas, urut slot kosong terdekat, lalu nama, lalu ID (KEPUTUSAN-2023). Posisi
/// `after` dibandingkan apa adanya tanpa membaca ulang baris tenaga kesehatannya, sehingga cursor tetap berlaku
/// walaupun tenaga kesehatan itu tidak lagi tampil.
pub(super) async fn candidates(
    pool: &PgPool,
    s: &CandidateSearch<'_>,
) -> Result<Vec<CandidateRow>, sqlx::Error> {
    let (after_slot, after_name, after_id) = match &s.after {
        Some(a) => (Some(a.next_slot_start_at), Some(a.full_name), Some(a.id)),
        None => (None, None, None),
    };
    sqlx::query_as!(
        CandidateRow,
        r#"SELECT hw.id, hw.account_id, hw.partner_id, hw.full_name, hw.profession,
                  cr.fee_idr AS "chat_fee_idr?", cr.duration_minutes AS "chat_duration_minutes?",
                  cs.start_at AS "chat_next_start_at?",
                  vr.fee_idr AS "video_fee_idr?", vr.duration_minutes AS "video_duration_minutes?",
                  vs.start_at AS "video_next_start_at?",
                  LEAST(cs.start_at, vs.start_at) AS "next_slot_start_at!"
           FROM app.health_worker hw
           JOIN unnest($1::uuid[], $2::bigint[]) AS pc(partner_id, max_fee_idr) ON pc.partner_id = hw.partner_id
           LEFT JOIN LATERAL (
                SELECT r.fee_idr, r.duration_minutes FROM app.consultation_rate r
                 WHERE r.health_worker_id = hw.id AND r.consultation_mode = 'chat' AND r.deleted_at IS NULL
                   AND r.effective_from <= now()
                 ORDER BY r.effective_from DESC LIMIT 1) cr ON true
           LEFT JOIN LATERAL (
                SELECT sl.start_at FROM app.consultation_slot sl
                 WHERE sl.health_worker_id = hw.id AND sl.consultation_mode = 'chat' AND sl.deleted_at IS NULL
                   AND sl.booked_order_id IS NULL AND sl.start_at >= $13
                   AND LEAST(sl.start_at + $10::bigint * interval '1 microsecond',
                             sl.end_at - $11::bigint * interval '1 microsecond') >= $12
                   AND sl.id <> ALL($14::uuid[])
                   AND sl.end_at - sl.start_at <= $16::bigint * interval '1 microsecond'
                   AND mod(extract(epoch FROM sl.end_at - sl.start_at) * 1000000, 60000000) = 0
                 ORDER BY sl.start_at LIMIT 1) cs ON cr.fee_idr <= pc.max_fee_idr
           LEFT JOIN LATERAL (
                SELECT r.fee_idr, r.duration_minutes FROM app.consultation_rate r
                 WHERE r.health_worker_id = hw.id AND r.consultation_mode = 'video' AND r.deleted_at IS NULL
                   AND r.effective_from <= now()
                 ORDER BY r.effective_from DESC LIMIT 1) vr ON true
           LEFT JOIN LATERAL (
                SELECT sl.start_at FROM app.consultation_slot sl
                 WHERE sl.health_worker_id = hw.id AND sl.consultation_mode = 'video' AND sl.deleted_at IS NULL
                   AND sl.booked_order_id IS NULL AND sl.start_at >= $13
                   AND LEAST(sl.start_at + $10::bigint * interval '1 microsecond',
                             sl.end_at - $11::bigint * interval '1 microsecond') >= $12
                   AND sl.id <> ALL($14::uuid[])
                   AND sl.end_at - sl.start_at <= $16::bigint * interval '1 microsecond'
                   AND mod(extract(epoch FROM sl.end_at - sl.start_at) * 1000000, 60000000) = 0
                 ORDER BY sl.start_at LIMIT 1) vs ON vr.fee_idr <= pc.max_fee_idr
           WHERE hw.deleted_at IS NULL AND hw.verification_status = 'approved'
             AND hw.profession = ANY($15::text[])
             AND ($3::text IS NULL OR hw.profession = $3)
             AND ($4::text IS NULL OR hw.full_name ILIKE $4 ESCAPE '\')
             AND ($5::uuid IS NULL OR hw.id = $5)
             AND EXISTS (
                   SELECT 1 FROM app.health_worker_license l
                    WHERE l.health_worker_id = hw.id AND l.deleted_at IS NULL
                      AND l.document_type_code = 'str' AND l.review_status = 'approved')
             AND EXISTS (
                   SELECT 1 FROM app.health_worker_license l
                    WHERE l.health_worker_id = hw.id AND l.deleted_at IS NULL
                      AND l.document_type_code = 'sip' AND l.review_status = 'approved'
                      AND l.expires_on >= (now() AT TIME ZONE 'Asia/Jakarta')::date)
             AND LEAST(cs.start_at, vs.start_at) IS NOT NULL
             AND ($6::timestamptz IS NULL
                  OR (LEAST(cs.start_at, vs.start_at), hw.full_name, hw.id) > ($6::timestamptz, $7::text, $8::uuid))
           ORDER BY LEAST(cs.start_at, vs.start_at), hw.full_name, hw.id
           LIMIT $9"#,
        s.clinics.ids,
        s.clinics.max_fee_idr,
        s.profession,
        s.name_pattern,
        s.only_id,
        after_slot,
        after_name,
        after_id,
        s.fetch,
        s.rule.patient_late_us,
        s.rule.practitioner_late_us,
        s.rule.min_deadline,
        s.rule.earliest_start,
        s.rule.blocked_slots,
        s.rule.professions,
        s.rule.max_slot_duration_us,
    )
    .fetch_all(pool)
    .await
}

/// Satu slot kosong yang masih dapat dipesan.
pub(super) struct SlotRow {
    pub(super) id: Uuid,
    pub(super) consultation_mode: String,
    pub(super) start_at: OffsetDateTime,
    pub(super) end_at: OffsetDateTime,
}

/// Slot kosong tenaga kesehatan `health_worker_id` yang masih dapat dipesan menurut `rule` untuk jenis `modes`, urut
/// waktu mulai lalu ID. Cursor = ID slot terakhir halaman sebelumnya; cursor yang bukan slot tenaga kesehatan ini
/// menghasilkan halaman kosong.
pub(super) async fn open_slots(
    pool: &PgPool,
    health_worker_id: Uuid,
    modes: &[String],
    after: Option<Uuid>,
    fetch: i64,
    rule: &SlotRule<'_>,
) -> Result<Vec<SlotRow>, sqlx::Error> {
    sqlx::query_as!(
        SlotRow,
        r#"SELECT sl.id, sl.consultation_mode, sl.start_at, sl.end_at
           FROM app.consultation_slot sl
           WHERE sl.health_worker_id = $1 AND sl.deleted_at IS NULL AND sl.booked_order_id IS NULL
             AND sl.start_at >= $8 AND sl.consultation_mode = ANY($2::text[])
             AND LEAST(sl.start_at + $5::bigint * interval '1 microsecond',
                       sl.end_at - $6::bigint * interval '1 microsecond') >= $7
             AND sl.id <> ALL($9::uuid[])
             AND sl.end_at - sl.start_at <= $10::bigint * interval '1 microsecond'
             AND mod(extract(epoch FROM sl.end_at - sl.start_at) * 1000000, 60000000) = 0
             AND ($3::uuid IS NULL
                  OR (sl.start_at, sl.id) > (SELECT c.start_at, c.id FROM app.consultation_slot c
                                              WHERE c.id = $3 AND c.health_worker_id = $1))
           ORDER BY sl.start_at, sl.id
           LIMIT $4"#,
        health_worker_id,
        modes,
        after,
        fetch,
        rule.patient_late_us,
        rule.practitioner_late_us,
        rule.min_deadline,
        rule.earliest_start,
        rule.blocked_slots,
        rule.max_slot_duration_us,
    )
    .fetch_all(pool)
    .await
}
