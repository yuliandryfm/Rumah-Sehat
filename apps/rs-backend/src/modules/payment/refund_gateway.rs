//! Port refund ke payment gateway (ADR-015 butir 2 dan 6, US-808 AC1-AC2, AC4) dan penyedia tiruan untuk demo dan test
//! (pola KEPUTUSAN-1773/1777: DOKU asli belum tersedia; ADR-015 butir 6 mewajibkan kunci idempotensi = ID refund).
//!
//! Kemampuan refund DOKU sungguhan `[TIDAK DIKETAHUI]`: dokumentasi resmi menyebut refund kartu lewat Dashboard dan
//! non-kartu lewat tiket/email dengan data rekening pelanggan `[SRC-206]`, tanpa API refund yang diverifikasi. Karena itu
//! hanya port dan penyedia tiruan yang dibangun; adaptor DOKU menunggu jawaban tertulis DOKU (PT-36). Tanpa adaptor
//! terpasang, refund tetap `processing` lalu `needs_review` (PB-19, AB-35) dan ditangani Keuangan secara manual
//! (KEPUTUSAN-2029).
//!
//! Penyedia tiruan tidak pernah dipasang di production (pemasangan oleh perakitan aplikasi, ditolak di production seperti
//! `DokuSimulation`, KEPUTUSAN-1773).

use super::gateway::{GatewayError, GatewayFuture};
use super::reference::GatewayOrderRef;
use foundation::Uuid;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// Permintaan refund ke penyedia. `idempotency_key` = `refund.id` (ADR-015 butir 6): pemanggilan ulang dengan kunci yang
/// sama tidak membuat refund kedua di penyedia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefundRequest {
    /// Kunci idempotensi (ID refund).
    pub idempotency_key: Uuid,
    /// Referensi pembayaran asal (`payment_attempt.gateway_order_ref`).
    pub payment_ref: GatewayOrderRef,
    /// Nominal Rupiah utuh (> 0).
    pub amount_idr: i64,
}

/// Jawaban penyedia atas refund.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefundAnswer {
    /// Diterima penyedia, belum dikonfirmasi berhasil (dicek ulang lewat [`RefundGateway::refund_status`]).
    Accepted {
        /// Referensi refund di penyedia.
        gateway_refund_ref: String,
    },
    /// Berhasil dikonfirmasi penyedia.
    Succeeded {
        /// Referensi refund di penyedia.
        gateway_refund_ref: String,
    },
    /// Ditolak atau gagal secara pasti menurut penyedia.
    Failed {
        /// Kode galat teknis (snake_case, tanpa data pribadi).
        error_code: &'static str,
    },
    /// Penyedia tidak mengenal kunci idempotensi ini (hanya dari [`RefundGateway::refund_status`]). Belum tentu Gagal:
    /// panggilan `refund` yang baru dikirim mungkin belum tercatat di penyedia, sehingga pemanggil memberi masa tenggang
    /// sebelum menganggapnya Gagal (TD-1614).
    NotFound,
}

/// Adaptor refund penyedia. Setiap panggilan berbatas waktu eksplisit dan tidak boleh dipanggil saat transaksi database
/// terbuka (KEPUTUSAN-125). Galat transport (`Timeout`, `Unavailable`, `InvalidResponse`) = hasil tidak diketahui:
/// pemanggil tidak mengeksekusi ulang sebelum status penyedia diketahui (AB-35).
pub trait RefundGateway: Send + Sync {
    /// Kode penyedia.
    fn provider(&self) -> &'static str;

    /// Meminta refund.
    fn refund<'a>(&'a self, request: &'a RefundRequest) -> GatewayFuture<'a, RefundAnswer>;

    /// Menanyakan status refund menurut kunci idempotensi (AB-35: status ditanyakan ke penyedia).
    fn refund_status(&self, idempotency_key: Uuid) -> GatewayFuture<'_, RefundAnswer>;
}

/// Perilaku penyedia tiruan untuk satu panggilan `refund`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimulatedRefund {
    /// Berhasil seketika.
    Succeed,
    /// Diterima; berhasil pada tanya status berikutnya.
    AcceptThenSucceed,
    /// Diterima; tetap belum berhasil pada tanya status (untuk menguji PB-19).
    AcceptForever,
    /// Gagal pasti (ditolak penyedia).
    Fail,
    /// Galat transport (hasil tidak diketahui).
    Timeout,
}

#[derive(Default)]
struct State {
    script: VecDeque<SimulatedRefund>,
    /// Refund yang tercatat di penyedia per kunci idempotensi: pemanggilan ulang tidak menggandakan refund. Penolakan
    /// pasti tidak tercatat (tidak ada refund di penyedia), sehingga kunci yang sama boleh dicoba lagi (Keuangan
    /// memproses ulang, AB-32).
    answers: HashMap<Uuid, (SimulatedRefund, bool)>,
    calls: usize,
    calls_by_key: HashMap<Uuid, usize>,
}

/// Penyedia refund tiruan di memori proses. Hasil per panggilan diambil dari antrean skrip (bawaan berhasil seketika
/// bila habis); kunci idempotensi yang sama mengembalikan jawaban pertama tanpa mengonsumsi skrip.
pub struct SimulatedRefundGateway {
    state: Mutex<State>,
}

impl Default for SimulatedRefundGateway {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl SimulatedRefundGateway {
    /// Penyedia tiruan dengan skrip hasil `script` (satu per panggilan `refund` berkunci baru).
    pub fn new(script: Vec<SimulatedRefund>) -> Self {
        Self {
            state: Mutex::new(State {
                script: script.into(),
                ..State::default()
            }),
        }
    }

    /// Jumlah panggilan `refund` yang diterima (termasuk ulangan berkunci sama).
    pub fn calls(&self) -> usize {
        self.lock().calls
    }

    /// Jumlah refund yang tercatat di penyedia (kunci idempotensi berbeda yang tidak ditolak pasti).
    pub fn distinct_refunds(&self) -> usize {
        self.lock().answers.len()
    }

    /// Jumlah panggilan `refund` untuk kunci idempotensi `key`.
    pub fn calls_for(&self, key: Uuid) -> usize {
        self.lock().calls_by_key.get(&key).copied().unwrap_or(0)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn reference(key: Uuid) -> String {
        format!("SIMRF-{}", key.simple())
    }
}

impl RefundGateway for SimulatedRefundGateway {
    fn provider(&self) -> &'static str {
        "refund_simulation"
    }

    fn refund<'a>(&'a self, request: &'a RefundRequest) -> GatewayFuture<'a, RefundAnswer> {
        Box::pin(async move {
            let mut s = self.lock();
            s.calls += 1;
            let key = request.idempotency_key;
            *s.calls_by_key.entry(key).or_insert(0) += 1;
            let behaviour = match s.answers.get(&key) {
                Some((b, _)) => *b,
                None => {
                    let b = s.script.pop_front().unwrap_or(SimulatedRefund::Succeed);
                    if b != SimulatedRefund::Fail {
                        s.answers.insert(key, (b, false));
                    }
                    b
                }
            };
            match behaviour {
                SimulatedRefund::Succeed => Ok(RefundAnswer::Succeeded {
                    gateway_refund_ref: Self::reference(key),
                }),
                SimulatedRefund::AcceptThenSucceed | SimulatedRefund::AcceptForever => {
                    Ok(RefundAnswer::Accepted {
                        gateway_refund_ref: Self::reference(key),
                    })
                }
                SimulatedRefund::Fail => Ok(RefundAnswer::Failed {
                    error_code: "refund_rejected",
                }),
                SimulatedRefund::Timeout => Err(GatewayError::Timeout),
            }
        })
    }

    fn refund_status(&self, idempotency_key: Uuid) -> GatewayFuture<'_, RefundAnswer> {
        Box::pin(async move {
            let mut s = self.lock();
            match s.answers.get_mut(&idempotency_key) {
                // Penyedia tidak mengenal kunci ini: refund belum (atau tidak pernah) sampai.
                None => Ok(RefundAnswer::NotFound),
                Some((SimulatedRefund::Succeed, _)) => Ok(RefundAnswer::Succeeded {
                    gateway_refund_ref: Self::reference(idempotency_key),
                }),
                Some((SimulatedRefund::AcceptThenSucceed, asked)) => {
                    let first = !*asked;
                    *asked = true;
                    // Pertanyaan pertama masih menunggu; berikutnya berhasil.
                    if first {
                        Ok(RefundAnswer::Accepted {
                            gateway_refund_ref: Self::reference(idempotency_key),
                        })
                    } else {
                        Ok(RefundAnswer::Succeeded {
                            gateway_refund_ref: Self::reference(idempotency_key),
                        })
                    }
                }
                Some((SimulatedRefund::AcceptForever, _)) => Ok(RefundAnswer::Accepted {
                    gateway_refund_ref: Self::reference(idempotency_key),
                }),
                Some((SimulatedRefund::Fail, _)) => Ok(RefundAnswer::Failed {
                    error_code: "refund_rejected",
                }),
                // Hasil panggilan hilang tetapi penyedia mencatatnya: status akhir diketahui lewat tanya status.
                Some((SimulatedRefund::Timeout, _)) => Err(GatewayError::Timeout),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;

    fn request(key: Uuid) -> RefundRequest {
        RefundRequest {
            idempotency_key: key,
            payment_ref: GatewayOrderRef::parse("PP-261225-ABCDEF").unwrap(),
            amount_idr: 110_000,
        }
    }

    // trace: ADR-015 butir 6 (kunci idempotensi = ID refund; percobaan ulang tidak menggandakan refund)
    #[tokio::test]
    async fn the_same_key_never_creates_a_second_refund() {
        let g = SimulatedRefundGateway::new(vec![SimulatedRefund::Succeed, SimulatedRefund::Fail]);
        let key = new_id();
        let a = g.refund(&request(key)).await.unwrap();
        let b = g.refund(&request(key)).await.unwrap();
        assert_eq!(a, b);
        assert!(matches!(a, RefundAnswer::Succeeded { .. }));
        assert_eq!((g.calls(), g.distinct_refunds()), (2, 1));
        // Skrip kedua dipakai kunci baru, bukan ulangan kunci pertama.
        let c = g.refund(&request(new_id())).await.unwrap();
        assert!(matches!(c, RefundAnswer::Failed { .. }));
    }

    // trace: AB-35 (status ditanyakan ke penyedia)
    // trace: AB-32 (Keuangan memproses ulang refund gagal dengan kunci yang sama)
    #[tokio::test]
    async fn a_definite_rejection_is_not_remembered_so_the_same_key_can_be_retried() {
        let g = SimulatedRefundGateway::new(vec![SimulatedRefund::Fail, SimulatedRefund::Succeed]);
        let key = new_id();
        assert!(matches!(
            g.refund(&request(key)).await.unwrap(),
            RefundAnswer::Failed { .. }
        ));
        assert_eq!(g.distinct_refunds(), 0);
        assert!(matches!(
            g.refund(&request(key)).await.unwrap(),
            RefundAnswer::Succeeded { .. }
        ));
        assert_eq!(
            (g.calls(), g.calls_for(key), g.distinct_refunds()),
            (2, 2, 1)
        );
    }

    #[tokio::test]
    async fn accepted_refund_is_confirmed_on_a_later_status_question() {
        let g = SimulatedRefundGateway::new(vec![
            SimulatedRefund::AcceptThenSucceed,
            SimulatedRefund::AcceptForever,
        ]);
        let (k1, k2) = (new_id(), new_id());
        assert!(matches!(
            g.refund(&request(k1)).await.unwrap(),
            RefundAnswer::Accepted { .. }
        ));
        assert!(matches!(
            g.refund_status(k1).await.unwrap(),
            RefundAnswer::Accepted { .. }
        ));
        assert!(matches!(
            g.refund_status(k1).await.unwrap(),
            RefundAnswer::Succeeded { .. }
        ));
        assert!(matches!(
            g.refund(&request(k2)).await.unwrap(),
            RefundAnswer::Accepted { .. }
        ));
        for _ in 0..3 {
            assert!(matches!(
                g.refund_status(k2).await.unwrap(),
                RefundAnswer::Accepted { .. }
            ));
        }
        // Kunci yang tidak pernah sampai ke penyedia: tidak dikenal, bukan Gagal (TD-1614).
        assert_eq!(
            g.refund_status(new_id()).await.unwrap(),
            RefundAnswer::NotFound
        );
    }

    #[tokio::test]
    async fn transport_failure_is_an_error_not_an_answer() {
        let g = SimulatedRefundGateway::new(vec![SimulatedRefund::Timeout]);
        let key = new_id();
        assert_eq!(g.refund(&request(key)).await, Err(GatewayError::Timeout));
        assert_eq!(g.refund_status(key).await, Err(GatewayError::Timeout));
    }
}
