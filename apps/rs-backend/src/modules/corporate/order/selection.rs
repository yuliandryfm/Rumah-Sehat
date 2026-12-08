//! Aturan murni pilihan peserta pesanan korporat tanpa I/O (CR-051 P4, US-1906 AC1, AC1b-AC1e, AC4; KEPUTUSAN-1423,
//! KEPUTUSAN-1424, KEPUTUSAN-1438).
//!
//! - [`parse_selection`]: HR memilih tepat salah satu dari grup peserta (`participant_group_ids`, 1-50 ID, ganda
//!   diabaikan) atau pilihan bawaan "Semua peserta" (`all_participants: true`, `[USER]` U-13). Jumlah peserta tidak
//!   pernah dari klien (AC1d).
//! - [`participant_set_version`]: sidik himpunan peserta (pilihan + ID dan versi setiap peserta, urut ID). Pratinjau
//!   mengembalikannya; ringkasan dan konfirmasi membawanya kembali dan server menghitung ulang. Berbeda = `409` `3131`
//!   (AC4). Versi peserta ikut supaya perubahan data seseorang (mis. email) sesudah pratinjau juga terdeteksi, karena
//!   snapshot menyalin data saat konfirmasi.
//! - [`count_status`]: jumlah dibandingkan minimal/maksimal paket untuk penanda pratinjau (AC1b): kurang dari minimal
//!   tetap boleh (ditagih minimal, KEPUTUSAN-737), lebih dari maksimal ditolak saat ringkasan (`3121`).

use envelope::FieldError;
use foundation::Uuid;

/// Batas grup per pesanan (KEPUTUSAN-1424).
pub(super) const GROUPS_MAX: usize = 50;

/// Pilihan peserta yang sah. Grup selalu urut dan tanpa ganda, sehingga dua kiriman dengan grup yang sama dalam urutan
/// berbeda dianggap sama (KU-05).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::modules::corporate) enum Selection {
    /// Semua peserta aktif perusahaan (U-13).
    All,
    /// Gabungan anggota aktif grup-grup ini.
    Groups(Vec<Uuid>),
}

impl Selection {
    /// ID grup terpilih (kosong untuk "Semua peserta").
    pub(super) fn group_ids(&self) -> &[Uuid] {
        match self {
            Self::All => &[],
            Self::Groups(ids) => ids,
        }
    }

    pub(super) fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }
}

/// Isian pilihan mentah dari permintaan.
pub(in crate::modules::corporate) struct RawSelection<'a> {
    pub(in crate::modules::corporate) group_ids: Option<&'a [String]>,
    pub(in crate::modules::corporate) all_participants: Option<bool>,
}

const FIELD_GROUPS: &str = "participant_group_ids";

/// Memeriksa pilihan peserta: tepat salah satu dari grup (1-50) atau semua peserta. Galat isian
/// `participant_group_ids`.
pub(in crate::modules::corporate) fn parse_selection(
    raw: &RawSelection<'_>,
) -> Result<Selection, FieldError> {
    let all = raw.all_participants == Some(true);
    let groups = raw.group_ids.filter(|g| !g.is_empty());
    match (all, groups) {
        (true, Some(_)) => Err(FieldError::new(
            FIELD_GROUPS,
            "not_allowed",
            "Pilih grup peserta atau semua peserta, tidak keduanya",
        )),
        (true, None) => Ok(Selection::All),
        (false, None) => Err(FieldError::new(
            FIELD_GROUPS,
            "required",
            "Pilih minimal satu grup peserta atau semua peserta",
        )),
        (false, Some(raw_ids)) => {
            let mut ids = Vec::with_capacity(raw_ids.len());
            for r in raw_ids {
                let id = Uuid::parse_str(r).map_err(|_| {
                    FieldError::new(FIELD_GROUPS, "invalid_format", "Grup peserta tidak valid")
                })?;
                ids.push(id);
            }
            ids.sort_unstable();
            ids.dedup();
            if ids.len() > GROUPS_MAX {
                return Err(FieldError::new(
                    FIELD_GROUPS,
                    "too_many",
                    "Paling banyak 50 grup per pesanan",
                ));
            }
            Ok(Selection::Groups(ids))
        }
    }
}

/// Satu anggota himpunan peserta: ID dan versi data peserta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Member {
    pub(super) id: Uuid,
    pub(super) version: i32,
}

/// Sidik himpunan peserta (64 heksadesimal SHA-256): pilihan dan pasangan (ID, versi) setiap anggota, urut ID.
pub(super) fn participant_set_version(selection: &Selection, members: &[Member]) -> String {
    let mut sorted: Vec<Member> = members.to_vec();
    sorted.sort_unstable_by_key(|m| m.id);
    let mut b = Vec::with_capacity(64 + sorted.len() * 20);
    b.extend_from_slice(b"rs.corporate_order_participant_set.v1");
    match selection {
        Selection::All => b.push(0),
        Selection::Groups(ids) => {
            b.push(1);
            b.extend_from_slice(&u64::try_from(ids.len()).unwrap_or(u64::MAX).to_be_bytes());
            for id in ids {
                b.extend_from_slice(id.as_bytes());
            }
        }
    }
    b.extend_from_slice(
        &u64::try_from(sorted.len())
            .unwrap_or(u64::MAX)
            .to_be_bytes(),
    );
    for m in &sorted {
        b.extend_from_slice(m.id.as_bytes());
        b.extend_from_slice(&m.version.to_be_bytes());
    }
    crypto::sha256(&b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// Bentuk sidik himpunan yang sah (64 heksadesimal huruf kecil).
pub(super) fn is_set_version(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// Penanda jumlah peserta terhadap kapasitas paket (US-1906 AC1b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CountStatus {
    /// Kurang dari minimal: tetap dapat dipesan, ditagih sebanyak minimal (KEPUTUSAN-737).
    BelowMinimum,
    /// Di antara minimal dan maksimal.
    WithinRange,
    /// Lebih dari maksimal: ringkasan ditolak `3121` (KEPUTUSAN-1143).
    AboveMaximum,
}

pub(super) fn count_status(count: i64, min: i32, max: i32) -> CountStatus {
    if count > i64::from(max) {
        CountStatus::AboveMaximum
    } else if count < i64::from(min) {
        CountStatus::BelowMinimum
    } else {
        CountStatus::WithinRange
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;

    fn raw<'a>(g: Option<&'a [String]>, all: Option<bool>) -> RawSelection<'a> {
        RawSelection {
            group_ids: g,
            all_participants: all,
        }
    }

    // trace: US-1906 AC1e (tepat salah satu: grup atau semua peserta), AC1d, KEPUTUSAN-1424 (≤ 50 grup)
    #[test]
    fn selection_is_exactly_groups_or_all_participants() {
        let a = new_id();
        let b = new_id();
        let ids = vec![b.to_string(), a.to_string(), b.to_string()];
        let mut sorted = vec![a, b];
        sorted.sort_unstable();
        assert_eq!(
            parse_selection(&raw(Some(&ids), None)).unwrap(),
            Selection::Groups(sorted.clone()),
            "urut dan tanpa ganda"
        );
        assert_eq!(
            parse_selection(&raw(Some(&ids), Some(false))).unwrap(),
            Selection::Groups(sorted)
        );
        assert_eq!(
            parse_selection(&raw(None, Some(true))).unwrap(),
            Selection::All
        );
        assert_eq!(
            parse_selection(&raw(Some(&[]), Some(true))).unwrap(),
            Selection::All
        );
        let code = |r: RawSelection<'_>| parse_selection(&r).unwrap_err().code;
        assert_eq!(code(raw(Some(&ids), Some(true))), "not_allowed");
        assert_eq!(code(raw(None, None)), "required");
        assert_eq!(code(raw(Some(&[]), Some(false))), "required");
        assert_eq!(
            code(raw(Some(&["bukan-uuid".to_string()]), None)),
            "invalid_format"
        );
        let many: Vec<String> = (0..=GROUPS_MAX).map(|_| new_id().to_string()).collect();
        assert_eq!(code(raw(Some(&many), None)), "too_many");
        let max: Vec<String> = (0..GROUPS_MAX).map(|_| new_id().to_string()).collect();
        assert!(parse_selection(&raw(Some(&max), None)).is_ok());
    }

    // trace: US-1906 AC4 (anggota berubah = persetujuan ulang), KEPUTUSAN-1423
    #[test]
    fn set_version_tracks_selection_membership_and_participant_versions() {
        let g = new_id();
        let p1 = Member {
            id: new_id(),
            version: 1,
        };
        let p2 = Member {
            id: new_id(),
            version: 3,
        };
        let sel = Selection::Groups(vec![g]);
        let v = participant_set_version(&sel, &[p1, p2]);
        assert!(is_set_version(&v));
        assert_eq!(
            v,
            participant_set_version(&sel, &[p2, p1]),
            "urutan tidak berpengaruh"
        );
        assert_ne!(v, participant_set_version(&sel, &[p1]), "anggota keluar");
        assert_ne!(
            v,
            participant_set_version(&sel, &[p1, Member { version: 4, ..p2 }]),
            "data peserta diubah"
        );
        assert_ne!(v, participant_set_version(&Selection::All, &[p1, p2]));
        assert_ne!(
            v,
            participant_set_version(&Selection::Groups(vec![g, new_id()]), &[p1, p2])
        );
        assert!(!is_set_version(&v.to_uppercase()));
        assert!(!is_set_version(&v[1..]));
    }

    // trace: US-1906 AC1b (penanda minimal/maksimal), KEPUTUSAN-737, KEPUTUSAN-1143
    #[test]
    fn count_is_flagged_against_package_capacity() {
        assert_eq!(count_status(4, 5, 10), CountStatus::BelowMinimum);
        assert_eq!(count_status(5, 5, 10), CountStatus::WithinRange);
        assert_eq!(count_status(10, 5, 10), CountStatus::WithinRange);
        assert_eq!(count_status(11, 5, 10), CountStatus::AboveMaximum);
    }
}
