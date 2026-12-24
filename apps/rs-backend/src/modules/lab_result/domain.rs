//! Aturan domain modul `lab_result` (US-901, US-902): bentuk isian pesan hasil dari rekanan (alasan koreksi, ID hasil,
//! nilai terstruktur `tests[]`) dan kebijakan audit objek hasil lab. Tanpa I/O.

use audit::{FieldRule, ObjectPolicy};
use envelope::FieldError;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Versi skema isi hasil (`lab_result_version.payload_schema_version`). Skema nilai terstruktur pertama (DD A10.8
/// `tests[]`, [`LabPayloadV1`]) memakai nilai 1; versi yang hanya PDF (`payload_enc` kosong) juga diisi 1 (DD A10.8).
pub(super) const PAYLOAD_SCHEMA_VERSION: i16 = 1;

/// Jumlah pemeriksaan per versi hasil (TD-1100). Usulan teknis: DD A10.8 tidak menetapkan batas; 200 menampung panel
/// MCU lengkap dan menjaga isi pesan jauh di bawah batas badan 512 KiB Partner Integration API.
pub const MAX_TESTS: usize = 200;
/// Panjang maksimal (karakter) per isian pemeriksaan. Usulan teknis (TD-1100).
const DISPLAY_MAX_CHARS: usize = 200;
const VALUE_MAX_CHARS: usize = 500;
const UNIT_MAX_CHARS: usize = 50;
const REFERENCE_RANGE_MAX_CHARS: usize = 200;
const CODE_SYSTEM_MAX_CHARS: usize = 255;
const CODE_MAX_CHARS: usize = 64;

/// Satu pemeriksaan dalam hasil lab terstruktur (DD A10.8 `tests[]`: `{code_system, code, display, value, unit,
/// reference_range}`; LOINC bila dikirim rekanan, ADR-020 butir 5). Nilai disimpan sebagai teks persis kiriman lab
/// (angka, `<0,5`, `Negatif`), tanpa ditafsirkan Ruang Sehat. Data kesehatan: `Debug` tanpa isi.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabTest {
    /// Sistem kode (mis. `http://loinc.org`); hanya bersama `code`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_system: Option<String>,
    /// Kode pemeriksaan dalam `code_system`; hanya bersama `code_system`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Nama pemeriksaan yang ditampilkan ke pasien.
    pub display: String,
    /// Nilai hasil apa adanya dari lab.
    pub value: String,
    /// Satuan nilai.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Nilai rujukan apa adanya dari lab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_range: Option<String>,
}

impl fmt::Debug for LabTest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LabTest")
            .field("coded", &self.code.is_some())
            .finish_non_exhaustive()
    }
}

/// Isi `payload_enc` skema 1 (DD A10.8): JSON `{"tests": [...]}`, dienkripsi DEK wadah `lab_result` sebelum disimpan.
/// Setiap versi berdiri sendiri (hasil lengkap versi itu), tidak digabung dengan versi sebelumnya.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LabPayloadV1 {
    pub(super) tests: Vec<LabTest>,
}

impl fmt::Debug for LabPayloadV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LabPayloadV1")
            .field("tests", &self.tests.len())
            .finish()
    }
}

fn text_field(
    errors: &mut Vec<FieldError>,
    field: String,
    raw: &str,
    max: usize,
    allow_space: bool,
) -> Option<String> {
    let v = raw.trim();
    if v.is_empty() || v.chars().count() > max {
        errors.push(FieldError::new(
            field,
            "out_of_range",
            format!("Wajib 1-{max} karakter"),
        ));
        return None;
    }
    if v.chars()
        .any(|c| c.is_control() || (!allow_space && c.is_whitespace()))
    {
        errors.push(FieldError::new(
            field,
            "invalid_format",
            "Memuat karakter yang tidak diizinkan",
        ));
        return None;
    }
    Some(v.to_owned())
}

/// Nilai terstruktur yang dinormalkan (TD-1100, US-901 AC1): 1-[`MAX_TESTS`] pemeriksaan; per pemeriksaan `display`
/// dan `value` wajib, `unit` dan `reference_range` opsional, `code_system` dan `code` berpasangan; spasi tepi dibuang,
/// teks kosong, terlalu panjang, atau berkarakter kontrol ditolak. Semua galat dikumpulkan (ADR-014 butir 4) dengan
/// field `tests[i].<isian>`.
pub fn normalize_tests(tests: Vec<LabTest>) -> Result<Vec<LabTest>, Vec<FieldError>> {
    if tests.is_empty() || tests.len() > MAX_TESTS {
        return Err(vec![FieldError::new(
            "tests",
            "out_of_range",
            format!("Jumlah pemeriksaan 1-{MAX_TESTS}"),
        )]);
    }
    let mut errors = Vec::new();
    let mut out = Vec::with_capacity(tests.len());
    for (i, t) in tests.into_iter().enumerate() {
        let f = |name: &str| format!("tests[{i}].{name}");
        let display = text_field(
            &mut errors,
            f("display"),
            &t.display,
            DISPLAY_MAX_CHARS,
            true,
        );
        let value = text_field(&mut errors, f("value"), &t.value, VALUE_MAX_CHARS, true);
        let unit = t
            .unit
            .as_deref()
            .map(|u| text_field(&mut errors, f("unit"), u, UNIT_MAX_CHARS, true));
        let reference_range = t.reference_range.as_deref().map(|r| {
            text_field(
                &mut errors,
                f("reference_range"),
                r,
                REFERENCE_RANGE_MAX_CHARS,
                true,
            )
        });
        let coding = match (t.code_system.as_deref(), t.code.as_deref()) {
            (None, None) => Some((None, None)),
            (Some(s), Some(c)) => {
                let s = text_field(
                    &mut errors,
                    f("code_system"),
                    s,
                    CODE_SYSTEM_MAX_CHARS,
                    false,
                );
                let c = text_field(&mut errors, f("code"), c, CODE_MAX_CHARS, false);
                Some((s, c))
            }
            (Some(_), None) => {
                errors.push(FieldError::new(
                    f("code"),
                    "required",
                    "Kode wajib bila sistem kode dikirim",
                ));
                None
            }
            (None, Some(_)) => {
                errors.push(FieldError::new(
                    f("code_system"),
                    "required",
                    "Sistem kode wajib bila kode dikirim",
                ));
                None
            }
        };
        let complete = (display, value, unit, reference_range, coding);
        if let (Some(display), Some(value), unit, reference_range, Some((code_system, code))) =
            complete
        {
            // Isian opsional yang dikirim tetapi salah sudah tercatat di `errors`; baris tidak dipakai.
            out.push(LabTest {
                code_system,
                code,
                display,
                value,
                unit: unit.flatten(),
                reference_range: reference_range.flatten(),
            });
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// Panjang maksimal alasan koreksi (karakter). Usulan teknis: DD A10.8 tidak menetapkan batas; 500 sama dengan batas
/// teks alasan lain (`delete_reason`), dan wajib diperiksa sebelum enkripsi (coding-standards §5.1, DD §0.2).
pub(super) const CORRECTION_REASON_MAX_CHARS: usize = 500;

/// Objek audit hasil lab (DD B1 `object_type` = `lab_result`). Hasil lab adalah data klinis: hanya nama field yang
/// tercatat (PRD §7.3); versi objek = nomor versi hasil.
pub(super) static LAB_RESULT_POLICY: ObjectPolicy = ObjectPolicy::clinical_or_document(
    "lab_result",
    &[
        FieldRule::name_only("pdf_file"),
        FieldRule::name_only("values"),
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

    fn test(display: &str, value: &str) -> LabTest {
        LabTest {
            code_system: None,
            code: None,
            display: display.into(),
            value: value.into(),
            unit: None,
            reference_range: None,
        }
    }

    // trace: TD-1100, US-901 AC1, DD A10.8 tests[]
    #[test]
    fn tests_are_trimmed_and_coding_is_paired() {
        let out = normalize_tests(vec![LabTest {
            code_system: Some(" http://loinc.org ".into()),
            code: Some("718-7".into()),
            unit: Some(" g/dL ".into()),
            reference_range: Some("12-16".into()),
            ..test("  Hemoglobin ", " 13,5 ")
        }])
        .unwrap();
        assert_eq!(out[0].display, "Hemoglobin");
        assert_eq!(out[0].value, "13,5");
        assert_eq!(out[0].unit.as_deref(), Some("g/dL"));
        assert_eq!(out[0].code_system.as_deref(), Some("http://loinc.org"));
        assert!(normalize_tests(vec![test("Golongan darah", "O")]).is_ok());
    }

    // trace: TD-1100 (negatif: kosong, terlalu banyak, isian salah dikumpulkan per indeks)
    #[test]
    fn invalid_tests_are_reported_per_index() {
        assert!(normalize_tests(Vec::new()).is_err());
        assert!(normalize_tests(vec![test("a", "b"); MAX_TESTS + 1]).is_err());
        assert!(normalize_tests(vec![test("a", "b"); MAX_TESTS]).is_ok());
        let errors = normalize_tests(vec![
            test("Hemoglobin", "13"),
            LabTest {
                code_system: Some("http://loinc.org".into()),
                unit: Some("  ".into()),
                ..test(" ", "x\u{0007}")
            },
            LabTest {
                code_system: Some("ada spasi".into()),
                code: Some("1".into()),
                reference_range: Some("r".repeat(201)),
                ..test(&"d".repeat(201), &"v".repeat(501))
            },
        ])
        .unwrap_err();
        let fields: Vec<&str> = errors.iter().map(|e| e.field.as_str()).collect();
        assert_eq!(
            fields,
            vec![
                "tests[1].display",
                "tests[1].value",
                "tests[1].unit",
                "tests[1].code",
                "tests[2].display",
                "tests[2].value",
                "tests[2].reference_range",
                "tests[2].code_system",
            ]
        );
    }

    // trace: TD-1100 (data kesehatan tidak tercetak di log)
    #[test]
    fn debug_hides_values() {
        let p = LabPayloadV1 {
            tests: vec![test("Hemoglobin", "13,5")],
        };
        let s = format!("{p:?} {:?}", p.tests[0]);
        assert!(!s.contains("Hemoglobin") && !s.contains("13,5"), "{s}");
    }

    #[test]
    fn audit_policy_is_valid() {
        assert!(LAB_RESULT_POLICY.validate().is_ok());
    }
}
