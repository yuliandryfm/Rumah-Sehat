//! Ubah data pendaftaran rekanan oleh Verifikator (TD-656, melengkapi US-205 AC1).
//!
//! - **Cakupan**: data yang diisi saat mendaftarkan (nama badan dan nama tampil, jenis dan "sekaligus outlet", alamat,
//!   zona waktu, sumber sistem), dengan aturan validasi yang sama ([`super::onboarding::partner_fields`]). Dokumen izin
//!   tidak diubah di sini (diperiksa per dokumen, US-205 AC2); rekening dimasukkan Keuangan (US-1923).
//! - **Status**: hanya rekanan Menunggu verifikasi (KEPUTUSAN usulan TD-656). Rekanan Aktif, Nonaktif, atau Ditolak
//!   `409` `3005` (gagal-tertutup sampai pemilik memutuskan perubahan data rekanan Aktif); terhapus atau tidak ada `404`.
//! - **Versi**: detail membawa `data_version` (SHA-256 atas data yang dapat diubah, status, dan kemampuan). Permintaan
//!   yang membawa versi berbeda dari data tersimpan ditolak `409` `3504` tanpa efek, sehingga perubahan Verifikator
//!   lain sejak detail dibuka tidak tertimpa diam-diam.
//! - **Transaksi**: kunci baris rekanan `FOR UPDATE` lebih dulu (urutan kunci sama dengan keputusan verifikasi dan
//!   hapus lunak), periksa status dan versi, tulis data, ganti kemampuan bila jenis berubah (kemampuan lama dihapus
//!   lunak, ADR-003), lalu E-10 `partner_updated` di transaksi yang sama (`in_audited_tx`). Permintaan tanpa perubahan
//!   tidak menulis apa pun dan tidak mencatat event.
//!
//! Event audit tanpa teks bebas: nama, alamat, dan kode pos hanya nama field (ADR-009 butir 7).

use super::error::CatalogError;
use super::onboarding::{
    DETAIL_ROUTE, PARTNER_POLICY, PartnerFields, RawPartnerFields, actor, audited, code_value,
    context, event, gate, partner_fields,
};
use super::onboarding_repo::{self as repo, EditableRow, PartnerUpdate};
use audit::{EventCode, FieldChange, Value, in_audited_tx};
use authz::Principal;
use envelope::FieldError;
use foundation::{Clock, Uuid};
use sqlx::PgPool;

/// Data rekanan yang dipakai token versi (`data_version`).
pub(super) struct Snapshot<'a> {
    pub(super) legal_name: &'a str,
    pub(super) display_name: &'a str,
    pub(super) partner_type: &'a str,
    pub(super) address_line: &'a str,
    pub(super) province_name: &'a str,
    pub(super) city_name: &'a str,
    pub(super) postal_code: Option<&'a str>,
    pub(super) time_zone: &'a str,
    pub(super) system_source: &'a str,
    pub(super) lifecycle_status: &'a str,
    pub(super) capabilities: &'a [String],
}

/// Token versi data rekanan: SHA-256 (heksadesimal) atas setiap nilai dengan awalan panjang 4 byte big-endian (nilai
/// kosong opsional ditandai satu byte), kemampuan terurut. Berubah bila salah satu data yang dapat diubah, status, atau
/// kemampuan berubah; token opaque yang dikirim balik klien apa adanya.
pub(super) fn data_version(s: &Snapshot<'_>) -> String {
    fn put(bytes: &mut Vec<u8>, v: &str) {
        let len = u32::try_from(v.len()).unwrap_or(u32::MAX);
        bytes.extend_from_slice(&len.to_be_bytes());
        bytes.extend_from_slice(v.as_bytes());
    }
    let mut bytes = Vec::new();
    for v in [
        s.legal_name,
        s.display_name,
        s.partner_type,
        s.address_line,
        s.province_name,
        s.city_name,
    ] {
        put(&mut bytes, v);
    }
    match s.postal_code {
        None => bytes.push(0),
        Some(v) => {
            bytes.push(1);
            put(&mut bytes, v);
        }
    }
    for v in [s.time_zone, s.system_source, s.lifecycle_status] {
        put(&mut bytes, v);
    }
    let mut caps: Vec<&str> = s.capabilities.iter().map(String::as_str).collect();
    caps.sort_unstable();
    caps.dedup();
    let n = u32::try_from(caps.len()).unwrap_or(u32::MAX);
    bytes.extend_from_slice(&n.to_be_bytes());
    for c in caps {
        put(&mut bytes, c);
    }
    crypto::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Permintaan ubah data yang sudah divalidasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PartnerEdit {
    pub(super) fields: PartnerFields,
    pub(super) data_version: String,
}

/// Validasi ubah data (`1001` per field): aturan data rekanan sama dengan pendaftaran, ditambah `data_version` wajib
/// berupa 64 karakter heksadesimal huruf kecil (bentuk token dari detail).
pub(super) fn edit_input(
    raw: &RawPartnerFields<'_>,
    data_version: &str,
) -> Result<PartnerEdit, CatalogError> {
    let mut e = Vec::new();
    let fields = partner_fields(&mut e, raw);
    let v = data_version.trim();
    let version_ok = v.len() == 64 && v.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    if !version_ok {
        e.push(FieldError::new(
            "data_version",
            "invalid_format",
            "Versi data tidak valid. Muat ulang detail rekanan",
        ));
    }
    match fields {
        Some(fields) if e.is_empty() => Ok(PartnerEdit {
            fields,
            data_version: v.to_string(),
        }),
        _ => Err(CatalogError::Validation(e)),
    }
}

fn snapshot<'a>(row: &'a EditableRow, capabilities: &'a [String]) -> Snapshot<'a> {
    Snapshot {
        legal_name: &row.legal_name,
        display_name: &row.display_name,
        partner_type: &row.partner_type,
        address_line: &row.address_line,
        province_name: &row.province_name,
        city_name: &row.city_name,
        postal_code: row.postal_code.as_deref(),
        time_zone: &row.time_zone,
        system_source: &row.system_source,
        lifecycle_status: &row.lifecycle_status,
        capabilities,
    }
}

/// Daftar perubahan untuk E-10: teks bebas hanya nama field, kode dan kemampuan dengan nilai lama dan baru.
fn changes(
    row: &EditableRow,
    old_caps: &[String],
    new: &PartnerFields,
) -> Result<Vec<FieldChange>, CatalogError> {
    let mut out = Vec::new();
    for (name, old, new) in [
        (
            "legal_name",
            row.legal_name.as_str(),
            new.legal_name.as_str(),
        ),
        (
            "display_name",
            row.display_name.as_str(),
            new.display_name.as_str(),
        ),
        (
            "address_line",
            row.address_line.as_str(),
            new.address_line.as_str(),
        ),
        (
            "province_name",
            row.province_name.as_str(),
            new.province_name.as_str(),
        ),
        ("city_name", row.city_name.as_str(), new.city_name.as_str()),
        ("time_zone", row.time_zone.as_str(), new.time_zone),
    ] {
        if old != new {
            out.push(FieldChange::changed(name));
        }
    }
    if row.postal_code.as_deref() != new.postal_code.as_deref() {
        out.push(FieldChange::changed("postal_code"));
    }
    for (name, old, new) in [
        (
            "partner_type",
            row.partner_type.as_str(),
            new.partner_type.as_str(),
        ),
        (
            "system_source",
            row.system_source.as_str(),
            new.system_source.as_str(),
        ),
    ] {
        if old != new {
            out.push(FieldChange::new(
                name,
                Some(code_value(old)?),
                Some(code_value(new)?),
            ));
        }
    }
    for (name, cap) in [
        ("serves_clinic", "clinic"),
        ("serves_lab", "lab"),
        ("serves_outlet", "outlet"),
    ] {
        let before = old_caps.iter().any(|c| c == cap);
        let after = new.capabilities.contains(&cap);
        if before != after {
            out.push(FieldChange::new(
                name,
                Some(Value::Bool(before)),
                Some(Value::Bool(after)),
            ));
        }
    }
    Ok(out)
}

/// Mengubah data pendaftaran rekanan Menunggu verifikasi (TD-656). `Ok(true)` bila ada yang berubah (E-10
/// `partner_updated`), `Ok(false)` bila isian sama dengan data tersimpan (tanpa tulis, tanpa event).
pub(super) async fn update(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    input: PartnerEdit,
) -> Result<bool, CatalogError> {
    gate(principal, DETAIL_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let now = clock.now();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let row = repo::lock_partner_for_edit(conn, partner_id)
                .await?
                .ok_or(CatalogError::NotFound)?;
            if row.lifecycle_status != "pending_verification" {
                return Err(CatalogError::Conflict);
            }
            let old_caps = repo::capabilities(conn, partner_id).await?;
            if data_version(&snapshot(&row, &old_caps)) != input.data_version {
                return Err(CatalogError::PartnerDataChanged);
            }
            let f = &input.fields;
            let field_changes = changes(&row, &old_caps, f)?;
            if field_changes.is_empty() {
                return Err(CatalogError::Unchanged);
            }
            let written = repo::update_partner_data(
                conn,
                &PartnerUpdate {
                    id: partner_id,
                    updated_by: me,
                    legal_name: &f.legal_name,
                    display_name: &f.display_name,
                    partner_type: f.partner_type.as_str(),
                    address_line: &f.address_line,
                    province_name: &f.province_name,
                    city_name: &f.city_name,
                    postal_code: f.postal_code.as_deref(),
                    time_zone: f.time_zone,
                    system_source: f.system_source.as_str(),
                    now,
                },
            )
            .await?;
            if written != 1 {
                // Baris terkunci dan berstatus Menunggu verifikasi di atas; selain itu invarian rusak.
                return Err(CatalogError::Internal("partner_update_rows"));
            }
            for old in &old_caps {
                if !f.capabilities.contains(&old.as_str()) {
                    repo::soft_delete_capability(conn, partner_id, old, me, now).await?;
                }
            }
            for new in &f.capabilities {
                if !old_caps.iter().any(|c| c == new) {
                    repo::insert_capability(conn, partner_id, new, me).await?;
                }
            }
            let ev = event(
                EventCode::E10,
                "partner_updated",
                &tx_actor,
                &PARTNER_POLICY,
                partner_id,
                partner_id,
                field_changes,
                &ctx,
            )?;
            Ok(((), vec![ev]))
        })
    })
    .await;
    match audited(result) {
        Ok(()) => {
            tracing::info!(partner_id = %partner_id, "partner_registration_updated");
            Ok(true)
        }
        Err(CatalogError::Unchanged) => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::super::onboarding::{PartnerType, SystemSource};
    use super::*;

    fn row() -> EditableRow {
        EditableRow {
            legal_name: "PT Klinik Sintetis".into(),
            display_name: "Klinik Sintetis".into(),
            partner_type: "clinic".into(),
            address_line: "Jl. Contoh No. 1".into(),
            province_name: "DKI Jakarta".into(),
            city_name: "Jakarta Selatan".into(),
            postal_code: Some("12345".into()),
            time_zone: "Asia/Jakarta".into(),
            system_source: "own_system".into(),
            lifecycle_status: "pending_verification".into(),
        }
    }

    fn raw<'a>() -> RawPartnerFields<'a> {
        RawPartnerFields {
            legal_name: " PT Klinik Sintetis ",
            display_name: "Klinik Sintetis",
            partner_type: PartnerType::Clinic,
            also_outlet: false,
            address_line: "Jl. Contoh No. 1",
            province_name: "DKI Jakarta",
            city_name: "Jakarta Selatan",
            postal_code: Some("12345"),
            time_zone: "Asia/Jakarta",
            system_source: SystemSource::OwnSystem,
        }
    }

    const V: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn names(c: &[FieldChange]) -> Vec<String> {
        c.iter()
            .map(|f| format!("{f:?}"))
            .map(|d| d.split('"').nth(1).unwrap_or_default().to_string())
            .collect()
    }

    // trace: TD-656 (token versi berubah oleh setiap data yang dapat diubah, status, dan kemampuan; urutan kemampuan
    // tidak berpengaruh; nilai kosong berbeda dari string kosong)
    #[test]
    fn data_version_changes_with_every_editable_value() {
        let r = row();
        let caps = vec!["clinic".to_string(), "outlet".to_string()];
        let base = data_version(&snapshot(&r, &caps));
        assert_eq!(base.len(), 64);
        let swapped = vec!["outlet".to_string(), "clinic".to_string()];
        assert_eq!(base, data_version(&snapshot(&r, &swapped)));
        let one = vec!["clinic".to_string()];
        assert_ne!(base, data_version(&snapshot(&r, &one)));
        let mut variants: Vec<EditableRow> = Vec::new();
        for i in 0..10 {
            let mut x = row();
            match i {
                0 => x.legal_name.push('x'),
                1 => x.display_name.push('x'),
                2 => x.partner_type = "lab".into(),
                3 => x.address_line.push('x'),
                4 => x.province_name.push('x'),
                5 => x.city_name.push('x'),
                6 => x.postal_code = None,
                7 => x.time_zone = "Asia/Makassar".into(),
                8 => x.system_source = "rme_minimal".into(),
                _ => x.lifecycle_status = "active".into(),
            }
            variants.push(x);
        }
        for x in &variants {
            assert_ne!(base, data_version(&snapshot(x, &caps)));
        }
        // Batas antar-nilai tidak dapat digeser: "ab"+"c" berbeda dari "a"+"bc".
        let mut a = row();
        a.legal_name = "ab".into();
        a.display_name = "c".into();
        let mut b = row();
        b.legal_name = "a".into();
        b.display_name = "bc".into();
        assert_ne!(
            data_version(&snapshot(&a, &caps)),
            data_version(&snapshot(&b, &caps))
        );
        let mut empty = row();
        empty.postal_code = Some(String::new());
        let mut none = row();
        none.postal_code = None;
        assert_ne!(
            data_version(&snapshot(&empty, &caps)),
            data_version(&snapshot(&none, &caps))
        );
    }

    // trace: TD-656 negatif (aturan validasi sama dengan pendaftaran; versi wajib berbentuk token)
    #[test]
    fn edit_input_validates_fields_and_version() {
        let ok = edit_input(&raw(), V).unwrap();
        assert_eq!(ok.fields.legal_name, "PT Klinik Sintetis");
        assert_eq!(ok.fields.capabilities, ["clinic"]);
        let mut bad = raw();
        bad.legal_name = " ";
        bad.time_zone = "Asia/Singapore";
        bad.partner_type = PartnerType::Lab;
        bad.also_outlet = true;
        let Err(CatalogError::Validation(e)) = edit_input(&bad, "bukan-token") else {
            panic!("harus galat validasi");
        };
        let got: Vec<(String, String)> = e.into_iter().map(|f| (f.field, f.code)).collect();
        for (f, c) in [
            ("legal_name", "required"),
            ("time_zone", "invalid_value"),
            ("also_outlet", "invalid_value"),
            ("data_version", "invalid_format"),
        ] {
            assert!(
                got.contains(&(f.to_string(), c.to_string())),
                "{f} {c}: {got:?}"
            );
        }
        assert!(edit_input(&raw(), &V.to_uppercase()).is_err());
        assert!(edit_input(&raw(), &V[1..]).is_err());
    }

    // trace: TD-656 (E-10 hanya field yang berubah; teks bebas hanya nama field; kode dan kemampuan dengan nilai)
    #[test]
    fn changes_lists_only_changed_fields() {
        let r = row();
        let caps = vec!["clinic".to_string()];
        let same = edit_input(&raw(), V).unwrap();
        assert!(changes(&r, &caps, &same.fields).unwrap().is_empty());

        let mut x = raw();
        x.display_name = "Klinik Sintetis Baru";
        x.postal_code = None;
        x.partner_type = PartnerType::Lab;
        x.system_source = SystemSource::RmeMinimal;
        let e = edit_input(&x, V).unwrap();
        let c = changes(&r, &caps, &e.fields).unwrap();
        assert_eq!(
            names(&c),
            [
                "display_name",
                "postal_code",
                "partner_type",
                "system_source",
                "serves_clinic",
                "serves_lab"
            ]
        );
        let dbg = format!("{c:?}");
        assert!(
            !dbg.contains("Klinik Sintetis Baru"),
            "teks bebas tidak boleh masuk event: {dbg}"
        );

        let mut outlet = raw();
        outlet.also_outlet = true;
        let e = edit_input(&outlet, V).unwrap();
        assert_eq!(
            names(&changes(&r, &caps, &e.fields).unwrap()),
            ["serves_outlet"]
        );
    }

    #[test]
    fn audit_codes_are_valid() {
        assert!(audit::Code::new("partner_updated").is_ok());
    }
}
