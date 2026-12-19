//! Akses data pendaftaran rekanan oleh Verifikator (US-205 AC1): `partner` (A5.1), `partner_capability` (A5.2),
//! `partner_license_document` (A5.3), dan ringkasan rekening settlement (`partner_bank_account`, A5.4) tanpa nomor.
//! Query default menyaring rekanan dan baris yang terhapus (ADR-003).

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::{Date, OffsetDateTime};

/// Satu rekanan di daftar pendaftaran beserta bahan tiga syarat tampil (US-205 AC2, ditampilkan saja).
pub(super) struct OnboardingRow {
    pub(super) id: Uuid,
    pub(super) legal_name: String,
    pub(super) display_name: String,
    pub(super) partner_type: String,
    pub(super) also_outlet: bool,
    pub(super) city_name: String,
    pub(super) province_name: String,
    pub(super) system_source: String,
    pub(super) lifecycle_status: String,
    pub(super) integration_status: String,
    pub(super) created_at: OffsetDateTime,
    /// Terakhir kali rekanan Aktif dikembalikan ke Menunggu verifikasi (KEPUTUSAN-1832); `None` = belum pernah.
    pub(super) reverification_requested_at: Option<OffsetDateTime>,
    /// Dokumen izin yang masih berlaku untuk diperiksa (bukan `superseded`).
    pub(super) document_count: i64,
    /// Dokumen yang sudah disetujui.
    pub(super) approved_document_count: i64,
    /// Margin `margin_rule` milik rekanan atau margin default berlaku (KEPUTUSAN-1310), sama dengan `repo::list_partners`.
    pub(super) margin_configured: bool,
}

pub(super) async fn list(pool: &PgPool) -> Result<Vec<OnboardingRow>, sqlx::Error> {
    sqlx::query_as!(
        OnboardingRow,
        r#"SELECT p.id, p.legal_name, p.display_name, p.partner_type,
                  EXISTS (SELECT 1 FROM app.partner_capability c
                           WHERE c.partner_id = p.id AND c.capability = 'outlet' AND c.deleted_at IS NULL)
                      AND p.partner_type = 'clinic' AS "also_outlet!",
                  p.city_name, p.province_name, p.system_source, p.lifecycle_status, p.integration_status,
                  p.created_at, p.reverification_requested_at,
                  (SELECT count(*) FROM app.partner_license_document d
                    WHERE d.partner_id = p.id AND d.deleted_at IS NULL
                      AND d.review_status <> 'superseded') AS "document_count!",
                  (SELECT count(*) FROM app.partner_license_document d
                    WHERE d.partner_id = p.id AND d.deleted_at IS NULL
                      AND d.review_status = 'approved') AS "approved_document_count!",
                  (EXISTS (SELECT 1 FROM app.margin_rule m
                            WHERE m.partner_id = p.id AND m.deleted_at IS NULL AND m.effective_from <= now())
                   OR EXISTS (SELECT 1 FROM app.default_margin dm
                               WHERE dm.deleted_at IS NULL AND dm.effective_from <= now()))
                      AS "margin_configured!"
           FROM app.partner p
           WHERE p.deleted_at IS NULL
           ORDER BY p.created_at DESC, p.id DESC"#,
    )
    .fetch_all(pool)
    .await
}

/// Data rekanan untuk halaman detail pendaftaran.
pub(super) struct PartnerRow {
    pub(super) id: Uuid,
    pub(super) legal_name: String,
    pub(super) display_name: String,
    pub(super) partner_type: String,
    pub(super) address_line: String,
    pub(super) province_name: String,
    pub(super) city_name: String,
    pub(super) postal_code: Option<String>,
    pub(super) time_zone: String,
    pub(super) system_source: String,
    pub(super) lifecycle_status: String,
    /// Alasan penolakan pendaftaran (US-205 AC2) atau penonaktifan (US-207 AC1).
    pub(super) status_reason: Option<String>,
    pub(super) integration_status: String,
    pub(super) created_at: OffsetDateTime,
    /// Terakhir kali rekanan Aktif dikembalikan ke Menunggu verifikasi (KEPUTUSAN-1832); `None` = belum pernah.
    pub(super) reverification_requested_at: Option<OffsetDateTime>,
    pub(super) margin_configured: bool,
    /// Rekening Aktif (4 digit terakhir) dan ada rekening Menunggu persetujuan (CR-057 Paket 1, diisi Keuangan).
    pub(super) active_account_last4: Option<String>,
    pub(super) has_pending_account: bool,
}

pub(super) async fn partner(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<PartnerRow>, sqlx::Error> {
    sqlx::query_as!(
        PartnerRow,
        r#"SELECT p.id, p.legal_name, p.display_name, p.partner_type, p.address_line, p.province_name,
                  p.city_name, p.postal_code, p.time_zone, p.system_source, p.lifecycle_status,
                  p.status_reason, p.integration_status, p.created_at, p.reverification_requested_at,
                  (EXISTS (SELECT 1 FROM app.margin_rule m
                            WHERE m.partner_id = p.id AND m.deleted_at IS NULL AND m.effective_from <= now())
                   OR EXISTS (SELECT 1 FROM app.default_margin dm
                               WHERE dm.deleted_at IS NULL AND dm.effective_from <= now()))
                      AS "margin_configured!",
                  (SELECT a.account_number_last4::text FROM app.partner_bank_account a
                    WHERE a.partner_id = p.id AND a.approval_status = 'active' AND a.deleted_at IS NULL)
                      AS "active_account_last4?",
                  EXISTS (SELECT 1 FROM app.partner_bank_account x
                           WHERE x.partner_id = p.id AND x.approval_status = 'pending_approval'
                             AND x.deleted_at IS NULL) AS "has_pending_account!"
           FROM app.partner p
           WHERE p.id = $1 AND p.deleted_at IS NULL"#,
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Kemampuan rekanan yang belum terhapus (DD A5.2), urut kode.
pub(super) async fn capabilities(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT capability FROM app.partner_capability \
          WHERE partner_id = $1 AND deleted_at IS NULL ORDER BY capability",
        partner_id,
    )
    .fetch_all(conn)
    .await
}

/// Dokumen izin usaha rekanan (tanpa yang terhapus). Berkas (`stored_file`, milik modul platform) tidak dibaca di
/// sini; jenis dan ukurannya terbit bersama URL unduh.
pub(super) struct LicenseDocumentRow {
    pub(super) id: Uuid,
    pub(super) document_type_code: String,
    pub(super) document_number: Option<String>,
    pub(super) issued_on: Option<Date>,
    pub(super) expires_on: Option<Date>,
    pub(super) review_status: String,
    pub(super) reviewed_at: Option<OffsetDateTime>,
    pub(super) rejection_reason: Option<String>,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn license_documents(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Vec<LicenseDocumentRow>, sqlx::Error> {
    sqlx::query_as!(
        LicenseDocumentRow,
        "SELECT id, document_type_code, document_number, issued_on, expires_on, review_status, reviewed_at, \
                rejection_reason, created_at \
           FROM app.partner_license_document \
          WHERE partner_id = $1 AND deleted_at IS NULL \
          ORDER BY created_at, id",
        partner_id,
    )
    .fetch_all(conn)
    .await
}

/// Rekanan dan berkas satu dokumen izin; dokumen atau rekanan terhapus = tidak ada.
pub(super) async fn license_document_file(
    pool: &PgPool,
    document_id: Uuid,
) -> Result<Option<(Uuid, Uuid)>, sqlx::Error> {
    let r = sqlx::query!(
        "SELECT d.partner_id, d.file_id FROM app.partner_license_document d \
           JOIN app.partner p ON p.id = d.partner_id \
          WHERE d.id = $1 AND d.deleted_at IS NULL AND p.deleted_at IS NULL",
        document_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(r.map(|r| (r.partner_id, r.file_id)))
}

/// Rekanan baru dari pendaftaran Verifikator: Menunggu verifikasi, integrasi belum dimulai (US-205 AC1, US-1405 AC1).
pub(super) struct NewPartner<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) legal_name: &'a str,
    pub(super) display_name: &'a str,
    pub(super) partner_type: &'a str,
    pub(super) address_line: &'a str,
    pub(super) province_name: &'a str,
    pub(super) city_name: &'a str,
    pub(super) postal_code: Option<&'a str>,
    pub(super) time_zone: &'a str,
    pub(super) system_source: &'a str,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_partner(
    conn: &mut PgConnection,
    p: &NewPartner<'_>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.partner (id, created_by, updated_by, legal_name, display_name, partner_type, address_line, \
                                  province_name, city_name, postal_code, time_zone, system_source, lifecycle_status, \
                                  integration_status, integration_status_changed_at) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'pending_verification', 'not_started', $12) \
         RETURNING created_at",
        p.id,
        p.created_by,
        p.legal_name,
        p.display_name,
        p.partner_type,
        p.address_line,
        p.province_name,
        p.city_name,
        p.postal_code,
        p.time_zone,
        p.system_source,
        p.now,
    )
    .fetch_one(conn)
    .await
}

pub(super) async fn insert_capability(
    conn: &mut PgConnection,
    partner_id: Uuid,
    capability: &str,
    created_by: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.partner_capability (id, created_by, updated_by, partner_id, capability) \
         VALUES ($1, $2, $2, $3, $4)",
        foundation::new_id(),
        created_by,
        partner_id,
        capability,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Dokumen izin baru (Menunggu pemeriksaan).
pub(super) struct NewLicenseDocument<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) document_type_code: &'a str,
    pub(super) document_number: Option<&'a str>,
    pub(super) issued_on: Option<Date>,
    pub(super) expires_on: Option<Date>,
    pub(super) file_id: Uuid,
}

pub(super) async fn insert_license_document(
    conn: &mut PgConnection,
    d: &NewLicenseDocument<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.partner_license_document (id, created_by, updated_by, partner_id, document_type_code, \
                                                   document_number, issued_on, expires_on, file_id, review_status) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $8, 'pending')",
        d.id,
        d.created_by,
        d.partner_id,
        d.document_type_code,
        d.document_number,
        d.issued_on,
        d.expires_on,
        d.file_id,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Status siklus hidup rekanan terkunci untuk hapus lunak.
pub(super) struct DeletableRow {
    pub(super) lifecycle_status: String,
    /// Rekanan pernah Aktif lalu dikembalikan ke verifikasi (KEPUTUSAN-1832): tidak boleh dihapus lewat jalur ini.
    pub(super) reverified: bool,
}

/// Mengunci rekanan yang belum terhapus FOR UPDATE lalu mengembalikan status siklus hidupnya. Kontrak TD-92 (review DBA
/// C-1): hapus lunak rekanan berjalan di transaksi yang memegang kunci baris ini, sehingga bentrok dengan `FOR SHARE`
/// di pengisian layanan (`repo::lock_partner`) dan rekening settlement (`finance_repo::lock_partner_legal_name`).
pub(super) async fn lock_partner_for_delete(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<DeletableRow>, sqlx::Error> {
    sqlx::query_as!(
        DeletableRow,
        r#"SELECT lifecycle_status, reverification_requested_at IS NOT NULL AS "reverified!"
             FROM app.partner WHERE id = $1 AND deleted_at IS NULL FOR UPDATE"#,
        id,
    )
    .fetch_optional(conn)
    .await
}

pub(super) async fn soft_delete_partner(
    conn: &mut PgConnection,
    id: Uuid,
    by: Uuid,
    reason: &str,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE app.partner SET deleted_at = $3, deleted_by = $2, delete_reason = $4, updated_at = $3, updated_by = $2 \
          WHERE id = $1 AND deleted_at IS NULL",
        id,
        by,
        now,
        reason,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Rekanan pemilik dokumen izin yang belum terhapus (dokumen atau rekanan terhapus = tidak ada). Tanpa kunci; pemanggil
/// lalu mengunci rekanan (`lock_partner_for_delete`) dan dokumennya (`lock_license_document`), selalu urutan itu.
pub(super) async fn license_document_partner(
    conn: &mut PgConnection,
    document_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT d.partner_id FROM app.partner_license_document d \
           JOIN app.partner p ON p.id = d.partner_id \
          WHERE d.id = $1 AND d.deleted_at IS NULL AND p.deleted_at IS NULL",
        document_id,
    )
    .fetch_optional(conn)
    .await
}

/// Status pemeriksaan dan tanggal berakhir satu dokumen izin milik `partner_id`, dikunci FOR UPDATE.
pub(super) struct LockedDocument {
    pub(super) review_status: String,
    pub(super) expires_on: Option<Date>,
}

pub(super) async fn lock_license_document(
    conn: &mut PgConnection,
    document_id: Uuid,
    partner_id: Uuid,
) -> Result<Option<LockedDocument>, sqlx::Error> {
    sqlx::query_as!(
        LockedDocument,
        "SELECT review_status, expires_on FROM app.partner_license_document \
          WHERE id = $1 AND partner_id = $2 AND deleted_at IS NULL FOR UPDATE",
        document_id,
        partner_id,
    )
    .fetch_optional(conn)
    .await
}

/// Keputusan pemeriksaan satu dokumen Menunggu (US-205 AC2). CHECK `ck_partner_license_document_review_decision`
/// menjaga pasangan status, pemutus, waktu, dan alasan. Mengembalikan jumlah baris (0 = tidak lagi Menunggu).
pub(super) async fn review_license_document(
    conn: &mut PgConnection,
    document_id: Uuid,
    status: &str,
    reason: Option<&str>,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE app.partner_license_document \
            SET review_status = $2, rejection_reason = $3, reviewed_at = $5, reviewed_by = $4, \
                updated_at = $5, updated_by = $4 \
          WHERE id = $1 AND review_status = 'pending' AND deleted_at IS NULL",
        document_id,
        status,
        reason,
        by,
        now,
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// Status pemeriksaan dokumen izin rekanan yang belum terhapus dan bukan `superseded` (bahan syarat verifikasi).
/// Dipanggil di transaksi yang memegang kunci baris rekanan, sehingga tidak bersaing dengan pemeriksaan dokumen.
pub(super) async fn open_document_statuses(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT review_status FROM app.partner_license_document \
          WHERE partner_id = $1 AND deleted_at IS NULL AND review_status <> 'superseded'",
        partner_id,
    )
    .fetch_all(conn)
    .await
}

/// Keputusan verifikasi rekanan Menunggu verifikasi (US-205 AC2): `active` tanpa alasan, atau `rejected` dengan
/// alasan di `status_reason`.
pub(super) async fn set_verification_outcome(
    conn: &mut PgConnection,
    partner_id: Uuid,
    status: &str,
    reason: Option<&str>,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE app.partner SET lifecycle_status = $2, status_reason = $3, updated_at = $5, updated_by = $4 \
          WHERE id = $1 AND lifecycle_status = 'pending_verification' AND deleted_at IS NULL",
        partner_id,
        status,
        reason,
        by,
        now,
    )
    .execute(conn)
    .await?
    .rows_affected())
}

// ---------------------------------------------------------------- ubah data pendaftaran (TD-656)

/// Data rekanan yang dapat diubah Verifikator, dibaca dengan kunci baris `FOR UPDATE` (urutan kunci sama dengan
/// keputusan verifikasi dan hapus lunak: rekanan dulu), sehingga perubahan tidak berbalapan dengan keputusan
/// verifikasi, hapus lunak, maupun `FOR SHARE` pengisian layanan dan rekening settlement.
pub(super) struct EditableRow {
    pub(super) legal_name: String,
    pub(super) display_name: String,
    pub(super) partner_type: String,
    pub(super) address_line: String,
    pub(super) province_name: String,
    pub(super) city_name: String,
    pub(super) postal_code: Option<String>,
    pub(super) time_zone: String,
    pub(super) system_source: String,
    pub(super) lifecycle_status: String,
    /// Rekanan pernah Aktif lalu dikembalikan ke verifikasi (KEPUTUSAN-1832).
    pub(super) reverified: bool,
}

pub(super) async fn lock_partner_for_edit(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<EditableRow>, sqlx::Error> {
    sqlx::query_as!(
        EditableRow,
        r#"SELECT legal_name, display_name, partner_type, address_line, province_name, city_name, postal_code,
                  time_zone, system_source, lifecycle_status,
                  reverification_requested_at IS NOT NULL AS "reverified!"
             FROM app.partner WHERE id = $1 AND deleted_at IS NULL FOR UPDATE"#,
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Nilai baru data rekanan (sudah divalidasi).
pub(super) struct PartnerUpdate<'a> {
    pub(super) id: Uuid,
    pub(super) updated_by: Uuid,
    pub(super) legal_name: &'a str,
    pub(super) display_name: &'a str,
    pub(super) partner_type: &'a str,
    pub(super) address_line: &'a str,
    pub(super) province_name: &'a str,
    pub(super) city_name: &'a str,
    pub(super) postal_code: Option<&'a str>,
    pub(super) time_zone: &'a str,
    pub(super) system_source: &'a str,
    pub(super) now: OffsetDateTime,
}

/// Menulis data rekanan yang masih Menunggu verifikasi. Penjaga status diulang di `WHERE` (pertahanan berlapis);
/// mengembalikan jumlah baris yang berubah (0 = status sudah bukan Menunggu verifikasi atau rekanan terhapus).
pub(super) async fn update_partner_data(
    conn: &mut PgConnection,
    p: &PartnerUpdate<'_>,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query!(
        "UPDATE app.partner SET legal_name = $3, display_name = $4, partner_type = $5, address_line = $6, \
                province_name = $7, city_name = $8, postal_code = $9, time_zone = $10, system_source = $11, \
                updated_at = $12, updated_by = $2 \
          WHERE id = $1 AND deleted_at IS NULL AND lifecycle_status = 'pending_verification'",
        p.id,
        p.updated_by,
        p.legal_name,
        p.display_name,
        p.partner_type,
        p.address_line,
        p.province_name,
        p.city_name,
        p.postal_code,
        p.time_zone,
        p.system_source,
        p.now,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

/// Hapus lunak satu kemampuan rekanan yang tidak lagi berlaku karena jenis rekanan diubah (ADR-003; alasan tetap
/// buatan sistem, tanpa data pribadi).
pub(super) async fn soft_delete_capability(
    conn: &mut PgConnection,
    partner_id: Uuid,
    capability: &str,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE app.partner_capability \
            SET deleted_at = $4, deleted_by = $3, delete_reason = 'Jenis rekanan diubah', updated_at = $4, \
                updated_by = $3 \
          WHERE partner_id = $1 AND capability = $2 AND deleted_at IS NULL",
        partner_id,
        capability,
        by,
        now,
    )
    .execute(conn)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------- ubah data rekanan Aktif (KEPUTUSAN-1823)

/// Nilai baru data rekanan Aktif yang boleh diubah Verifikator: nama tampil, alamat, dan zona waktu (sudah divalidasi).
pub(super) struct ActivePartnerUpdate<'a> {
    pub(super) id: Uuid,
    pub(super) updated_by: Uuid,
    pub(super) display_name: &'a str,
    pub(super) address_line: &'a str,
    pub(super) province_name: &'a str,
    pub(super) city_name: &'a str,
    pub(super) postal_code: Option<&'a str>,
    pub(super) time_zone: &'a str,
    pub(super) now: OffsetDateTime,
}

/// Menulis data rekanan Aktif yang boleh diubah. Nama badan usaha, jenis, sumber sistem, dan kemampuan tidak ada di
/// `SET` sama sekali (pertahanan berlapis selain pemeriksaan field terkunci); penjaga status diulang di `WHERE`.
/// Jadwal yang sudah tersimpan (`appointment`, `corporate_order_schedule`, `corporate_order_schedule_change`,
/// `partner_slot`) menyimpan instan beserta salinan zona waktunya sendiri, sehingga tidak ikut berubah di sini.
pub(super) async fn update_active_partner_data(
    conn: &mut PgConnection,
    p: &ActivePartnerUpdate<'_>,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query!(
        "UPDATE app.partner SET display_name = $3, address_line = $4, province_name = $5, city_name = $6, \
                postal_code = $7, time_zone = $8, updated_at = $9, updated_by = $2 \
          WHERE id = $1 AND deleted_at IS NULL AND lifecycle_status = 'active'",
        p.id,
        p.updated_by,
        p.display_name,
        p.address_line,
        p.province_name,
        p.city_name,
        p.postal_code,
        p.time_zone,
        p.now,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

// ---------------------------------------------------------------- kembali ke verifikasi (KEPUTUSAN-1832)

/// Menulis data rekanan Aktif yang nama badan usaha atau jenisnya diubah, sekaligus mengembalikannya ke Menunggu
/// verifikasi (`active -> pending_verification`) dan mencatat waktu `reverification_requested_at`, dalam satu `UPDATE`.
/// Sumber sistem ditulis dengan nilai tersimpan (pemanggil menolak perubahan sumber sistem lebih dulu). Status integrasi,
/// layanan, harga, slot, dan pesanan tidak disentuh. Penjaga status diulang di `WHERE`; mengembalikan jumlah baris.
pub(super) async fn return_to_verification(
    conn: &mut PgConnection,
    p: &PartnerUpdate<'_>,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query!(
        "UPDATE app.partner SET legal_name = $3, display_name = $4, partner_type = $5, address_line = $6, \
                province_name = $7, city_name = $8, postal_code = $9, time_zone = $10, system_source = $11, \
                lifecycle_status = 'pending_verification', status_reason = NULL, \
                reverification_requested_at = $12, updated_at = $12, updated_by = $2 \
          WHERE id = $1 AND deleted_at IS NULL AND lifecycle_status = 'active'",
        p.id,
        p.updated_by,
        p.legal_name,
        p.display_name,
        p.partner_type,
        p.address_line,
        p.province_name,
        p.city_name,
        p.postal_code,
        p.time_zone,
        p.system_source,
        p.now,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

// ---------------------------------------------------------------- pembatalan persetujuan dokumen (KEPUTUSAN-1824)

/// Mengembalikan setiap dokumen izin Disetujui milik rekanan ke Menunggu pemeriksaan (kolom keputusan dikosongkan
/// sesuai CHECK `ck_partner_license_document_review_decision`). `partner_license_document` adalah data master (kelas
/// M, DD A5.3) dengan keputusan sebagai kolom, bukan baris event, sehingga diperbarui di tempat; jejak keputusan lama
/// tetap di audit (E-10 `partner_license_document_reviewed` lalu `partner_license_document_review_revoked`).
/// Dipanggil di transaksi yang memegang kunci baris rekanan (urutan kunci: rekanan lalu dokumen). Mengembalikan ID
/// dokumen yang dikembalikan, urut waktu tambah.
pub(super) async fn revoke_approved_documents(
    conn: &mut PgConnection,
    partner_id: Uuid,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut rows = sqlx::query!(
        "UPDATE app.partner_license_document \
            SET review_status = 'pending', reviewed_at = NULL, reviewed_by = NULL, rejection_reason = NULL, \
                updated_at = $3, updated_by = $2 \
          WHERE partner_id = $1 AND review_status = 'approved' AND deleted_at IS NULL \
         RETURNING id, created_at",
        partner_id,
        by,
        now,
    )
    .fetch_all(conn)
    .await?;
    rows.sort_by_key(|r| (r.created_at, r.id));
    Ok(rows.into_iter().map(|r| r.id).collect())
}
