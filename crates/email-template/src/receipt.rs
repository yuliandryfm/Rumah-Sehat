//! Bukti pembayaran di email (US-804 AC1; matriks EP-10 "Pembayaran berhasil dan bukti bayar"; KEPUTUSAN-1806: salinan
//! email mengikuti PRD AC1 apa adanya, AB-73 membolehkan nominal karena bukan data kesehatan).
//!
//! Satu-satunya blok berisi nilai bisnis di mesin templat ini. Rancangan anti-kebocoran tetap berlaku: label baris dan
//! pernyataan platform adalah konstanta; nilai dinamis hanya bertipe sempit dan divalidasi saat dibentuk (nomor
//! transaksi berkarakter terbatas, waktu dari komponen angka, nominal bilangan bulat yang dijumlahkan ulang, nama
//! rekanan dan metode tanpa karakter kontrol dengan batas panjang), lalu di-escape saat dirender. Tanpa nama layanan,
//! penerima layanan, atau data klinis. Isi wajib pajak dan identitas *merchant of record* `[TIDAK DIKETAHUI]` (sisa
//! PT-28, L-12; TD-750 butir b), sehingga tidak ada baris untuk keduanya.
//!
//! Label baris dan urutannya mengikuti wireframe A07 layar 5 (`docs/wireframes/a07-pembayaran.html`); format waktu dan
//! Rupiah sama dengan dokumen invoice korporat (`20 Desember 2026 13.05 WIB`, `Rp46.248`).

use crate::escape::clean_text;
use crate::types::TemplateError;
use std::fmt;

/// Judul blok bukti.
pub(crate) const RECEIPT_HEADING: &str = "Bukti pembayaran";
/// Label baris (wireframe A07 layar 5).
pub(crate) const LABEL_TRANSACTION: &str = "Nomor transaksi";
pub(crate) const LABEL_DATE: &str = "Tanggal";
pub(crate) const LABEL_PROVIDER: &str = "Pemberi layanan";
pub(crate) const LABEL_METHOD: &str = "Metode";
pub(crate) const LABEL_SERVICE_PRICE: &str = "Harga layanan";
pub(crate) const LABEL_TAX: &str = "Pajak";
pub(crate) const LABEL_SHIPPING: &str = "Ongkos kirim";
pub(crate) const LABEL_TRANSACTION_FEE: &str = "Biaya transaksi";
pub(crate) const LABEL_TOTAL: &str = "Total dibayar";
/// Pernyataan peran platform pada bukti (US-804 AC1; teks wireframe A07 layar 5).
pub(crate) const PLATFORM_STATEMENT: &str =
    "Ruang Sehat berperan sebagai platform yang menghubungkan Anda dengan rekanan pemberi layanan.";

pub(crate) const MONTHS: [&str; 12] = [
    "Januari",
    "Februari",
    "Maret",
    "April",
    "Mei",
    "Juni",
    "Juli",
    "Agustus",
    "September",
    "Oktober",
    "November",
    "Desember",
];

/// Waktu pembayaran dalam WIB (UTC+7). Pemanggil mengonversi instan ke WIB; crate ini tanpa dependensi waktu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ReceiptTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
}

pub(crate) fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl ReceiptTime {
    /// Waktu WIB dari komponennya; tanggal atau jam yang tidak ada = [`TemplateError::InvalidReceipt`].
    pub fn wib(year: u16, month: u8, day: u8, hour: u8, minute: u8) -> Result<Self, TemplateError> {
        let ok = (2000..=9999).contains(&year)
            && (1..=12).contains(&month)
            && day >= 1
            && day <= days_in_month(year, month)
            && hour < 24
            && minute < 60;
        if ok {
            Ok(Self {
                year,
                month,
                day,
                hour,
                minute,
            })
        } else {
            Err(TemplateError::InvalidReceipt)
        }
    }

    /// `1 Maret 2027 11.11 WIB`.
    pub(crate) fn text(self) -> String {
        let month = MONTHS
            .get(usize::from(self.month).saturating_sub(1))
            .copied()
            .unwrap_or("?");
        format!(
            "{} {month} {} {:02}.{:02} WIB",
            self.day, self.year, self.hour, self.minute
        )
    }
}

impl fmt::Debug for ReceiptTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReceiptTime(..)")
    }
}

/// Rincian harga bukti (US-801 AC1 lewat US-804 AC1): semuanya Rupiah penuh, tidak negatif, dan total sama dengan
/// jumlah baris lainnya.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ReceiptAmounts {
    /// Harga layanan (satu angka; tanpa harga rekanan, margin, atau MDR, AB-13).
    pub service_price_idr: i64,
    /// Pajak (baris pajak sebagaimana rincian harga, US-804 AC2).
    pub tax_idr: i64,
    /// Ongkos kirim (hanya pesanan produk; baris tidak tampil bila Rp0).
    pub shipping_fee_idr: i64,
    /// Biaya transaksi metode (Rp0 untuk QRIS).
    pub transaction_fee_idr: i64,
    /// Total dibayar.
    pub total_paid_idr: i64,
}

impl fmt::Debug for ReceiptAmounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReceiptAmounts(..)")
    }
}

/// Bukti pembayaran bervalidasi. Debug tidak menampilkan isi.
#[derive(Clone, PartialEq, Eq)]
pub struct PaymentReceipt {
    pub(crate) transaction_number: String,
    pub(crate) paid_at: ReceiptTime,
    pub(crate) provider_name: String,
    pub(crate) method_name: String,
    pub(crate) amounts: ReceiptAmounts,
}

impl PaymentReceipt {
    /// Panjang maksimal nomor transaksi.
    pub const MAX_TRANSACTION_LEN: usize = 40;
    /// Panjang maksimal nama rekanan pemberi layanan (karakter).
    pub const MAX_PROVIDER_CHARS: usize = 150;
    /// Panjang maksimal nama metode pembayaran (karakter).
    pub const MAX_METHOD_CHARS: usize = 80;

    /// Bukti dari nilai yang dibaca saat kirim. Nomor transaksi di luar `A-Z a-z 0-9 - _ / .`, nama kosong atau terlalu
    /// panjang (setelah karakter kontrol dibuang), nominal negatif, atau total yang tidak sama dengan jumlah baris =
    /// [`TemplateError::InvalidReceipt`] (gagal-tertutup: email tidak dikirim dengan bukti yang salah).
    pub fn new(
        transaction_number: &str,
        paid_at: ReceiptTime,
        provider_name: &str,
        method_name: &str,
        amounts: ReceiptAmounts,
    ) -> Result<Self, TemplateError> {
        let number_ok = !transaction_number.is_empty()
            && transaction_number.len() <= Self::MAX_TRANSACTION_LEN
            && transaction_number
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'.'));
        let provider = clean_text(provider_name);
        let method = clean_text(method_name);
        let names_ok = !provider.is_empty()
            && provider.chars().count() <= Self::MAX_PROVIDER_CHARS
            && !method.is_empty()
            && method.chars().count() <= Self::MAX_METHOD_CHARS;
        let a = amounts;
        let parts = [
            a.service_price_idr,
            a.tax_idr,
            a.shipping_fee_idr,
            a.transaction_fee_idr,
        ];
        let sum = parts.iter().try_fold(
            0i64,
            |acc, &x| if x < 0 { None } else { acc.checked_add(x) },
        );
        let amounts_ok = a.total_paid_idr > 0 && sum == Some(a.total_paid_idr);
        if number_ok && names_ok && amounts_ok {
            Ok(Self {
                transaction_number: transaction_number.to_owned(),
                paid_at,
                provider_name: provider,
                method_name: method,
                amounts,
            })
        } else {
            Err(TemplateError::InvalidReceipt)
        }
    }

    /// Baris bukti (label konstanta, nilai teks) sesuai urutan wireframe A07 layar 5; ongkos kirim hanya bila ada.
    pub(crate) fn rows(&self) -> Vec<(&'static str, String)> {
        let a = &self.amounts;
        let mut rows = vec![
            (LABEL_TRANSACTION, self.transaction_number.clone()),
            (LABEL_DATE, self.paid_at.text()),
            (LABEL_PROVIDER, self.provider_name.clone()),
            (LABEL_METHOD, self.method_name.clone()),
            (LABEL_SERVICE_PRICE, rupiah(a.service_price_idr)),
            (LABEL_TAX, rupiah(a.tax_idr)),
        ];
        if a.shipping_fee_idr > 0 {
            rows.push((LABEL_SHIPPING, rupiah(a.shipping_fee_idr)));
        }
        rows.push((LABEL_TRANSACTION_FEE, rupiah(a.transaction_fee_idr)));
        rows.push((LABEL_TOTAL, rupiah(a.total_paid_idr)));
        rows
    }
}

impl fmt::Debug for PaymentReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PaymentReceipt(..)")
    }
}

/// Rupiah dengan pemisah ribuan titik (`Rp46.248`); nilai sudah divalidasi tidak negatif.
pub(crate) fn rupiah(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 2);
    out.push_str("Rp");
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rupiah_groups_thousands() {
        assert_eq!(rupiah(0), "Rp0");
        assert_eq!(rupiah(999), "Rp999");
        assert_eq!(rupiah(1_000), "Rp1.000");
        assert_eq!(rupiah(114_000), "Rp114.000");
        assert_eq!(rupiah(3_052_500), "Rp3.052.500");
    }

    #[test]
    fn time_is_validated_and_rendered_in_wib() {
        let t = ReceiptTime::wib(2027, 3, 1, 9, 5).unwrap_or_else(|_| unreachable!());
        assert_eq!(t.text(), "1 Maret 2027 09.05 WIB");
        assert!(ReceiptTime::wib(2028, 2, 29, 23, 59).is_ok());
        for (y, mo, d, h, mi) in [
            (2027, 2, 29, 0, 0),
            (2100, 2, 29, 0, 0),
            (2027, 4, 31, 0, 0),
            (2027, 0, 1, 0, 0),
            (2027, 13, 1, 0, 0),
            (2027, 1, 0, 0, 0),
            (2027, 1, 1, 24, 0),
            (2027, 1, 1, 0, 60),
            (1999, 1, 1, 0, 0),
        ] {
            assert_eq!(
                ReceiptTime::wib(y, mo, d, h, mi),
                Err(TemplateError::InvalidReceipt),
                "{y}-{mo}-{d} {h}:{mi}"
            );
        }
    }
}
