//! Kesiapan rekanan untuk pembayaran invoice korporat lewat payment gateway (CR-057 Paket 3, US-1921 AC8, ADR-036
//! butir 2, 4, 9). Dibaca modul Korporat lewat [`super::api::corporate_payment_target`]; tidak menulis apa pun.
//!
//! Satu pernyataan SQL pada koneksi pemanggil (boleh di dalam transaksi pemanggil, jam database `now()`):
//! - rekening settlement Aktif klinik (`partner_bank_account`, satu per klinik oleh `uqp_partner_bank_account_partner_id_active`)
//!   beserta ID settlement DOKU (`gateway_recipient_ref`, wajib terisi untuk status Aktif oleh
//!   `ck_partner_bank_account_active_ref`);
//! - penanda perjanjian korporat yang berlaku sekarang (`partner_corporate_agreement`, KEPUTUSAN-1641);
//! - perlakuan PPN jenis biaya `payment_fee` yang berlaku sekarang (`corporate_fee_tax_treatment`, ADR-036 butir 4: tanpa
//!   isian metode non-QRIS tidak ditawarkan).
//!
//! CR-057 Paket 4A (US-1909 AC1, ADR-036 butir 3): identitas klinik penerbit invoice korporat lewat
//! [`super::api::corporate_invoice_issuer`] (nama badan, alamat, dan NPWP profil pajak yang dikunci saat konfirmasi).

use foundation::Uuid;
use sqlx::PgConnection;

/// Rekening settlement Aktif klinik.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettlementAccount {
    /// `partner_bank_account.id` (dirujuk baris instruksi split).
    pub account_id: Uuid,
    /// `bank_account_settlement_id` DOKU (`gateway_recipient_ref`).
    pub settlement_ref: String,
}

/// Kesiapan satu rekanan untuk ditagihkan lewat payment gateway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporatePaymentTarget {
    /// Rekening settlement Aktif; `None` = belum ada (pembayaran tidak dibuat, `3151`).
    pub settlement: Option<SettlementAccount>,
    /// Perjanjian korporat berlaku (`in_effect` baris berlaku terbaru); belum pernah ditandai = `false`.
    pub agreement_in_effect: bool,
    /// Perlakuan PPN biaya layanan pembayaran sudah diisi Keuangan (ADR-036 butir 4).
    pub payment_fee_tax_set: bool,
}

pub(super) async fn corporate_payment_target(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<CorporatePaymentTarget, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT a.id AS "account_id?", a.gateway_recipient_ref AS "settlement_ref?",
                  coalesce((SELECT g.in_effect FROM app.partner_corporate_agreement g
                             WHERE g.partner_id = $1 AND g.deleted_at IS NULL AND g.effective_from <= now()
                             ORDER BY g.effective_from DESC LIMIT 1), false) AS "agreement_in_effect!",
                  EXISTS (SELECT 1 FROM app.corporate_fee_tax_treatment f
                           WHERE f.fee_kind = 'payment_fee' AND f.deleted_at IS NULL
                             AND f.effective_from <= now()) AS "payment_fee_tax_set!"
           FROM (SELECT 1) one
           LEFT JOIN app.partner_bank_account a
                  ON a.partner_id = $1 AND a.approval_status = 'active' AND a.deleted_at IS NULL"#,
        partner_id,
    )
    .fetch_one(conn)
    .await?;
    let settlement = match (row.account_id, row.settlement_ref) {
        (Some(account_id), Some(settlement_ref)) => Some(SettlementAccount {
            account_id,
            settlement_ref,
        }),
        _ => None,
    };
    Ok(CorporatePaymentTarget {
        settlement,
        agreement_in_effect: row.agreement_in_effect,
        payment_fee_tax_set: row.payment_fee_tax_set,
    })
}

/// Identitas klinik penerbit invoice korporat (CR-057 Paket 4A, US-1909 AC1): nama badan dan alamat terkini rekanan, dan
/// NPWP dari profil pajak `partner_tax_profile` yang dikunci pesanan. Berklasifikasi Terbatas; tidak pernah ke log
/// maupun audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceIssuer {
    pub legal_name: String,
    pub address_line: String,
    pub city_name: String,
    pub province_name: String,
    pub postal_code: Option<String>,
    /// NPWP profil pajak terkunci; `None` bila tanpa profil atau tanpa NPWP.
    pub npwp: Option<String>,
}

/// Identitas rekanan `partner_id` beserta NPWP profil `tax_profile_id` milik rekanan yang sama (termasuk yang sudah
/// terhapus lunak: profil yang terkunci tetap acuan). `None` = rekanan tidak ada.
pub(super) async fn corporate_invoice_issuer(
    conn: &mut PgConnection,
    partner_id: Uuid,
    tax_profile_id: Option<Uuid>,
) -> Result<Option<InvoiceIssuer>, sqlx::Error> {
    sqlx::query_as!(
        InvoiceIssuer,
        r#"SELECT p.legal_name, p.address_line, p.city_name, p.province_name, p.postal_code,
                  tp.npwp AS "npwp?"
           FROM app.partner p
           LEFT JOIN app.partner_tax_profile tp ON tp.id = $2 AND tp.partner_id = p.id
           WHERE p.id = $1"#,
        partner_id,
        tax_profile_id,
    )
    .fetch_optional(conn)
    .await
}
