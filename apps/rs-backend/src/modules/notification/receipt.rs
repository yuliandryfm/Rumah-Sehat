//! Sumber bukti pembayaran untuk email "Pembayaran berhasil dan bukti bayar" (US-804 AC1, KEPUTUSAN-1806). Bukti dibaca
//! saat kirim dari modul pemiliknya (`payment`, dirakit di `cli`), sehingga modul ini tidak bergantung pada `payment`
//! dan baris job tidak pernah memuat nominal, nama rekanan, atau metode.

use email_template::{PaymentReceipt, ReceiptAmounts, ReceiptTime, TemplateError};
use foundation::Uuid;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use time::{OffsetDateTime, UtcOffset};

/// WIB (UTC+7, tanpa musim panas): zona tampilan waktu bukti di email, sama dengan dokumen invoice korporat.
const WIB: UtcOffset = match UtcOffset::from_hms(7, 0, 0) {
    Ok(o) => o,
    Err(_) => UtcOffset::UTC,
};

/// Nilai bukti pembayaran satu pesanan seperti yang tampil di aplikasi (US-804 AC1). Debug tidak menampilkan isi.
#[derive(Clone, PartialEq, Eq)]
pub struct PaymentReceiptFacts {
    /// Nomor transaksi (nomor pesanan).
    pub transaction_number: String,
    /// Waktu dana diterima.
    pub paid_at: OffsetDateTime,
    /// Nama rekanan pemberi layanan.
    pub provider_name: String,
    /// Nama metode pembayaran.
    pub method_name: String,
    /// Harga layanan (satu angka).
    pub service_price_idr: i64,
    /// Pajak.
    pub tax_idr: i64,
    /// Ongkos kirim.
    pub shipping_fee_idr: i64,
    /// Biaya transaksi metode.
    pub transaction_fee_idr: i64,
    /// Total dibayar.
    pub total_paid_idr: i64,
}

impl fmt::Debug for PaymentReceiptFacts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PaymentReceiptFacts(..)")
    }
}

/// Bukti tidak dapat dibaca (sementara).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiptLookupError;

/// Future pembacaan bukti.
pub type ReceiptFuture<'a> = Pin<
    Box<dyn Future<Output = Result<Option<PaymentReceiptFacts>, ReceiptLookupError>> + Send + 'a>,
>;

/// Sumber bukti pembayaran. Produksi: `payment::api::PatientReceiptSource`; test dapat memakai tiruan.
pub trait PaymentReceiptSource: Send + Sync {
    /// Bukti pesanan `order_id` bila pesanan itu milik pasien akun `account_id` dan sudah dibayar; `None` bila tidak
    /// (pesanan pasien lain, tidak ada, atau belum dibayar).
    fn receipt(&self, account_id: Uuid, order_id: Uuid) -> ReceiptFuture<'_>;
}

/// Bukti email dari nilai bukti; waktu dikonversi ke WIB.
pub(super) fn email_receipt(f: &PaymentReceiptFacts) -> Result<PaymentReceipt, TemplateError> {
    let t = f.paid_at.to_offset(WIB);
    let paid_at = ReceiptTime::wib(
        u16::try_from(t.year()).map_err(|_| TemplateError::InvalidReceipt)?,
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
    )?;
    PaymentReceipt::new(
        &f.transaction_number,
        paid_at,
        &f.provider_name,
        &f.method_name,
        ReceiptAmounts {
            service_price_idr: f.service_price_idr,
            tax_idr: f.tax_idr,
            shipping_fee_idr: f.shipping_fee_idr,
            transaction_fee_idr: f.transaction_fee_idr,
            total_paid_idr: f.total_paid_idr,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use email_template::{AppLink, Branding, Recipient, SupportContact, catalog, render};
    use time::macros::datetime;

    fn facts(paid_at: OffsetDateTime) -> PaymentReceiptFacts {
        PaymentReceiptFacts {
            transaction_number: "RS-270301-01Z0ZH".into(),
            paid_at,
            provider_name: "Lab Uji".into(),
            method_name: "QRIS".into(),
            service_price_idr: 110_000,
            tax_idr: 0,
            shipping_fee_idr: 0,
            transaction_fee_idr: 0,
            total_paid_idr: 110_000,
        }
    }

    fn text(f: &PaymentReceiptFacts) -> String {
        let branding = Branding {
            app_link: AppLink::new("https://app.example.test/buka")
                .unwrap_or_else(|_| unreachable!()),
            support: SupportContact::new("bantuan@example.test").unwrap_or_else(|_| unreachable!()),
        };
        let r = email_receipt(f).unwrap_or_else(|_| unreachable!());
        render(
            &catalog::payment_succeeded().with_receipt(r),
            &Recipient::anonymous(),
            &branding,
        )
        .text
    }

    // trace: coding-standards §5.7 (dua zona waktu Indonesia): instan yang sama tampil sama dalam WIB apa pun offset
    // masukannya; pergantian hari mengikuti WIB.
    #[test]
    fn paid_at_is_shown_in_wib_whatever_the_input_offset() {
        let utc = text(&facts(datetime!(2027-02-28 17:30 UTC)));
        let wita = text(&facts(datetime!(2027-03-01 01:30 +08:00)));
        let wit = text(&facts(datetime!(2027-03-01 02:30 +09:00)));
        assert!(utc.contains("Tanggal: 1 Maret 2027 00.30 WIB"), "{utc}");
        assert_eq!(utc, wita);
        assert_eq!(utc, wit);
        let before = text(&facts(datetime!(2027-02-28 16:59 UTC)));
        assert!(before.contains("Tanggal: 28 Februari 2027 23.59 WIB"));
    }

    #[test]
    fn inconsistent_facts_do_not_make_a_receipt() {
        let mut f = facts(datetime!(2027-03-01 04:11 UTC));
        f.total_paid_idr = 1;
        assert_eq!(email_receipt(&f), Err(TemplateError::InvalidReceipt));
        let mut f = facts(datetime!(2027-03-01 04:11 UTC));
        f.provider_name = String::new();
        assert_eq!(email_receipt(&f), Err(TemplateError::InvalidReceipt));
        assert_eq!(format!("{f:?}"), "PaymentReceiptFacts(..)");
    }
}
