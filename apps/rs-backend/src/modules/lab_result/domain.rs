//! Aturan domain modul `lab_result` (US-901, US-902): bentuk isian pesan hasil dari rekanan dan kebijakan audit objek
//! hasil lab. Tanpa I/O.

use audit::{FieldRule, ObjectPolicy};
use envelope::FieldError;

/// Versi skema isi hasil (`lab_result_version.payload_schema_version`). Slice ini hanya PDF (`payload_enc` kosong);
/// nilai 1 dipakai juga oleh skema nilai terstruktur pertama (DD A10.8 `tests[]`).
pub(super) const PAYLOAD_SCHEMA_VERSION: i16 = 1;

/// Panjang maksimal alasan koreksi (karakter). Usulan teknis: DD A10.8 tidak menetapkan batas; 500 sama dengan batas
/// teks alasan lain (`delete_reason`), dan wajib diperiksa sebelum enkripsi (coding-standards §5.1, DD §0.2).
pub(super) const CORRECTION_REASON_MAX_CHARS: usize = 500;

/// Objek audit hasil lab (DD B1 `object_type` = `lab_result`). Hasil lab adalah data klinis: hanya nama field yang
/// tercatat (PRD §7.3); versi objek = nomor versi hasil.
pub(super) static LAB_RESULT_POLICY: ObjectPolicy = ObjectPolicy::clinical_or_document(
    "lab_result",
    &[
        FieldRule::name_only("pdf_file"),
        FieldRule::name_only("correction_reason"),
    ],
);

/// ID hasil di sistem rekanan: 1-64 karakter `[A-Za-z0-9._:-]`, diawali huruf/angka (sama dengan ID eksternal lain di
/// Partner Integration API; CHECK `ck_lab_result_external_result_id`).
pub fn valid_external_result_id(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() <= 64
        && b.first().is_some_and(u8::is_ascii_alphanumeric)
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'))
}

/// Alasan koreksi yang dinormalkan: spasi tepi dibuang; kosong, lebih dari [`CORRECTION_REASON_MAX_CHARS`], atau
/// memuat karakter kontrol selain baris baru ditolak.
pub fn normalize_correction_reason(raw: &str) -> Result<String, FieldError> {
    let v = raw.trim();
    if v.is_empty() || v.chars().count() > CORRECTION_REASON_MAX_CHARS {
        return Err(FieldError::new(
            "correction_reason",
            "out_of_range",
            "Alasan koreksi wajib 1-500 karakter",
        ));
    }
    if v.chars().any(|c| c.is_control() && c != '\n') {
        return Err(FieldError::new(
            "correction_reason",
            "invalid_format",
            "Alasan koreksi memuat karakter yang tidak diizinkan",
        ));
    }
    Ok(v.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-901 AC3, DD A10.8 (koreksi beralasan)
    #[test]
    fn correction_reason_is_trimmed_and_bounded() {
        assert_eq!(
            normalize_correction_reason("  Salah satuan hemoglobin \n").unwrap(),
            "Salah satuan hemoglobin"
        );
        assert!(normalize_correction_reason("   ").is_err());
        assert!(normalize_correction_reason(&"a".repeat(501)).is_err());
        assert!(normalize_correction_reason(&"a".repeat(500)).is_ok());
        assert!(normalize_correction_reason("baris\u{0007}bel").is_err());
    }

    // trace: ck_lab_result_external_result_id
    #[test]
    fn external_result_id_shape() {
        assert!(valid_external_result_id("HSL-2027.03:01_a"));
        assert!(!valid_external_result_id(""));
        assert!(!valid_external_result_id("-awal"));
        assert!(!valid_external_result_id("ada spasi"));
        assert!(!valid_external_result_id(&"a".repeat(65)));
        assert!(valid_external_result_id(&"a".repeat(64)));
    }

    #[test]
    fn audit_policy_is_valid() {
        assert!(LAB_RESULT_POLICY.validate().is_ok());
    }
}
