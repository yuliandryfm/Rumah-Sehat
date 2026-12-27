//! Urutan dan kursor daftar snapshot peserta pesanan (`corporate_order_participant`): tab Peserta, rekap kehadiran,
//! ringkasan hasil HR, dan daftar kehadiran Back Office (TD-2122, TD-2240).
//!
//! Kursor membawa posisi utuh baris terakhir halaman: bagian (terdaftar / tidak lagi terdaftar), kunci nama, dan ID
//! peserta, ditambah jenis urutan dan pesanan asalnya. Kursor lama yang hanya berisi ID peserta menghitung ulang kunci
//! urut dari keadaan baris saat halaman berikutnya diminta; bila baris itu sempat dihapus atau dianonimkan, kuncinya
//! pindah ke bagian "tidak lagi terdaftar" dan sisa bagian terdaftar terlewati (TD-2181). Kursor ini tidak lagi membaca
//! keadaan baris, jadi perubahan baris di tengah penelusuran tidak menggeser posisi.
//!
//! Bentuk: base64url tanpa padding dari `s1.<h|b>.<ID pesanan>.<0|1>.<ID peserta>.<kunci nama>` (ID dalam bentuk
//! `simple`, kunci nama paling akhir karena boleh memuat titik). Base64 hanya menyamarkan bentuk, bukan enkripsi: isi
//! kunci nama = nama peserta terdaftar yang sudah dilihat pemanggil di halaman yang sama, dan kunci nama bagian "tidak
//! lagi terdaftar" selalu kosong, jadi nama peserta yang dihapus atau dianonimkan tidak pernah masuk kursor
//! (KEPUTUSAN-3106). Bagi klien kursor opaque: dikirim kembali apa adanya dari `data.next_cursor`.
//!
//! Validasi server (gagal = `422` `1001` `cursor` `invalid_format`, kode yang sudah ada): bentuk dan versi, jenis urutan
//! sama dengan daftar yang diminta, ID pesanan sama dengan pesanan di path (kursor pesanan lain, termasuk milik
//! perusahaan lain, ditolak), bagian "tidak lagi terdaftar" hanya untuk urutan HR dan selalu tanpa kunci nama, kunci
//! nama bagian terdaftar tidak kosong dan tidak melebihi batas panjang nama. Pemanggil juga memastikan ID peserta ada
//! di snapshot pesanan itu.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use foundation::Uuid;

/// Versi bentuk kursor.
const VERSION: &str = "s1";
/// Batas panjang teks kursor yang dibaca (sebelum base64 dibuka).
const MAX_TEXT_LEN: usize = 1_024;
/// Batas panjang kunci nama dalam byte: `full_name` maksimal 100 karakter (`ck_corporate_order_participant_full_name`),
/// UTF-8 paling banyak 4 byte per karakter.
const MAX_NAME_KEY_BYTES: usize = 400;

/// Urutan daftar snapshot peserta pesanan (TD-2122).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SnapshotOrder {
    /// Daftar HR (rekap kehadiran, tab Peserta, ringkasan hasil, dan ekspornya): peserta terdaftar urut nama lalu ID
    /// peserta, lalu peserta yang tidak lagi terdaftar (baris dihapus atau dianonimkan) urut ID peserta saja, supaya
    /// posisi baris "Peserta tidak lagi terdaftar" tidak membocorkan huruf awal namanya (KEPUTUSAN-3106).
    Hr,
    /// Daftar Back Office: urut nama lalu ID peserta untuk semua baris (KEPUTUSAN-3202).
    Backoffice,
}

impl SnapshotOrder {
    /// Baris yang tidak lagi terdaftar diurutkan di belakang tanpa kunci nama.
    pub(super) const fn removed_last(self) -> bool {
        matches!(self, Self::Hr)
    }

    const fn tag(self) -> &'static str {
        match self {
            Self::Hr => "h",
            Self::Backoffice => "b",
        }
    }
}

/// Posisi kursor daftar snapshot peserta pesanan: kunci urut `(tidak lagi terdaftar, kunci nama, ID peserta)`. Untuk
/// [`SnapshotOrder::Hr`] baris yang tidak lagi terdaftar berkunci `(true, '', ID)`; selain itu `(false, lower(nama), ID)`.
/// Kunci nama selalu hasil `lower()` PostgreSQL yang dibaca dari query halaman yang sama (bukan `to_lowercase` Rust),
/// supaya pembandingnya identik dengan `ORDER BY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SnapshotCursor {
    pub(super) removed: bool,
    pub(super) name_key: String,
    pub(super) participant_id: Uuid,
}

impl SnapshotCursor {
    /// Parameter SQL kursor: `(removed, name_key, participant_id)`, semuanya `None` tanpa kursor.
    pub(super) fn binds(after: Option<&Self>) -> (Option<bool>, Option<&str>, Option<Uuid>) {
        after.map_or((None, None, None), |c| {
            (
                Some(c.removed),
                Some(c.name_key.as_str()),
                Some(c.participant_id),
            )
        })
    }

    /// Teks kursor untuk `data.next_cursor` daftar urutan `order` pesanan `order_id`.
    pub(super) fn encode(&self, order: SnapshotOrder, order_id: Uuid) -> String {
        let plain = format!(
            "{VERSION}.{}.{}.{}.{}.{}",
            order.tag(),
            order_id.simple(),
            if self.removed { '1' } else { '0' },
            self.participant_id.simple(),
            self.name_key,
        );
        URL_SAFE_NO_PAD.encode(plain.as_bytes())
    }

    /// Membaca kursor klien untuk daftar urutan `order` pesanan `order_id`; `None` bila tidak sah (bentuk, versi, jenis
    /// urutan, pesanan, atau bagian dan kunci nama tidak konsisten), termasuk kursor lama berisi ID peserta saja.
    pub(super) fn decode(text: &str, order: SnapshotOrder, order_id: Uuid) -> Option<Self> {
        if text.is_empty() || text.len() > MAX_TEXT_LEN {
            return None;
        }
        let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
        let plain = String::from_utf8(bytes).ok()?;
        let mut parts = plain.splitn(6, '.');
        let (version, tag, order_part, section, participant, name_key) = (
            parts.next()?,
            parts.next()?,
            parts.next()?,
            parts.next()?,
            parts.next()?,
            parts.next()?,
        );
        if version != VERSION || tag != order.tag() {
            return None;
        }
        if order_part.len() != 32 || Uuid::parse_str(order_part).ok()? != order_id {
            return None;
        }
        let removed = match section {
            "0" => false,
            "1" if order.removed_last() => true,
            _ => return None,
        };
        if participant.len() != 32 {
            return None;
        }
        let participant_id = Uuid::parse_str(participant).ok()?;
        let name_ok = if removed {
            name_key.is_empty()
        } else {
            !name_key.is_empty() && name_key.len() <= MAX_NAME_KEY_BYTES
        };
        name_ok.then(|| Self {
            removed,
            name_key: name_key.to_owned(),
            participant_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> Uuid {
        Uuid::parse_str(s).unwrap()
    }

    const ORDER: &str = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
    const OTHER_ORDER: &str = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5c";
    const PARTICIPANT: &str = "0193a1b2-0000-7000-8000-000000000001";

    fn enc(plain: &str) -> String {
        URL_SAFE_NO_PAD.encode(plain.as_bytes())
    }

    // trace: TD-2240 (kursor membawa bagian dan kunci urut), TD-2181
    #[test]
    fn cursor_round_trips_with_section_and_name_key() {
        let order = id(ORDER);
        for (o, c) in [
            (
                SnapshotOrder::Hr,
                SnapshotCursor {
                    removed: false,
                    name_key: "budi. santoso|x".into(),
                    participant_id: id(PARTICIPANT),
                },
            ),
            (
                SnapshotOrder::Hr,
                SnapshotCursor {
                    removed: true,
                    name_key: String::new(),
                    participant_id: id(PARTICIPANT),
                },
            ),
            (
                SnapshotOrder::Backoffice,
                SnapshotCursor {
                    removed: false,
                    name_key: "zaki ümit".into(),
                    participant_id: id(PARTICIPANT),
                },
            ),
        ] {
            let text = c.encode(o, order);
            assert!(
                text.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
                "{text}"
            );
            assert_eq!(SnapshotCursor::decode(&text, o, order), Some(c));
        }
    }

    // trace: TD-2240 negatif: kursor dirusak, kursor pesanan lain, jenis urutan lain, kursor lama berisi ID saja
    #[test]
    fn cursor_rejects_tampered_or_foreign_text() {
        let order = id(ORDER);
        let p = id(PARTICIPANT).simple().to_string();
        let o = order.simple().to_string();
        let good = format!("s1.h.{o}.0.{p}.budi");
        assert!(SnapshotCursor::decode(&enc(&good), SnapshotOrder::Hr, order).is_some());
        // Kursor pesanan lain (termasuk milik perusahaan lain) dan jenis urutan lain ditolak.
        assert_eq!(
            SnapshotCursor::decode(&enc(&good), SnapshotOrder::Hr, id(OTHER_ORDER)),
            None
        );
        assert_eq!(
            SnapshotCursor::decode(&enc(&good), SnapshotOrder::Backoffice, order),
            None
        );
        let long = "a".repeat(MAX_NAME_KEY_BYTES + 1);
        for bad in [
            String::new(),
            PARTICIPANT.to_string(),
            "bukan-kursor".to_string(),
            format!("{}=", enc(&good)),
            format!("{}!", enc(&good)),
            "A".repeat(MAX_TEXT_LEN + 1),
            enc(&format!("s2.h.{o}.0.{p}.budi")),
            enc(&format!("s1.x.{o}.0.{p}.budi")),
            enc(&format!("s1.h.{ORDER}.0.{p}.budi")),
            enc(&format!("s1.h.{o}.0.{PARTICIPANT}.budi")),
            enc(&format!("s1.h.{o}.2.{p}.budi")),
            enc(&format!("s1.h.{o}.0.{p}.")),
            enc(&format!("s1.h.{o}.0.{p}.{long}")),
            enc(&format!("s1.h.{o}.1.{p}.budi")),
            enc(&format!("s1.h.{o}.0.{p}")),
            enc(&format!("s1.h.{o}.0.{}z.budi", &p[..31])),
        ] {
            assert_eq!(
                SnapshotCursor::decode(&bad, SnapshotOrder::Hr, order),
                None,
                "{bad:?}"
            );
        }
        // Bagian "tidak lagi terdaftar" tidak ada di urutan Back Office.
        assert_eq!(
            SnapshotCursor::decode(
                &enc(&format!("s1.b.{o}.1.{p}.")),
                SnapshotOrder::Backoffice,
                order
            ),
            None
        );
        // Byte bukan UTF-8 ditolak.
        assert_eq!(
            SnapshotCursor::decode(
                &URL_SAFE_NO_PAD.encode([0xff_u8, 0xfe, 0x2e]),
                SnapshotOrder::Hr,
                order
            ),
            None
        );
    }
}
