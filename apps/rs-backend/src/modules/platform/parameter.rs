//! Definisi parameter bisnis US-812 (PRD §3.7, DD A6.3): kode, lingkup yang sah, dan satuan yang ditentukan sistem.
//! Fungsi murni tanpa I/O. Daftar ini sama dengan CHECK `ck_business_parameter_definition` di migrasi
//! `20261210810000_platform_business_parameter.sql` (lapis kedua di database).
//!
//! Hanya PB-01-PB-10 dan PB-15-PB-20. PB-11 (margin), PB-12 (biaya rekanan), PB-13 (tarif konsultasi), PB-14 (dokumen
//! izin wajib, tabel `document_requirement`) dan PB-21 (tarif pajak) disimpan di tabel lain (DD A6.3) dan tidak dapat
//! diatur lewat jalur ini. Nilai parameter tidak ada di kode: nilai awal hanya di migrasi (PRD §3.7).

use envelope::FieldError;

/// Satuan nilai parameter (DD A6.3 `unit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterUnit {
    /// Menit.
    Minute,
    /// Jam.
    Hour,
    /// Hari kalender.
    Day,
    /// Hari kerja menurut kalender hari kerja Super Admin (UP-37).
    Workday,
    /// Jumlah (PB-10: sisa nomor antrean).
    Count,
}

impl ParameterUnit {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minute => "minute",
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Workday => "workday",
            Self::Count => "count",
        }
    }

    /// Dari kode database; kode tidak dikenal = `None`.
    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Minute,
            Self::Hour,
            Self::Day,
            Self::Workday,
            Self::Count,
        ]
        .into_iter()
        .find(|u| u.as_str() == s)
    }
}

/// Lingkup PB-01: per jenis layanan terjadwal (DD A6.3).
const SCHEDULED_SERVICES: &[&str] = &[
    "consultation",
    "clinic_registration",
    "lab_registration",
    "home_visit",
];
/// Lingkup PB-08: dua waktu pengingat (DD A6.3).
const REMINDERS: &[&str] = &["reminder_1", "reminder_2"];
/// Tanpa lingkup.
const NO_SCOPE: &[&str] = &[""];

/// Definisi satu parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParameterDefinition {
    /// Kode database (`pb_01` ...).
    pub code: &'static str,
    /// Lingkup yang sah; `[""]` bila tanpa lingkup.
    pub scopes: &'static [&'static str],
    /// Satuan yang ditentukan.
    pub unit: ParameterUnit,
}

const fn def(
    code: &'static str,
    scopes: &'static [&'static str],
    unit: ParameterUnit,
) -> ParameterDefinition {
    ParameterDefinition { code, scopes, unit }
}

/// Semua parameter yang diatur lewat US-812 AC1, urut kode. Satuan mengikuti teks nilai awal PRD §3.7 dan DD A6.3.
pub const DEFINITIONS: [ParameterDefinition; 16] = [
    def("pb_01", SCHEDULED_SERVICES, ParameterUnit::Hour),
    def("pb_02", NO_SCOPE, ParameterUnit::Minute),
    def("pb_03", NO_SCOPE, ParameterUnit::Minute),
    def("pb_04", NO_SCOPE, ParameterUnit::Hour),
    def("pb_05", NO_SCOPE, ParameterUnit::Workday),
    def("pb_06", NO_SCOPE, ParameterUnit::Hour),
    def("pb_07", NO_SCOPE, ParameterUnit::Minute),
    def("pb_08", REMINDERS, ParameterUnit::Hour),
    def("pb_09", NO_SCOPE, ParameterUnit::Day),
    def("pb_10", NO_SCOPE, ParameterUnit::Count),
    def("pb_15", NO_SCOPE, ParameterUnit::Hour),
    def("pb_16", NO_SCOPE, ParameterUnit::Workday),
    def("pb_17", NO_SCOPE, ParameterUnit::Hour),
    def("pb_18", NO_SCOPE, ParameterUnit::Day),
    def("pb_19", NO_SCOPE, ParameterUnit::Hour),
    def("pb_20", NO_SCOPE, ParameterUnit::Workday),
];

/// Definisi menurut kode.
pub fn definition(code: &str) -> Option<&'static ParameterDefinition> {
    DEFINITIONS.iter().find(|d| d.code == code)
}

/// Batas atas teknis nilai: rentang `integer` 32-bit positif, supaya aman di JSON/JavaScript dan di perhitungan
/// waktu pemakai. Bukan batas bisnis (batas bisnis per parameter tidak dinyatakan PRD; AC1 hanya "angka positif").
pub const MAX_VALUE: i64 = i32::MAX as i64;

/// Kunci parameter yang sudah diperiksa terhadap [`DEFINITIONS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParameterKey {
    definition: &'static ParameterDefinition,
    scope: &'static str,
}

impl ParameterKey {
    /// Kunci dari kode dan lingkup; kombinasi di luar definisi = `None`.
    pub fn new(code: &str, scope: &str) -> Option<Self> {
        let definition = definition(code)?;
        let scope = definition.scopes.iter().copied().find(|s| *s == scope)?;
        Some(Self { definition, scope })
    }

    /// Kode database.
    pub fn code(&self) -> &'static str {
        self.definition.code
    }

    /// Lingkup (`""` bila tanpa lingkup).
    pub fn scope(&self) -> &'static str {
        self.scope
    }

    /// Satuan yang ditentukan.
    pub fn unit(&self) -> ParameterUnit {
        self.definition.unit
    }
}

/// Memeriksa isian perubahan parameter (US-812 AC1, AC3). Nilai kosong, nol, negatif, atau di atas batas teknis
/// ditolak; kode dan lingkup harus cocok dengan definisi.
pub fn validate_change(
    code: &str,
    scope: &str,
    value: Option<i64>,
) -> Result<(ParameterKey, i64), Vec<FieldError>> {
    let mut errors = Vec::new();
    let key = match definition(code) {
        None => {
            errors.push(FieldError::new(
                "param_code",
                "unknown",
                "Parameter tidak dikenal atau tidak dapat diatur di sini",
            ));
            None
        }
        Some(_) => {
            let k = ParameterKey::new(code, scope);
            if k.is_none() {
                errors.push(FieldError::new(
                    "scope_key",
                    "invalid",
                    "Lingkup tidak berlaku untuk parameter ini",
                ));
            }
            k
        }
    };
    let value = match value {
        None => {
            errors.push(FieldError::new("value", "required", "Nilai wajib diisi"));
            None
        }
        Some(v) if v <= 0 => {
            errors.push(FieldError::new(
                "value",
                "not_positive",
                "Nilai harus angka bulat lebih dari nol",
            ));
            None
        }
        Some(v) if v > MAX_VALUE => {
            errors.push(FieldError::new("value", "too_large", "Nilai terlalu besar"));
            None
        }
        Some(v) => Some(v),
    };
    match (key, value) {
        (Some(k), Some(v)) if errors.is_empty() => Ok((k, v)),
        _ => Err(errors),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-812 AC1 (PB-01-PB-10, PB-15-PB-20; satuan ditentukan), DD A6.3
    #[test]
    fn definitions_cover_exactly_the_us812_parameters() {
        let codes: Vec<&str> = DEFINITIONS.iter().map(|d| d.code).collect();
        let expected: Vec<String> = (1..=10)
            .chain(15..=20)
            .map(|n| format!("pb_{n:02}"))
            .collect();
        assert_eq!(codes, expected);
        for (code, unit) in [
            ("pb_05", ParameterUnit::Workday),
            ("pb_16", ParameterUnit::Workday),
            ("pb_20", ParameterUnit::Workday),
            ("pb_10", ParameterUnit::Count),
        ] {
            assert_eq!(definition(code).unwrap().unit, unit, "{code}");
        }
        assert_eq!(definition("pb_01").unwrap().scopes.len(), 4);
        assert_eq!(definition("pb_08").unwrap().scopes, REMINDERS);
        // PB-11-PB-14 dan PB-21 di tabel lain.
        for other in ["pb_11", "pb_12", "pb_13", "pb_14", "pb_21", "PB-01", ""] {
            assert!(definition(other).is_none(), "{other}");
        }
    }

    #[test]
    fn units_round_trip() {
        for d in DEFINITIONS {
            assert_eq!(ParameterUnit::parse(d.unit.as_str()), Some(d.unit));
        }
        assert_eq!(ParameterUnit::parse("second"), None);
    }

    // trace: US-812 AC3 (kosong, negatif, nol ditolak)
    #[test]
    fn invalid_values_and_keys_are_rejected() {
        let field = |r: Result<(ParameterKey, i64), Vec<FieldError>>| -> Vec<String> {
            r.unwrap_err().iter().map(|e| e.field.clone()).collect()
        };
        assert_eq!(field(validate_change("pb_02", "", None)), ["value"]);
        assert_eq!(field(validate_change("pb_02", "", Some(0))), ["value"]);
        assert_eq!(field(validate_change("pb_02", "", Some(-15))), ["value"]);
        assert_eq!(
            field(validate_change("pb_02", "", Some(MAX_VALUE + 1))),
            ["value"]
        );
        assert_eq!(field(validate_change("pb_14", "", Some(1))), ["param_code"]);
        assert_eq!(field(validate_change("pb_01", "", Some(1))), ["scope_key"]);
        assert_eq!(
            field(validate_change("pb_02", "consultation", Some(1))),
            ["scope_key"]
        );
        assert_eq!(
            field(validate_change("pb_08", "reminder_3", None)),
            ["scope_key", "value"]
        );
    }

    #[test]
    fn valid_changes_carry_the_defined_unit() {
        let (k, v) = validate_change("pb_01", "home_visit", Some(12)).unwrap();
        assert_eq!(
            (k.code(), k.scope(), k.unit(), v),
            ("pb_01", "home_visit", ParameterUnit::Hour, 12)
        );
        let (k, v) = validate_change("pb_10", "", Some(MAX_VALUE)).unwrap();
        assert_eq!((k.unit(), v), (ParameterUnit::Count, MAX_VALUE));
    }
}
