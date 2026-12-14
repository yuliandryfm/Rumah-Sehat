//! Akses data pengaturan keuangan rekanan dan pajak (CR-057 Paket 1, T1 harga/pajak dan rekening rekanan ADR-015,
//! ADR-036): rekening settlement klinik (`partner_bank_account`, `partner_bank_account_decision`, DD A5.4/A5.5),
//! penanda perjanjian korporat (`partner_corporate_agreement`, KEPUTUSAN-1641), profil pajak klinik dan Ruang Sehat
//! serta perlakuan PPN jenis biaya (`partner_tax_profile`, `platform_tax_profile`, `corporate_fee_tax_treatment`,
//! DD A22). Nomor rekening hanya tersimpan terenkripsi; query di sini tidak pernah membaca `account_number_enc`.

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Ringkasan keuangan satu rekanan untuk daftar Back Office.
pub(super) struct PartnerFinanceRow {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) legal_name: String,
    pub(super) partner_type: String,
    pub(super) city_name: String,
    pub(super) lifecycle_status: String,
    /// Rekening Aktif: bank dan 4 digit terakhir (`None` bila belum ada).
    pub(super) active_bank_name: Option<String>,
    pub(super) active_last4: Option<String>,
    /// Ada rekening Menunggu persetujuan.
    pub(super) has_pending_account: bool,
    /// Perjanjian korporat berlaku sekarang (`None` = belum pernah ditandai).
    pub(super) agreement_in_effect: Option<bool>,
    /// Status PKP berlaku sekarang (`None` = profil pajak belum diisi).
    pub(super) is_pkp: Option<bool>,
}

pub(super) async fn list_partner_finance(
    pool: &PgPool,
) -> Result<Vec<PartnerFinanceRow>, sqlx::Error> {
    sqlx::query_as!(
        PartnerFinanceRow,
        r#"SELECT p.id, p.display_name, p.legal_name, p.partner_type, p.city_name, p.lifecycle_status,
                  a.bank_code AS "active_bank_name?", a.account_number_last4 AS "active_last4?",
                  EXISTS (SELECT 1 FROM app.partner_bank_account x
                           WHERE x.partner_id = p.id AND x.approval_status = 'pending_approval'
                             AND x.deleted_at IS NULL) AS "has_pending_account!",
                  ag.in_effect AS "agreement_in_effect?",
                  tp.is_pkp AS "is_pkp?"
           FROM app.partner p
           LEFT JOIN app.partner_bank_account a
                  ON a.partner_id = p.id AND a.approval_status = 'active' AND a.deleted_at IS NULL
           LEFT JOIN LATERAL (
                SELECT g.in_effect FROM app.partner_corporate_agreement g
                 WHERE g.partner_id = p.id AND g.deleted_at IS NULL AND g.effective_from <= now()
                 ORDER BY g.effective_from DESC LIMIT 1) ag ON true
           LEFT JOIN LATERAL (
                SELECT t.is_pkp FROM app.partner_tax_profile t
                 WHERE t.partner_id = p.id AND t.deleted_at IS NULL AND t.effective_from <= now()
                 ORDER BY t.effective_from DESC LIMIT 1) tp ON true
           WHERE p.deleted_at IS NULL
           ORDER BY p.display_name, p.id"#,
    )
    .fetch_all(pool)
    .await
}

/// Identitas rekanan untuk halaman keuangan (nama badan = acuan nama pemilik rekening, US-1923 AC4).
pub(super) struct PartnerIdentityRow {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) legal_name: String,
    pub(super) partner_type: String,
    pub(super) lifecycle_status: String,
}

pub(super) async fn partner_identity(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<PartnerIdentityRow>, sqlx::Error> {
    sqlx::query_as!(
        PartnerIdentityRow,
        "SELECT id, display_name, legal_name, partner_type, lifecycle_status \
           FROM app.partner WHERE id = $1 AND deleted_at IS NULL",
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Mengunci rekanan (FOR SHARE, pola `repo::lock_partner`) lalu mengembalikan nama badannya.
pub(super) async fn lock_partner_legal_name(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT legal_name FROM app.partner WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Satu rekening settlement untuk tampilan (tanpa nomor lengkap) beserta keputusannya.
pub(super) struct BankAccountRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) bank_name: String,
    pub(super) account_holder_name: String,
    pub(super) account_number_last4: String,
    pub(super) settlement_id: Option<String>,
    pub(super) approval_status: String,
    pub(super) decided_at: Option<OffsetDateTime>,
    pub(super) reason_code: Option<String>,
    pub(super) holder_mismatch_reason: Option<String>,
}

pub(super) async fn bank_accounts(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Vec<BankAccountRow>, sqlx::Error> {
    sqlx::query_as!(
        BankAccountRow,
        r#"SELECT a.id, a.created_at, a.created_by,
                  a.bank_code AS bank_name, a.account_holder_name, a.account_number_last4,
                  a.gateway_recipient_ref AS settlement_id, a.approval_status,
                  d.created_at AS "decided_at?",
                  d.reason_code AS "reason_code?", d.holder_mismatch_reason AS "holder_mismatch_reason?"
           FROM app.partner_bank_account a
           LEFT JOIN app.partner_bank_account_decision d ON d.partner_bank_account_id = a.id
           WHERE a.partner_id = $1 AND a.deleted_at IS NULL
           ORDER BY a.created_at DESC, a.id DESC"#,
        partner_id,
    )
    .fetch_all(conn)
    .await
}

/// Rekening dengan kolom yang dibutuhkan keputusan, dikunci FOR UPDATE.
pub(super) struct AccountForDecision {
    pub(super) partner_id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) account_holder_name: String,
    pub(super) settlement_id: Option<String>,
    pub(super) approval_status: String,
}

pub(super) async fn lock_account(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<AccountForDecision>, sqlx::Error> {
    sqlx::query_as!(
        AccountForDecision,
        "SELECT partner_id, created_by, account_holder_name, gateway_recipient_ref AS settlement_id, \
                approval_status \
           FROM app.partner_bank_account WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Rekanan pemilik rekening dan ID dokumen kepemilikannya (unduh dokumen, US-1923).
pub(super) async fn account_document(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<(Uuid, Uuid)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT partner_id, ownership_document_file_id FROM app.partner_bank_account \
          WHERE id = $1 AND deleted_at IS NULL",
        id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.partner_id, r.ownership_document_file_id)))
}

/// Rekening Aktif klinik (dikunci FOR UPDATE untuk digantikan).
pub(super) async fn lock_active_account(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM app.partner_bank_account \
          WHERE partner_id = $1 AND approval_status = 'active' AND deleted_at IS NULL FOR UPDATE",
        partner_id,
    )
    .fetch_optional(conn)
    .await
}

/// ID settlement sedang dipakai rekening Aktif rekanan lain.
pub(super) async fn settlement_id_active_elsewhere(
    conn: &mut PgConnection,
    partner_id: Uuid,
    settlement_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.partner_bank_account
                           WHERE gateway_recipient_ref = $2 AND partner_id <> $1
                             AND approval_status = 'active' AND deleted_at IS NULL) AS "exists!""#,
        partner_id,
        settlement_id,
    )
    .fetch_one(conn)
    .await
}

/// Rekening baru Menunggu persetujuan.
pub(super) struct NewBankAccount<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) bank_name: &'a str,
    pub(super) account_holder_name: &'a str,
    pub(super) account_number_enc: &'a [u8],
    pub(super) account_number_last4: &'a str,
    pub(super) data_key_id: Uuid,
    pub(super) settlement_id: &'a str,
    pub(super) ownership_document_file_id: Uuid,
}

pub(super) async fn insert_account(
    conn: &mut PgConnection,
    a: &NewBankAccount<'_>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.partner_bank_account \
           (id, created_by, updated_by, partner_id, bank_code, account_holder_name, account_number_enc, \
            account_number_last4, data_key_id, gateway_recipient_ref, ownership_document_file_id, approval_status) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'pending_approval') \
         RETURNING created_at",
        a.id,
        a.created_by,
        a.partner_id,
        a.bank_name,
        a.account_holder_name,
        a.account_number_enc,
        a.account_number_last4,
        a.data_key_id,
        a.settlement_id,
        a.ownership_document_file_id,
    )
    .fetch_one(conn)
    .await
}

/// Keputusan Verifikator atas satu rekening.
pub(super) struct NewDecision<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) account_id: Uuid,
    pub(super) decision: &'static str,
    pub(super) reason_code: Option<&'static str>,
    pub(super) entered_by: Uuid,
    pub(super) gateway_verified_checked: bool,
    pub(super) holder_mismatch_reason: Option<&'a str>,
}

pub(super) async fn insert_decision(
    conn: &mut PgConnection,
    d: &NewDecision<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.partner_bank_account_decision \
           (id, created_by, partner_bank_account_id, decision, reason_code, entered_by, gateway_verified_checked, \
            holder_mismatch_reason) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        d.id,
        d.created_by,
        d.account_id,
        d.decision,
        d.reason_code,
        d.entered_by,
        d.gateway_verified_checked,
        d.holder_mismatch_reason,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Mengubah status rekening (trigger `tg_partner_bank_account_guard` memeriksa keputusan yang cocok).
pub(super) async fn set_account_status(
    conn: &mut PgConnection,
    id: Uuid,
    status: &'static str,
    actor: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE app.partner_bank_account SET approval_status = $2, updated_at = now(), updated_by = $3 \
          WHERE id = $1 AND deleted_at IS NULL",
        id,
        status,
        actor,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

// ---------------------------------------------------------------- deret berlaku-mulai

/// Satu baris perjanjian korporat (berlaku atau mendatang).
pub(super) struct AgreementRow {
    pub(super) id: Uuid,
    pub(super) in_effect: bool,
    pub(super) effective_from: OffsetDateTime,
}

/// Baris berlaku sekarang dan semua baris mendatang, terbaru dulu.
pub(super) async fn agreements(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Vec<AgreementRow>, sqlx::Error> {
    sqlx::query_as!(
        AgreementRow,
        r#"SELECT g.id, g.in_effect, g.effective_from
           FROM app.partner_corporate_agreement g
           WHERE g.partner_id = $1 AND g.deleted_at IS NULL
             AND g.effective_from >= coalesce((SELECT max(x.effective_from) FROM app.partner_corporate_agreement x
                                                WHERE x.partner_id = $1 AND x.deleted_at IS NULL
                                                  AND x.effective_from <= now()), '-infinity')
           ORDER BY g.effective_from DESC"#,
        partner_id,
    )
    .fetch_all(conn)
    .await
}

/// Nilai penanda perjanjian yang berlaku sekarang (`None` = belum pernah ditandai).
pub(super) async fn current_agreement(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT in_effect FROM app.partner_corporate_agreement \
          WHERE partner_id = $1 AND deleted_at IS NULL AND effective_from <= now() \
          ORDER BY effective_from DESC LIMIT 1",
        partner_id,
    )
    .fetch_optional(conn)
    .await
}

/// Waktu berlaku `None` = sekarang (`clock_timestamp()`, pola harga rekanan); selain itu nilai yang sudah diperiksa
/// tidak lampau oleh service (trigger `fn_effective_row_no_backdate` menjadi lapis kedua).
pub(super) async fn insert_agreement(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    partner_id: Uuid,
    in_effect: bool,
    effective_from: Option<OffsetDateTime>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.partner_corporate_agreement \
           (id, created_by, updated_by, partner_id, in_effect, effective_from) \
         VALUES ($1, $2, $2, $3, $4, coalesce($5, clock_timestamp())) RETURNING effective_from",
        id,
        actor,
        partner_id,
        in_effect,
        effective_from,
    )
    .fetch_one(conn)
    .await
}

/// Satu baris profil pajak (klinik atau Ruang Sehat). NPWP hanya dibaca untuk 4 digit terakhir.
pub(super) struct TaxProfileRow {
    pub(super) id: Uuid,
    pub(super) is_pkp: bool,
    pub(super) npwp_last4: Option<String>,
    pub(super) effective_from: OffsetDateTime,
}

pub(super) async fn partner_tax_profiles(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Vec<TaxProfileRow>, sqlx::Error> {
    sqlx::query_as!(
        TaxProfileRow,
        r#"SELECT t.id, t.is_pkp, right(t.npwp, 4) AS npwp_last4, t.effective_from
           FROM app.partner_tax_profile t
           WHERE t.partner_id = $1 AND t.deleted_at IS NULL
             AND t.effective_from >= coalesce((SELECT max(x.effective_from) FROM app.partner_tax_profile x
                                                WHERE x.partner_id = $1 AND x.deleted_at IS NULL
                                                  AND x.effective_from <= now()), '-infinity')
           ORDER BY t.effective_from DESC"#,
        partner_id,
    )
    .fetch_all(conn)
    .await
}

pub(super) async fn platform_tax_profiles(
    conn: &mut PgConnection,
) -> Result<Vec<TaxProfileRow>, sqlx::Error> {
    sqlx::query_as!(
        TaxProfileRow,
        r#"SELECT t.id, t.is_pkp, right(t.npwp, 4) AS npwp_last4, t.effective_from
           FROM app.platform_tax_profile t
           WHERE t.deleted_at IS NULL
             AND t.effective_from >= coalesce((SELECT max(x.effective_from) FROM app.platform_tax_profile x
                                                WHERE x.deleted_at IS NULL AND x.effective_from <= now()),
                                              '-infinity')
           ORDER BY t.effective_from DESC"#,
    )
    .fetch_all(conn)
    .await
}

/// Profil berlaku sekarang (status PKP dan 4 digit NPWP) untuk nilai sebelum di audit.
pub(super) struct CurrentProfile {
    pub(super) is_pkp: bool,
    pub(super) npwp_last4: Option<String>,
}

pub(super) async fn current_partner_tax_profile(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Option<CurrentProfile>, sqlx::Error> {
    sqlx::query_as!(
        CurrentProfile,
        "SELECT is_pkp, right(npwp, 4) AS npwp_last4 FROM app.partner_tax_profile \
          WHERE partner_id = $1 AND deleted_at IS NULL AND effective_from <= now() \
          ORDER BY effective_from DESC LIMIT 1",
        partner_id,
    )
    .fetch_optional(conn)
    .await
}

pub(super) async fn current_platform_tax_profile(
    conn: &mut PgConnection,
) -> Result<Option<CurrentProfile>, sqlx::Error> {
    sqlx::query_as!(
        CurrentProfile,
        "SELECT is_pkp, right(npwp, 4) AS npwp_last4 FROM app.platform_tax_profile \
          WHERE deleted_at IS NULL AND effective_from <= now() ORDER BY effective_from DESC LIMIT 1",
    )
    .fetch_optional(conn)
    .await
}

pub(super) async fn insert_partner_tax_profile(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    partner_id: Uuid,
    is_pkp: bool,
    npwp: Option<&str>,
    effective_from: Option<OffsetDateTime>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.partner_tax_profile (id, created_by, updated_by, partner_id, is_pkp, npwp, effective_from) \
         VALUES ($1, $2, $2, $3, $4, $5, coalesce($6, clock_timestamp())) RETURNING effective_from",
        id,
        actor,
        partner_id,
        is_pkp,
        npwp,
        effective_from,
    )
    .fetch_one(conn)
    .await
}

pub(super) async fn insert_platform_tax_profile(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    is_pkp: bool,
    npwp: Option<&str>,
    effective_from: Option<OffsetDateTime>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.platform_tax_profile (id, created_by, updated_by, is_pkp, npwp, effective_from) \
         VALUES ($1, $2, $2, $3, $4, coalesce($5, clock_timestamp())) RETURNING effective_from",
        id,
        actor,
        is_pkp,
        npwp,
        effective_from,
    )
    .fetch_one(conn)
    .await
}

/// Satu baris perlakuan PPN jenis biaya.
pub(super) struct FeeTreatmentRow {
    pub(super) id: Uuid,
    pub(super) fee_kind: String,
    pub(super) tax_treatment: String,
    pub(super) effective_from: OffsetDateTime,
}

/// Baris berlaku dan mendatang per jenis biaya.
pub(super) async fn fee_treatments(
    conn: &mut PgConnection,
) -> Result<Vec<FeeTreatmentRow>, sqlx::Error> {
    sqlx::query_as!(
        FeeTreatmentRow,
        r#"SELECT f.id, f.fee_kind, f.tax_treatment, f.effective_from
           FROM app.corporate_fee_tax_treatment f
           WHERE f.deleted_at IS NULL
             AND f.effective_from >= coalesce((SELECT max(x.effective_from) FROM app.corporate_fee_tax_treatment x
                                                WHERE x.fee_kind = f.fee_kind AND x.deleted_at IS NULL
                                                  AND x.effective_from <= now()), '-infinity')
           ORDER BY f.fee_kind, f.effective_from DESC"#,
    )
    .fetch_all(conn)
    .await
}

pub(super) async fn current_fee_treatment(
    conn: &mut PgConnection,
    fee_kind: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT tax_treatment FROM app.corporate_fee_tax_treatment \
          WHERE fee_kind = $1 AND deleted_at IS NULL AND effective_from <= now() \
          ORDER BY effective_from DESC LIMIT 1",
        fee_kind,
    )
    .fetch_optional(conn)
    .await
}

pub(super) async fn insert_fee_treatment(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    fee_kind: &str,
    tax_treatment: &str,
    effective_from: Option<OffsetDateTime>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.corporate_fee_tax_treatment (id, created_by, updated_by, fee_kind, tax_treatment, \
            effective_from) \
         VALUES ($1, $2, $2, $3, $4, coalesce($5, clock_timestamp())) RETURNING effective_from",
        id,
        actor,
        fee_kind,
        tax_treatment,
        effective_from,
    )
    .fetch_one(conn)
    .await
}

/// Tarif PPN berlaku sekarang (hanya tampilan; penulisan milik US-812 AC4).
pub(super) async fn current_tax_rate(
    conn: &mut PgConnection,
) -> Result<Option<(i32, OffsetDateTime)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT rate_bp, effective_from FROM app.tax_rate \
          WHERE deleted_at IS NULL AND effective_from <= now() ORDER BY effective_from DESC LIMIT 1",
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| (r.rate_bp, r.effective_from)))
}

// ---------------------------------------------------------------- margin per rekanan (US-809)

/// Satu baris `margin_rule` (DD A6.1). Kolom nilai sesuai `margin_type` (CHECK `ck_margin_rule_type_value`).
pub(super) struct MarginRuleRow {
    pub(super) id: Uuid,
    pub(super) margin_type: String,
    pub(super) percent_bp: Option<i32>,
    pub(super) fixed_idr: Option<i64>,
    pub(super) effective_from: OffsetDateTime,
}

/// Posisi cursor riwayat berlaku-mulai: nilai baris terakhir halaman sebelumnya (urutan `effective_from DESC, id DESC`).
pub(super) type HistoryPosition = (OffsetDateTime, Uuid);

/// Satu baris riwayat margin beserta keadaannya menurut jam database: `scheduled` = belum berlaku, `in_effect` = baris
/// yang berlaku sekarang; selain keduanya sudah tergantikan.
pub(super) struct MarginRuleHistoryRow {
    pub(super) id: Uuid,
    pub(super) margin_type: String,
    pub(super) percent_bp: Option<i32>,
    pub(super) fixed_idr: Option<i64>,
    pub(super) effective_from: OffsetDateTime,
    pub(super) scheduled: bool,
    pub(super) in_effect: bool,
}

/// Satu halaman riwayat margin rekanan (TD-655): baris mendatang, berlaku, dan yang sudah tergantikan; terbaru dulu.
/// Baris yang dibatalkan (hapus lunak) tidak termasuk (ADR-003). `fetch` = ukuran halaman + 1 (penanda halaman
/// berikutnya). Index `uqp_margin_rule_partner_id_effective_from` melayani urutan dan cursor.
pub(super) async fn margin_rule_page(
    conn: &mut PgConnection,
    partner_id: Uuid,
    after: Option<HistoryPosition>,
    fetch: i64,
) -> Result<Vec<MarginRuleHistoryRow>, sqlx::Error> {
    let (after_at, after_id) = after.unzip();
    sqlx::query_as!(
        MarginRuleHistoryRow,
        r#"WITH cur AS (
             SELECT c.id FROM app.margin_rule c
              WHERE c.partner_id = $1 AND c.deleted_at IS NULL AND c.effective_from <= now()
              ORDER BY c.effective_from DESC LIMIT 1)
           SELECT m.id, m.margin_type, m.percent_bp, m.fixed_idr, m.effective_from,
                  m.effective_from > now() AS "scheduled!",
                  EXISTS (SELECT 1 FROM cur WHERE cur.id = m.id) AS "in_effect!"
             FROM app.margin_rule m
            WHERE m.partner_id = $1 AND m.deleted_at IS NULL
              AND ($2::timestamptz IS NULL OR (m.effective_from, m.id) < ($2, $3::uuid))
            ORDER BY m.effective_from DESC, m.id DESC LIMIT $4"#,
        partner_id,
        after_at,
        after_id,
        fetch,
    )
    .fetch_all(conn)
    .await
}

/// Margin rekanan yang berlaku sekarang (`None` = belum pernah diatur; margin default yang dipakai).
pub(super) async fn current_margin_rule(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Option<MarginRuleRow>, sqlx::Error> {
    sqlx::query_as!(
        MarginRuleRow,
        "SELECT m.id, m.margin_type, m.percent_bp, m.fixed_idr, m.effective_from \
           FROM app.margin_rule m \
          WHERE m.partner_id = $1 AND m.deleted_at IS NULL AND m.effective_from <= now() \
          ORDER BY m.effective_from DESC LIMIT 1",
        partner_id,
    )
    .fetch_optional(conn)
    .await
}

/// Baris margin baru. Waktu berlaku `None` = sekarang (`clock_timestamp()`); selain itu sudah diperiksa tidak lampau
/// oleh service (trigger `fn_effective_row_no_backdate` lapis kedua).
#[allow(clippy::too_many_arguments)] // satu baris tabel dengan kolom yang sudah divalidasi
pub(super) async fn insert_margin_rule(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    partner_id: Uuid,
    margin_type: &str,
    percent_bp: Option<i32>,
    fixed_idr: Option<i64>,
    effective_from: Option<OffsetDateTime>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.margin_rule \
           (id, created_by, updated_by, partner_id, margin_type, percent_bp, fixed_idr, effective_from) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, coalesce($7, clock_timestamp())) RETURNING effective_from",
        id,
        actor,
        partner_id,
        margin_type,
        percent_bp,
        fixed_idr,
        effective_from,
    )
    .fetch_one(conn)
    .await
}

/// Margin default berlaku sekarang (KEPUTUSAN-1311): dipakai rekanan tanpa `margin_rule` berlaku.
pub(super) async fn current_default_margin_bp(
    conn: &mut PgConnection,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT percent_bp FROM app.default_margin \
          WHERE deleted_at IS NULL AND effective_from <= now() \
          ORDER BY effective_from DESC LIMIT 1",
    )
    .fetch_optional(conn)
    .await
}

// ---------------------------------------------------------------- biaya rekanan klinik dan lab (US-810)

/// Mengunci rekanan (FOR SHARE, pola `lock_partner_legal_name`) lalu mengembalikan jenisnya (US-810 AC1: hanya klinik
/// dan lab yang boleh punya biaya rekanan).
pub(super) async fn lock_partner_type(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT partner_type FROM app.partner WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Satu baris `partner_fee_rule` (DD A6.2). `amount_idr` kosong tepat bila jenis `none` (CHECK
/// `ck_partner_fee_rule_type_amount`).
pub(super) struct PartnerFeeRuleRow {
    pub(super) id: Uuid,
    pub(super) fee_type: String,
    pub(super) amount_idr: Option<i64>,
    pub(super) effective_from: OffsetDateTime,
}

/// Satu baris riwayat biaya rekanan beserta keadaannya menurut jam database (aturan sama dengan
/// [`MarginRuleHistoryRow`]).
pub(super) struct PartnerFeeRuleHistoryRow {
    pub(super) id: Uuid,
    pub(super) fee_type: String,
    pub(super) amount_idr: Option<i64>,
    pub(super) effective_from: OffsetDateTime,
    pub(super) scheduled: bool,
    pub(super) in_effect: bool,
}

/// Satu halaman riwayat biaya rekanan (TD-655, pola [`margin_rule_page`]); terbaru dulu, tanpa baris yang dibatalkan.
pub(super) async fn partner_fee_rule_page(
    conn: &mut PgConnection,
    partner_id: Uuid,
    after: Option<HistoryPosition>,
    fetch: i64,
) -> Result<Vec<PartnerFeeRuleHistoryRow>, sqlx::Error> {
    let (after_at, after_id) = after.unzip();
    sqlx::query_as!(
        PartnerFeeRuleHistoryRow,
        r#"WITH cur AS (
             SELECT c.id FROM app.partner_fee_rule c
              WHERE c.partner_id = $1 AND c.deleted_at IS NULL AND c.effective_from <= now()
              ORDER BY c.effective_from DESC LIMIT 1)
           SELECT f.id, f.fee_type, f.amount_idr, f.effective_from,
                  f.effective_from > now() AS "scheduled!",
                  EXISTS (SELECT 1 FROM cur WHERE cur.id = f.id) AS "in_effect!"
             FROM app.partner_fee_rule f
            WHERE f.partner_id = $1 AND f.deleted_at IS NULL
              AND ($2::timestamptz IS NULL OR (f.effective_from, f.id) < ($2, $3::uuid))
            ORDER BY f.effective_from DESC, f.id DESC LIMIT $4"#,
        partner_id,
        after_at,
        after_id,
        fetch,
    )
    .fetch_all(conn)
    .await
}

/// Biaya rekanan yang berlaku sekarang (`None` = belum pernah diatur).
pub(super) async fn current_partner_fee_rule(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Option<PartnerFeeRuleRow>, sqlx::Error> {
    sqlx::query_as!(
        PartnerFeeRuleRow,
        "SELECT f.id, f.fee_type, f.amount_idr, f.effective_from \
           FROM app.partner_fee_rule f \
          WHERE f.partner_id = $1 AND f.deleted_at IS NULL AND f.effective_from <= now() \
          ORDER BY f.effective_from DESC LIMIT 1",
        partner_id,
    )
    .fetch_optional(conn)
    .await
}

/// Baris biaya rekanan baru. Waktu berlaku `None` = sekarang (`clock_timestamp()`); selain itu sudah diperiksa tidak
/// lampau oleh service (trigger `fn_effective_row_no_backdate` lapis kedua).
pub(super) async fn insert_partner_fee_rule(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    partner_id: Uuid,
    fee_type: &str,
    amount_idr: Option<i64>,
    effective_from: Option<OffsetDateTime>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.partner_fee_rule \
           (id, created_by, updated_by, partner_id, fee_type, amount_idr, effective_from) \
         VALUES ($1, $2, $2, $3, $4, $5, coalesce($6, clock_timestamp())) RETURNING effective_from",
        id,
        actor,
        partner_id,
        fee_type,
        amount_idr,
        effective_from,
    )
    .fetch_one(conn)
    .await
}

// ---------------------------------------------------------------- pembatalan baris mendatang (TD-674, DD §0.8 butir 2)

/// Kedudukan baris berlaku-mulai yang akan dibatalkan, dibaca di bawah `FOR UPDATE` dengan jam database saat itu
/// (`clock_timestamp()`, bukan awal transaksi).
pub(super) struct CancelTarget<R> {
    pub(super) row: R,
    /// Sudah dibatalkan sebelumnya.
    pub(super) deleted: bool,
    /// Belum berlaku (`effective_from > clock_timestamp()`).
    pub(super) pending: bool,
}

/// Mengunci baris margin `id` milik rekanan `partner_id` (termasuk yang sudah dibatalkan, supaya pembatalan kedua
/// dibedakan dari ID yang tidak ada). `None` = tidak ada atau milik rekanan lain.
pub(super) async fn lock_margin_rule_for_cancel(
    conn: &mut PgConnection,
    partner_id: Uuid,
    id: Uuid,
) -> Result<Option<CancelTarget<MarginRuleRow>>, sqlx::Error> {
    let r = sqlx::query!(
        r#"SELECT id, margin_type, percent_bp, fixed_idr, effective_from,
                  deleted_at IS NOT NULL AS "deleted!",
                  effective_from > clock_timestamp() AS "pending!"
             FROM app.margin_rule
            WHERE id = $1 AND partner_id = $2
            FOR UPDATE"#,
        id,
        partner_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(r.map(|r| CancelTarget {
        row: MarginRuleRow {
            id: r.id,
            margin_type: r.margin_type,
            percent_bp: r.percent_bp,
            fixed_idr: r.fixed_idr,
            effective_from: r.effective_from,
        },
        deleted: r.deleted,
        pending: r.pending,
    }))
}

/// Hapus lunak baris margin mendatang; mengembalikan waktu hapus. `None` = baris sudah berlaku saat pernyataan ini
/// berjalan (jam database) atau sudah dibatalkan. Trigger `fn_effective_row_lock` menjadi penjaga terakhir.
pub(super) async fn cancel_margin_rule(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    reason: &str,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE app.margin_rule
              SET deleted_at = clock_timestamp(), deleted_by = $2, delete_reason = $3,
                  updated_at = clock_timestamp(), updated_by = $2
            WHERE id = $1 AND deleted_at IS NULL AND effective_from > clock_timestamp()
           RETURNING deleted_at AS "deleted_at!""#,
        id,
        actor,
        reason,
    )
    .fetch_optional(conn)
    .await
}

/// Mengunci baris biaya rekanan `id` milik rekanan `partner_id` (pola [`lock_margin_rule_for_cancel`]).
pub(super) async fn lock_partner_fee_rule_for_cancel(
    conn: &mut PgConnection,
    partner_id: Uuid,
    id: Uuid,
) -> Result<Option<CancelTarget<PartnerFeeRuleRow>>, sqlx::Error> {
    let r = sqlx::query!(
        r#"SELECT id, fee_type, amount_idr, effective_from,
                  deleted_at IS NOT NULL AS "deleted!",
                  effective_from > clock_timestamp() AS "pending!"
             FROM app.partner_fee_rule
            WHERE id = $1 AND partner_id = $2
            FOR UPDATE"#,
        id,
        partner_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(r.map(|r| CancelTarget {
        row: PartnerFeeRuleRow {
            id: r.id,
            fee_type: r.fee_type,
            amount_idr: r.amount_idr,
            effective_from: r.effective_from,
        },
        deleted: r.deleted,
        pending: r.pending,
    }))
}

/// Hapus lunak baris biaya rekanan mendatang (pola [`cancel_margin_rule`]).
pub(super) async fn cancel_partner_fee_rule(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    reason: &str,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE app.partner_fee_rule
              SET deleted_at = clock_timestamp(), deleted_by = $2, delete_reason = $3,
                  updated_at = clock_timestamp(), updated_by = $2
            WHERE id = $1 AND deleted_at IS NULL AND effective_from > clock_timestamp()
           RETURNING deleted_at AS "deleted_at!""#,
        id,
        actor,
        reason,
    )
    .fetch_optional(conn)
    .await
}

// ---------------------------------------------------------------- tarif PPN PB-21 (US-812 AC4, DD A6.8)

/// Menyerialkan penulis deret tarif PPN (TD-123 F-2, review DBA): `SHARE ROW EXCLUSIVE` bentrok dengan dirinya sendiri
/// dan dengan INSERT/UPDATE lain, tetapi tidak dengan pembaca (`ACCESS SHARE`) maupun pemeriksaan FK harga terkunci
/// (`ROW SHARE`), sehingga ringkasan dan konfirmasi pesanan tidak tertahan. Dilepas saat transaksi selesai. Pola sama
/// dengan `LOCK TABLE app.rs_admin_role` (modul identitas) dan aturan kunci test deret tarif bersama (KEPUTUSAN-1148).
pub(super) async fn lock_tax_rate_series(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query!("LOCK TABLE app.tax_rate IN SHARE ROW EXCLUSIVE MODE")
        .execute(conn)
        .await?;
    Ok(())
}

/// Waktu `t` masih di masa depan menurut jam database saat ini (`clock_timestamp()`, bukan awal transaksi), dibaca
/// sesudah kunci deret (TD-123 F-2, TD-661): penjaga "tidak lampau" yang tidak bergantung jam aplikasi.
pub(super) async fn is_after_db_clock(
    conn: &mut PgConnection,
    t: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT $1::timestamptz > clock_timestamp() AS "future!""#,
        t
    )
    .fetch_one(conn)
    .await
}

/// Sudah ada tarif belum dibatalkan dengan waktu berlaku persis `t` (UQ `uqp_tax_rate_effective_from`).
pub(super) async fn tax_rate_exists_at(
    conn: &mut PgConnection,
    t: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.tax_rate WHERE deleted_at IS NULL AND effective_from = $1) AS "x!""#,
        t
    )
    .fetch_one(conn)
    .await
}

/// Tarif baru (tanpa nilai bawaan, KEPUTUSAN-680). Waktu berlaku `None` = sekarang menurut jam database
/// (`clock_timestamp()` sesudah kunci, TD-123 F-2); selain itu sudah diperiksa masa depan oleh pemanggil (trigger
/// `fn_effective_row_no_backdate` lapis kedua). Aktor wajib (`created_by`, `updated_by`).
pub(super) async fn insert_tax_rate(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    rate_bp: i32,
    effective_from: Option<OffsetDateTime>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.tax_rate (id, created_by, updated_by, tax_code, rate_bp, effective_from) \
         VALUES ($1, $2, $2, 'ppn', $3, coalesce($4, clock_timestamp())) RETURNING effective_from",
        id,
        actor,
        rate_bp,
        effective_from,
    )
    .fetch_one(conn)
    .await
}

/// Tarif yang berlaku tepat sebelum instan `at` (baris dengan `effective_from < at` terbesar): nilai lama untuk E-14.
pub(super) async fn tax_rate_before(
    conn: &mut PgConnection,
    at: OffsetDateTime,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT rate_bp FROM app.tax_rate WHERE deleted_at IS NULL AND effective_from < $1 \
          ORDER BY effective_from DESC LIMIT 1",
        at,
    )
    .fetch_optional(conn)
    .await
}

/// Satu baris tarif PPN (DD A6.8).
pub(super) struct TaxRateAdminRow {
    pub(super) rate_bp: i32,
    pub(super) effective_from: OffsetDateTime,
}

/// Satu baris riwayat tarif PPN beserta keadaannya menurut jam database (pola [`MarginRuleHistoryRow`]).
pub(super) struct TaxRateHistoryRow {
    pub(super) id: Uuid,
    pub(super) rate_bp: i32,
    pub(super) effective_from: OffsetDateTime,
    pub(super) scheduled: bool,
    pub(super) in_effect: bool,
}

/// Satu halaman riwayat tarif PPN, terbaru dulu (pola [`margin_rule_page`]); baris dibatalkan tidak termasuk (ADR-003).
/// Index `uqp_tax_rate_effective_from` melayani urutan dan cursor.
pub(super) async fn tax_rate_page(
    conn: &mut PgConnection,
    after: Option<HistoryPosition>,
    fetch: i64,
) -> Result<Vec<TaxRateHistoryRow>, sqlx::Error> {
    let (after_at, after_id) = after.unzip();
    sqlx::query_as!(
        TaxRateHistoryRow,
        r#"WITH cur AS (
             SELECT c.id FROM app.tax_rate c
              WHERE c.deleted_at IS NULL AND c.effective_from <= now()
              ORDER BY c.effective_from DESC LIMIT 1)
           SELECT t.id, t.rate_bp, t.effective_from,
                  t.effective_from > now() AS "scheduled!",
                  EXISTS (SELECT 1 FROM cur WHERE cur.id = t.id) AS "in_effect!"
             FROM app.tax_rate t
            WHERE t.deleted_at IS NULL
              AND ($1::timestamptz IS NULL OR (t.effective_from, t.id) < ($1, $2::uuid))
            ORDER BY t.effective_from DESC, t.id DESC LIMIT $3"#,
        after_at,
        after_id,
        fetch,
    )
    .fetch_all(conn)
    .await
}

/// Mengunci baris tarif `id` (termasuk yang sudah dibatalkan) dengan kedudukannya menurut `clock_timestamp()`.
pub(super) async fn lock_tax_rate_for_cancel(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<CancelTarget<TaxRateAdminRow>>, sqlx::Error> {
    let r = sqlx::query!(
        r#"SELECT rate_bp, effective_from,
                  deleted_at IS NOT NULL AS "deleted!",
                  effective_from > clock_timestamp() AS "pending!"
             FROM app.tax_rate
            WHERE id = $1
            FOR UPDATE"#,
        id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(r.map(|r| CancelTarget {
        row: TaxRateAdminRow {
            rate_bp: r.rate_bp,
            effective_from: r.effective_from,
        },
        deleted: r.deleted,
        pending: r.pending,
    }))
}

/// Hapus lunak tarif mendatang beraktor (pola [`cancel_margin_rule`]); trigger `tg_tax_rate_update_cancel_only`
/// (K-2) dan `fn_effective_row_lock` menjadi penjaga terakhir. `None` = sudah berlaku atau sudah dibatalkan.
pub(super) async fn cancel_tax_rate(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    reason: &str,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE app.tax_rate
              SET deleted_at = clock_timestamp(), deleted_by = $2, delete_reason = $3,
                  updated_at = clock_timestamp(), updated_by = $2
            WHERE id = $1 AND deleted_at IS NULL AND effective_from > clock_timestamp()
           RETURNING deleted_at AS "deleted_at!""#,
        id,
        actor,
        reason,
    )
    .fetch_optional(conn)
    .await
}
