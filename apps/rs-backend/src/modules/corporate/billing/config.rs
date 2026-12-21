//! Konfigurasi penagihan korporat (CR-047 Paket 5a, KEPUTUSAN-1322, -1324): jangka jatuh tempo invoice dan rekening
//! tujuan transfer manual.
//!
//! Sejak US-1909 AC7 (CR-057 Paket 4A, ADR-036 butir 3) invoice terbit atas nama klinik **tanpa** rekening tujuan dan
//! dibayar lewat payment gateway, jadi rekening di sini tidak lagi disalin ke invoice dan tidak lagi menjadi syarat
//! konfirmasi pesanan (dulu `3124`, KEPUTUSAN-1321). Rekening hanya dipakai jalur pencatatan mutasi bank US-1910 (transfer
//! manual, tidak dipakai korporat menurut ADR-036 butir 11); tanpa rekening, pencatatan mutasi ditolak `3124`.

use std::fmt;

/// Jangka jatuh tempo bawaan (PB-25: 14 hari; hari kalender, `[USER]` 2026-12-06, KEPUTUSAN-1322).
pub const DEFAULT_PAYMENT_TERM_DAYS: u16 = 14;

/// Batas atas teknis jangka jatuh tempo (sama dengan CHECK `ck_b2b_invoice_payment_term_days`).
pub const MAX_PAYMENT_TERM_DAYS: u16 = 365;

/// Rekening tujuan invoice (rekening Ruang Sehat, PT-59). `Debug` hanya mencetak 4 digit terakhir (ADR-005).
#[derive(Clone, PartialEq, Eq)]
pub struct BankAccount {
    bank_name: String,
    holder: String,
    number: String,
}

/// Rekening tidak valid; hanya nama bagiannya, tanpa nilai.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankAccountError {
    /// Nama bank kosong atau lebih dari 100 karakter.
    BankName,
    /// Nama pemilik kosong atau lebih dari 200 karakter.
    Holder,
    /// Nomor bukan 5-34 digit.
    Number,
}

fn trimmed_len_within(v: &str, max: usize) -> bool {
    let n = v.trim().chars().count();
    (1..=max).contains(&n)
}

impl BankAccount {
    /// Rekening dari nilai konfigurasi; batas sama dengan CHECK `b2b_invoice` (nama bank 1-100, pemilik 1-200,
    /// nomor 5-34 digit).
    pub fn new(bank_name: &str, holder: &str, number: &str) -> Result<Self, BankAccountError> {
        if !trimmed_len_within(bank_name, 100) {
            return Err(BankAccountError::BankName);
        }
        if !trimmed_len_within(holder, 200) {
            return Err(BankAccountError::Holder);
        }
        if !(5..=34).contains(&number.len()) || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err(BankAccountError::Number);
        }
        Ok(Self {
            bank_name: bank_name.trim().to_string(),
            holder: holder.trim().to_string(),
            number: number.to_string(),
        })
    }

    /// Nama bank.
    pub fn bank_name(&self) -> &str {
        &self.bank_name
    }

    /// Nama pemilik rekening.
    pub fn holder(&self) -> &str {
        &self.holder
    }

    /// Nomor rekening lengkap (hanya untuk disalin ke invoice; jangan pernah ke log atau audit).
    pub fn number(&self) -> &str {
        &self.number
    }

    /// Nomor hanya nol (penanda dummy lokal/demo, tidak pernah rekening sungguhan).
    pub fn is_placeholder(&self) -> bool {
        self.number.bytes().all(|b| b == b'0')
    }
}

impl fmt::Debug for BankAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tail = self
            .number
            .get(self.number.len().saturating_sub(4)..)
            .unwrap_or("");
        f.debug_struct("BankAccount")
            .field("bank_name", &self.bank_name)
            .field("number_last4", &tail)
            .finish_non_exhaustive()
    }
}

/// Konfigurasi penagihan korporat proses `api`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporateBilling {
    account: Option<BankAccount>,
    payment_term_days: u16,
}

impl CorporateBilling {
    /// Tanpa rekening transfer manual, jangka jatuh tempo bawaan.
    pub fn inactive() -> Self {
        Self {
            account: None,
            payment_term_days: DEFAULT_PAYMENT_TERM_DAYS,
        }
    }

    /// Tanpa rekening transfer manual dengan jangka jatuh tempo `payment_term_days` (`None` bila di luar 1..=365).
    pub fn without_account(payment_term_days: u16) -> Option<Self> {
        (1..=MAX_PAYMENT_TERM_DAYS)
            .contains(&payment_term_days)
            .then_some(Self {
                account: None,
                payment_term_days,
            })
    }

    /// Penagihan dengan rekening tujuan dan jangka jatuh tempo (`None` bila di luar 1..=365).
    pub fn active(account: BankAccount, payment_term_days: u16) -> Option<Self> {
        (1..=MAX_PAYMENT_TERM_DAYS)
            .contains(&payment_term_days)
            .then_some(Self {
                account: Some(account),
                payment_term_days,
            })
    }

    /// Rekening tujuan bila penagihan aktif.
    pub fn account(&self) -> Option<&BankAccount> {
        self.account.as_ref()
    }

    /// Jangka jatuh tempo (hari kalender).
    pub fn payment_term_days(&self) -> u16 {
        self.payment_term_days
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: KEPUTUSAN-1324 (batas rekening sama dengan CHECK database), ADR-005 (Debug tanpa nomor lengkap)
    #[test]
    fn bank_account_is_validated_and_never_printed_in_full() {
        let a = BankAccount::new(" Bank Contoh ", "PT Contoh", "1234567890")
            .unwrap_or_else(|_| unreachable!("rekening sah ditolak"));
        assert_eq!(a.bank_name(), "Bank Contoh");
        let dbg = format!("{a:?}");
        assert!(dbg.contains("7890"));
        assert!(!dbg.contains("1234567890"));
        assert!(!a.is_placeholder());
        assert_eq!(
            BankAccount::new("", "PT", "12345"),
            Err(BankAccountError::BankName)
        );
        assert_eq!(
            BankAccount::new("B", " ", "12345"),
            Err(BankAccountError::Holder)
        );
        for bad in ["1234", "12345a", "123 456", &"1".repeat(35)] {
            assert_eq!(
                BankAccount::new("B", "PT", bad),
                Err(BankAccountError::Number),
                "{bad}"
            );
        }
        assert!(BankAccount::new("B", "PT", "0000000000").is_ok_and(|a| a.is_placeholder()));
    }

    // trace: KEPUTUSAN-1321 (rekening kosong = penagihan tidak aktif), KEPUTUSAN-1322 (jangka 1..=365, bawaan 14)
    #[test]
    fn billing_is_inactive_without_an_account_and_term_is_bounded() {
        let off = CorporateBilling::inactive();
        assert!(off.account().is_none());
        assert_eq!(off.payment_term_days(), 14);
        let a = || BankAccount::new("B", "PT", "12345").unwrap_or_else(|_| unreachable!());
        assert!(CorporateBilling::active(a(), 0).is_none());
        assert!(CorporateBilling::active(a(), 366).is_none());
        assert!(CorporateBilling::active(a(), 14).is_some_and(|b| b.account().is_some()));
        // Jangka tetap berlaku tanpa rekening (invoice tanpa rekening, US-1909 AC7).
        assert!(CorporateBilling::without_account(0).is_none());
        assert!(CorporateBilling::without_account(366).is_none());
        assert!(
            CorporateBilling::without_account(30)
                .is_some_and(|b| b.account().is_none() && b.payment_term_days() == 30)
        );
    }
}
