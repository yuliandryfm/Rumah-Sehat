//! Aturan murni pengajuan perubahan data legal dan penetapan Super Admin oleh Verifikator (CR-054 P2 Bagian B). Tanpa
//! I/O supaya dapat diuji unit.

use crate::modules::corporate::admin_create::{LEGAL_NAME_MAX, field, text};
use crate::modules::corporate::domain::{DocumentKind, nib_format, npwp_format};
use crate::modules::corporate::error::CorporateError;
use foundation::{Sensitive, Uuid};
use std::fmt;

/// Paling banyak satu dokumen per jenis, jadi paling banyak tiga dokumen per pengajuan.
pub(super) const MAX_DOCUMENTS: usize = 3;

/// Isian pengajuan dari HR sebelum divalidasi. `None` = field tidak diubah. NPWP (Terbatas) dibungkus [`Sensitive`].
pub(super) struct RawRequest {
    pub(super) legal_name: Option<String>,
    pub(super) nib: Option<String>,
    pub(super) npwp: Option<Sensitive<String>>,
    pub(super) documents: Vec<(String, String)>,
}

impl fmt::Debug for RawRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawRequest")
            .field("documents", &self.documents.len())
            .finish_non_exhaustive()
    }
}

/// Isian tervalidasi (dipangkas, format NIB/NPWP sah, jenis dokumen unik). Tanpa `Debug` turunan (memuat NPWP).
pub(super) struct ValidRequest {
    pub(super) legal_name: Option<String>,
    pub(super) nib: Option<String>,
    pub(super) npwp: Option<String>,
    pub(super) documents: Vec<(DocumentKind, Uuid)>,
}

impl fmt::Debug for ValidRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidRequest")
            .field("documents", &self.documents.len())
            .finish_non_exhaustive()
    }
}

/// Validasi bentuk (422 per field). Nama 1-200 karakter tanpa kontrol bidi (sama dengan pendaftaran), NIB tepat 13
/// angka, NPWP tepat 16 angka (KEPUTUSAN-325); minimal satu field; 1-3 dokumen dengan jenis berbeda.
pub(super) fn validate(raw: RawRequest) -> Result<ValidRequest, CorporateError> {
    let mut errors = Vec::new();
    if raw.legal_name.is_none() && raw.nib.is_none() && raw.npwp.is_none() {
        errors.push(field(
            "$",
            "required",
            "Isi nama badan usaha, NIB, atau NPWP yang akan diubah",
        ));
    }
    let legal_name = raw.legal_name.as_deref().and_then(|v| {
        let t = text(v, LEGAL_NAME_MAX, false);
        if t.is_none() {
            errors.push(field(
                "legal_name",
                "invalid",
                "Nama badan usaha wajib, maksimal 200 karakter",
            ));
        }
        t
    });
    let nib = raw.nib.as_deref().and_then(|v| {
        let t = nib_format(v);
        if t.is_none() {
            errors.push(field("nib", "invalid_format", "NIB harus tepat 13 angka"));
        }
        t
    });
    let npwp = raw.npwp.as_ref().and_then(|v| {
        let t = npwp_format(v.expose());
        if t.is_none() {
            errors.push(field(
                "npwp",
                "invalid_format",
                "NPWP badan harus tepat 16 angka",
            ));
        }
        t
    });
    let mut documents: Vec<(DocumentKind, Uuid)> = Vec::new();
    if raw.documents.is_empty() {
        errors.push(field(
            "documents",
            "required",
            "Lampirkan minimal satu dokumen pendukung",
        ));
    } else if raw.documents.len() > MAX_DOCUMENTS {
        errors.push(field(
            "documents",
            "too_many",
            "Paling banyak tiga dokumen, satu per jenis",
        ));
    } else {
        for (i, (kind, slot)) in raw.documents.iter().enumerate() {
            let k = DocumentKind::parse(kind);
            let s = Uuid::parse_str(slot.trim()).ok();
            match (k, s) {
                (Some(k), Some(s)) if documents.iter().all(|(d, _)| *d != k) => {
                    documents.push((k, s));
                }
                (Some(_), Some(_)) => errors.push(field(
                    &format!("documents[{i}].document_kind"),
                    "duplicate",
                    "Satu dokumen per jenis",
                )),
                (None, _) => errors.push(field(
                    &format!("documents[{i}].document_kind"),
                    "invalid_choice",
                    "Pilih jenis dokumen: nib, npwp, atau authority_proof",
                )),
                (_, None) => errors.push(field(
                    &format!("documents[{i}].upload_slot_id"),
                    "invalid_format",
                    "ID slot unggah tidak valid",
                )),
            }
        }
    }
    if errors.is_empty() {
        Ok(ValidRequest {
            legal_name,
            nib,
            npwp,
            documents,
        })
    } else {
        Err(CorporateError::Validation(errors))
    }
}

/// Nilai legal tersimpan.
pub(super) struct Current<'a> {
    pub(super) legal_name: &'a str,
    pub(super) nib: &'a str,
    pub(super) npwp: &'a str,
}

/// Perubahan nyata terhadap data tersimpan: field yang sama dengan nilai sekarang dibuang. Tanpa perubahan = `None`.
pub(super) fn effective(v: &ValidRequest, cur: &Current<'_>) -> Option<Changes> {
    let c = Changes {
        legal_name: v
            .legal_name
            .clone()
            .filter(|n| n.as_str() != cur.legal_name),
        nib: v.nib.clone().filter(|n| n.as_str() != cur.nib),
        npwp: v.npwp.clone().filter(|n| n.as_str() != cur.npwp),
    };
    (c.legal_name.is_some() || c.nib.is_some() || c.npwp.is_some()).then_some(c)
}

/// Nilai baru yang benar-benar berubah. Tanpa `Debug` turunan (memuat NPWP).
pub(super) struct Changes {
    pub(super) legal_name: Option<String>,
    pub(super) nib: Option<String>,
    pub(super) npwp: Option<String>,
}

impl fmt::Debug for Changes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Changes")
            .field("fields", &self.fields())
            .finish()
    }
}

impl Changes {
    /// Nama field yang berubah, urut tetap.
    pub(super) fn fields(&self) -> Vec<&'static str> {
        let mut out = Vec::with_capacity(3);
        if self.legal_name.is_some() {
            out.push("legal_name");
        }
        if self.nib.is_some() {
            out.push("nib");
        }
        if self.npwp.is_some() {
            out.push("npwp");
        }
        out
    }
}

/// Paling banyak 4 karakter terakhir (karakter Unicode).
pub(super) fn last4(v: &str) -> String {
    let n = v.chars().count();
    v.chars().skip(n.saturating_sub(4)).collect()
}

/// Status pengajuan menurut baris keputusan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestStatus {
    /// Menunggu pemeriksaan Verifikator (tanpa baris keputusan).
    Pending,
    /// Disetujui; data perusahaan sudah diganti.
    Approved,
    /// Ditolak; data perusahaan tidak berubah.
    Rejected,
}

impl RequestStatus {
    /// Dari kolom `decision` (kosong = belum diputuskan); kode tidak dikenal = `None` (data rusak).
    pub(super) fn from_decision(decision: Option<&str>) -> Option<Self> {
        match decision {
            None => Some(Self::Pending),
            Some("approved") => Some(Self::Approved),
            Some("rejected") => Some(Self::Rejected),
            Some(_) => None,
        }
    }
}

/// Alasan penetapan Super Admin oleh Verifikator (`corporate_super_admin_assignment.reason_code`, daftar tertutup).
/// `super_admin_unreachable` dari jawaban pemilik Q3; dua lainnya usulan teknis (TD-606: perusahaan tanpa Super Admin
/// aktif) yang menunggu konfirmasi pemilik.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AssignmentReason {
    /// Super Admin HR tidak dapat dihubungi (Q3).
    SuperAdminUnreachable,
    /// Super Admin HR sudah tidak bekerja di perusahaan.
    SuperAdminLeftCompany,
    /// Perusahaan tidak punya Super Admin HR aktif.
    NoActiveSuperAdmin,
}

impl AssignmentReason {
    /// Semua kode, urut tampilan.
    pub(super) const ALL: [Self; 3] = [
        Self::SuperAdminUnreachable,
        Self::SuperAdminLeftCompany,
        Self::NoActiveSuperAdmin,
    ];

    /// Kode tersimpan.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::SuperAdminUnreachable => "super_admin_unreachable",
            Self::SuperAdminLeftCompany => "super_admin_left_company",
            Self::NoActiveSuperAdmin => "no_active_super_admin",
        }
    }

    /// Mengurai kode; di luar daftar = `None`.
    pub(super) fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(
        name: Option<&str>,
        nib: Option<&str>,
        npwp: Option<&str>,
        docs: &[(&str, &str)],
    ) -> RawRequest {
        RawRequest {
            legal_name: name.map(str::to_owned),
            nib: nib.map(str::to_owned),
            npwp: npwp.map(|v| Sensitive::new(v.to_owned())),
            documents: docs
                .iter()
                .map(|(k, s)| ((*k).to_owned(), (*s).to_owned()))
                .collect(),
        }
    }

    const SLOT: &str = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
    const SLOT2: &str = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";

    fn field_codes(e: CorporateError) -> Vec<(String, String)> {
        match e {
            CorporateError::Validation(v) => v.into_iter().map(|f| (f.field, f.code)).collect(),
            other => panic!("bukan validasi: {other:?}"),
        }
    }

    // trace: CR-054 P2 Bagian B (Q4: nama/NIB/NPWP + dokumen pendukung; format KEPUTUSAN-325)
    #[test]
    fn validation_requires_a_field_and_a_document_and_reuses_registration_formats() {
        let v = validate(raw(
            Some("  PT Baru Sejahtera  "),
            Some("1234567890123"),
            None,
            &[("nib", SLOT)],
        ))
        .unwrap();
        assert_eq!(v.legal_name.as_deref(), Some("PT Baru Sejahtera"));
        assert_eq!(v.nib.as_deref(), Some("1234567890123"));
        assert!(v.npwp.is_none());
        assert_eq!(v.documents.len(), 1);

        let e = field_codes(validate(raw(None, None, None, &[])).unwrap_err());
        assert!(e.contains(&("$".into(), "required".into())));
        assert!(e.contains(&("documents".into(), "required".into())));

        let e = field_codes(
            validate(raw(
                None,
                Some("12345"),
                Some("123"),
                &[("akta", SLOT), ("npwp", "bukan-uuid")],
            ))
            .unwrap_err(),
        );
        assert!(e.contains(&("nib".into(), "invalid_format".into())));
        assert!(e.contains(&("npwp".into(), "invalid_format".into())));
        assert!(e.contains(&("documents[0].document_kind".into(), "invalid_choice".into())));
        assert!(e.contains(&(
            "documents[1].upload_slot_id".into(),
            "invalid_format".into()
        )));

        let e = field_codes(
            validate(raw(
                Some("PT X"),
                None,
                None,
                &[("nib", SLOT), ("nib", SLOT2)],
            ))
            .unwrap_err(),
        );
        assert_eq!(
            e,
            [("documents[1].document_kind".into(), "duplicate".into())]
        );
        let many = [
            ("nib", SLOT),
            ("npwp", SLOT),
            ("authority_proof", SLOT),
            ("nib", SLOT),
        ];
        let e = field_codes(validate(raw(Some("PT X"), None, None, &many)).unwrap_err());
        assert_eq!(e, [("documents".into(), "too_many".into())]);
        assert!(validate(raw(Some("PT\u{202E}X"), None, None, &[("nib", SLOT)])).is_err());
        assert!(validate(raw(Some(&"a".repeat(201)), None, None, &[("nib", SLOT)])).is_err());
    }

    // trace: CR-054 P2 Bagian B (field sama dengan data tersimpan tidak dihitung sebagai perubahan)
    #[test]
    fn effective_changes_drop_unchanged_fields() {
        let v = validate(raw(
            Some("PT Lama"),
            Some("1234567890123"),
            Some("1234567890123456"),
            &[("npwp", SLOT)],
        ))
        .unwrap();
        let cur = Current {
            legal_name: "PT Lama",
            nib: "1234567890123",
            npwp: "9999999999999999",
        };
        let c = effective(&v, &cur).unwrap();
        assert_eq!(c.fields(), ["npwp"]);
        let same = Current {
            legal_name: "PT Lama",
            nib: "1234567890123",
            npwp: "1234567890123456",
        };
        assert!(effective(&v, &same).is_none());
        // Debug tidak pernah memuat nilai.
        assert!(!format!("{c:?}").contains("1234567890123456"));
        assert!(!format!("{v:?}").contains("1234567890123456"));
    }

    #[test]
    fn status_and_reason_codes_are_closed() {
        assert_eq!(
            RequestStatus::from_decision(None),
            Some(RequestStatus::Pending)
        );
        assert_eq!(
            RequestStatus::from_decision(Some("approved")),
            Some(RequestStatus::Approved)
        );
        assert_eq!(
            RequestStatus::from_decision(Some("rejected")),
            Some(RequestStatus::Rejected)
        );
        assert_eq!(RequestStatus::from_decision(Some("cancelled")), None);
        for r in AssignmentReason::ALL {
            assert_eq!(AssignmentReason::parse(r.as_str()), Some(r));
        }
        assert_eq!(AssignmentReason::parse("other"), None);
        assert_eq!(last4("1234567890123456"), "3456");
        assert_eq!(last4("12"), "12");
    }
}
