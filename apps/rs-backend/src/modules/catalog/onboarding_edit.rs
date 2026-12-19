//! Ubah data rekanan oleh Verifikator (TD-656 melengkapi US-205 AC1; TD-761: KEPUTUSAN-1823, KEPUTUSAN-1824; TD-764:
//! KEPUTUSAN-1832).
//!
//! - **Cakupan per status** ([`editable_fields`]):
//!   - Menunggu verifikasi: semua data yang diisi saat mendaftarkan (nama badan dan nama tampil, jenis dan "sekaligus
//!     outlet", alamat, zona waktu, sumber sistem), aturan validasi sama ([`super::onboarding::partner_fields`])
//!     (KEPUTUSAN-1821). Rekanan yang dikembalikan ke verifikasi setelah Aktif: semua kecuali sumber sistem.
//!   - Aktif: nama tampil, alamat (alamat, provinsi, kota, kode pos), dan zona waktu (KEPUTUSAN-1823), ditambah nama
//!     badan usaha dan jenis rekanan termasuk "sekaligus outlet" (KEPUTUSAN-1832). Sumber sistem terkunci: berbeda dari
//!     data tersimpan ditolak `422` `1001` (`not_allowed`) tanpa efek. Perubahan yang tidak menyentuh nama badan atau
//!     jenis ditulis lewat `UPDATE` yang tidak menyebut kolom terkunci sama sekali, dan kemampuan tidak disentuh.
//!   - Nonaktif dan Ditolak: terkunci `409` `3005`; terhapus atau tidak ada `404`.
//! - **Kembali ke verifikasi** (KEPUTUSAN-1832, [`reverification_fields`]): nama badan usaha atau jenis rekanan Aktif
//!   (termasuk "sekaligus outlet") yang berubah mengembalikan rekanan ke Menunggu verifikasi di transaksi yang sama
//!   (`active -> pending_verification`, `reverification_requested_at` diisi), dengan E-10 `partner_updated` lalu
//!   `partner_returned_to_verification` (`lifecycle_status` lama-baru). Permintaan wajib membawa
//!   `confirm_reverification = true`; tanpa itu `422` `1001` `confirm_reverification` `required` tanpa efek. Rekanan
//!   lalu mengikuti alur verifikasi biasa (pemeriksaan dokumen, keputusan verifikasi). Selama Menunggu verifikasi
//!   rekanan tidak tampil di katalog pasien dan korporat, direktori klinik, dan pemesanan baru (semua menyaring
//!   `lifecycle_status = 'active'`); pesanan, jadwal, slot, layanan dan harga, perjanjian korporat, rekening, dan status
//!   integrasi tidak diubah, dan Partner Integration API tetap menerima rekanan Menunggu verifikasi
//!   (`partner_slot::partner_accepts_integration`) sehingga pesanan berjalan tetap diproses; bila akhirnya Ditolak,
//!   integrasi tetap terbuka untuk pesanan yang sudah ada (KEPUTUSAN-1838).
//! - **Dokumen izin** (KEPUTUSAN-1824, KEPUTUSAN-1832): bila nama badan usaha atau jenis rekanan diubah (Menunggu
//!   verifikasi, atau Aktif yang karenanya kembali ke verifikasi), setiap dokumen yang sudah Disetujui kembali ke Menunggu pemeriksaan di transaksi yang sama, dengan E-10
//!   `partner_license_document_review_revoked` per dokumen (`review_status` approved -> pending). Dokumen Ditolak tidak
//!   berubah. Dokumen izin tidak diubah di luar itu (diperiksa per dokumen, US-205 AC2); rekening dimasukkan Keuangan
//!   (US-1923).
//! - **Zona waktu rekanan Aktif**: jadwal yang sudah tersimpan tidak ditulis ulang. Kunjungan pasien (`appointment`),
//!   jadwal dan perubahan jadwal pesanan korporat menyimpan instan (`timestamptz`) beserta salinan zona waktu saat
//!   dijadwalkan (AB-40), dan pesan ke sistem rekanan membawa zona dari salinan itu. Zona baru berlaku untuk jadwal yang
//!   dibuat sesudahnya; slot dari sistem rekanan (`partner_slot`, instan) memakai zona baru pada sinkron berikutnya.
//! - **Versi**: detail membawa `data_version` (SHA-256 atas data yang dapat diubah, status, dan kemampuan). Permintaan
//!   yang membawa versi berbeda dari data tersimpan ditolak `409` `3504` tanpa efek, sehingga perubahan Verifikator
//!   lain sejak detail dibuka tidak tertimpa diam-diam. Pemeriksaan dokumen dan keputusan verifikasi memakai token yang
//!   sama (TD-760, [`lock_current`]).
//! - **Transaksi**: kunci baris rekanan `FOR UPDATE` lebih dulu (urutan kunci sama dengan keputusan verifikasi dan
//!   hapus lunak: rekanan lalu dokumen), periksa status dan versi, tulis data, ganti kemampuan bila jenis berubah
//!   (kemampuan lama dihapus lunak, ADR-003), lalu E-10 `partner_updated` di transaksi yang sama (`in_audited_tx`).
//!   Permintaan tanpa perubahan tidak menulis apa pun dan tidak mencatat event.
//!
//! Event audit tanpa teks bebas: nama, alamat, dan kode pos hanya nama field (ADR-009 butir 7).

use super::error::CatalogError;
use super::onboarding::{
    DETAIL_ROUTE, LICENSE_DOCUMENT_POLICY, PARTNER_POLICY, PartnerFields, PartnerType,
    RawPartnerFields, actor, audited, code_value, context, event, gate, partner_fields,
};
use super::onboarding_repo::{self as repo, ActivePartnerUpdate, EditableRow, PartnerUpdate};
use audit::{EventCode, FieldChange, Value, in_audited_tx};
use authz::Principal;
use envelope::FieldError;
use foundation::{Clock, Uuid};
use sqlx::{PgConnection, PgPool};

/// Data yang dapat diubah selama Menunggu verifikasi (KEPUTUSAN-1821). `partner_type` mencakup "sekaligus outlet".
pub(super) const PENDING_FIELDS: &[&str] = &[
    "legal_name",
    "display_name",
    "partner_type",
    "address_line",
    "province_name",
    "city_name",
    "postal_code",
    "time_zone",
    "system_source",
];

/// Data rekanan Aktif yang dapat diubah: nama tampil, alamat, dan zona waktu (KEPUTUSAN-1823), nama badan usaha dan
/// jenis (KEPUTUSAN-1832, kembali ke verifikasi). Juga cakupan rekanan yang dikembalikan ke verifikasi setelah Aktif:
/// sumber sistem tetap terkunci karena integrasi dan pesanannya sudah berjalan.
pub(super) const ACTIVE_FIELDS: &[&str] = &[
    "legal_name",
    "display_name",
    "partner_type",
    "address_line",
    "province_name",
    "city_name",
    "postal_code",
    "time_zone",
];

/// Data rekanan Aktif yang perubahannya mengembalikan rekanan ke Menunggu verifikasi (KEPUTUSAN-1832).
/// `partner_type` mencakup "sekaligus outlet".
pub(super) const REVERIFICATION_FIELDS: &[&str] = &["legal_name", "partner_type"];

/// Data yang dapat diubah Verifikator menurut status rekanan dan apakah rekanan pernah dikembalikan ke verifikasi
/// setelah Aktif (`reverified`); kosong = terkunci (`3005`).
pub(super) fn editable_fields(lifecycle_status: &str, reverified: bool) -> &'static [&'static str] {
    match lifecycle_status {
        "pending_verification" if reverified => ACTIVE_FIELDS,
        "pending_verification" => PENDING_FIELDS,
        "active" => ACTIVE_FIELDS,
        _ => &[],
    }
}

/// Data yang, bila diubah, mengembalikan rekanan ke Menunggu verifikasi: hanya untuk rekanan Aktif.
pub(super) fn reverification_fields(lifecycle_status: &str) -> &'static [&'static str] {
    if lifecycle_status == "active" {
        REVERIFICATION_FIELDS
    } else {
        &[]
    }
}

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

/// Token versi dari permintaan: wajib 64 karakter heksadesimal huruf kecil (bentuk token dari detail). Galat
/// `data_version` `invalid_format` ditambahkan ke `e`.
pub(super) fn version_token(e: &mut Vec<FieldError>, raw: &str) -> Option<String> {
    let v = raw.trim();
    if v.len() == 64 && v.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
        Some(v.to_string())
    } else {
        e.push(FieldError::new(
            "data_version",
            "invalid_format",
            "Versi data tidak valid. Muat ulang detail rekanan",
        ));
        None
    }
}

/// Permintaan ubah data yang sudah divalidasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PartnerEdit {
    pub(super) fields: PartnerFields,
    pub(super) data_version: String,
    /// Verifikator sudah mengonfirmasi bahwa rekanan Aktif kembali ke Menunggu verifikasi (KEPUTUSAN-1832).
    pub(super) confirm_reverification: bool,
}

/// Validasi ubah data (`1001` per field): aturan data rekanan sama dengan pendaftaran, ditambah token versi.
pub(super) fn edit_input(
    raw: &RawPartnerFields<'_>,
    data_version: &str,
    confirm_reverification: bool,
) -> Result<PartnerEdit, CatalogError> {
    let mut e = Vec::new();
    let fields = partner_fields(&mut e, raw);
    let version = version_token(&mut e, data_version);
    match (fields, version) {
        (Some(fields), Some(data_version)) if e.is_empty() => Ok(PartnerEdit {
            fields,
            data_version,
            confirm_reverification,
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

/// Data rekanan terkunci `FOR UPDATE` beserta kemampuan dan token versinya.
pub(super) struct Current {
    pub(super) row: EditableRow,
    pub(super) capabilities: Vec<String>,
    pub(super) version: String,
}

/// Mengunci baris rekanan yang belum terhapus (`404` bila tidak ada) lalu menghitung token versinya. Dipakai ubah data,
/// pemeriksaan dokumen, dan keputusan verifikasi (TD-760), selalu sebagai kunci pertama di transaksinya.
pub(super) async fn lock_current(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Current, CatalogError> {
    let row = repo::lock_partner_for_edit(conn, partner_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let capabilities = repo::capabilities(conn, partner_id).await?;
    let version = data_version(&snapshot(&row, &capabilities));
    Ok(Current {
        row,
        capabilities,
        version,
    })
}

/// "Sekaligus outlet" (AB-65): hanya klinik yang memiliki kemampuan `outlet` selain jenisnya.
fn also_outlet(partner_type: &str, capabilities: &[&str]) -> bool {
    partner_type == PartnerType::Clinic.as_str() && capabilities.contains(&"outlet")
}

/// Jenis rekanan berubah: kode jenis, atau pilihan "sekaligus outlet" klinik. "Sekaligus outlet" dibandingkan sebagai
/// pilihan klinik, bukan daftar kemampuan, sehingga rekanan lama tanpa baris kemampuan tidak dianggap berubah.
fn type_changed(row: &EditableRow, old_caps: &[String], new: &PartnerFields) -> bool {
    let old: Vec<&str> = old_caps.iter().map(String::as_str).collect();
    row.partner_type != new.partner_type.as_str()
        || also_outlet(&row.partner_type, &old)
            != also_outlet(new.partner_type.as_str(), &new.capabilities)
}

/// Field di luar `allowed` (KEPUTUSAN-1823, KEPUTUSAN-1832) yang isiannya berbeda dari data tersimpan: `1001`
/// `not_allowed` per field ("sekaligus outlet" sebagai `also_outlet` bila kode jenis sama).
fn locked_fields(
    row: &EditableRow,
    old_caps: &[String],
    new: &PartnerFields,
    allowed: &[&str],
) -> Vec<FieldError> {
    let mut e = Vec::new();
    let mut lock = |name: &str, label: &str| {
        e.push(FieldError::new(
            name,
            "not_allowed",
            format!("{label} tidak dapat diubah setelah rekanan pernah Aktif"),
        ));
    };
    if !allowed.contains(&"legal_name") && row.legal_name != new.legal_name {
        lock("legal_name", "Nama badan usaha");
    }
    if !allowed.contains(&"partner_type") && type_changed(row, old_caps, new) {
        if row.partner_type == new.partner_type.as_str() {
            lock("also_outlet", "Pilihan sekaligus outlet");
        } else {
            lock("partner_type", "Jenis rekanan");
        }
    }
    if !allowed.contains(&"system_source") && row.system_source != new.system_source.as_str() {
        lock("system_source", "Sumber sistem");
    }
    e
}

/// Daftar perubahan untuk E-10, hanya untuk field di `allowed`: teks bebas hanya nama field, kode dan kemampuan
/// (`serves_*`, hanya bila kemampuan ditulis ulang: `replace_capabilities`) dengan nilai lama dan baru.
fn changes(
    row: &EditableRow,
    old_caps: &[String],
    new: &PartnerFields,
    allowed: &[&str],
    replace_capabilities: bool,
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
        if allowed.contains(&name) && old != new {
            out.push(FieldChange::changed(name));
        }
    }
    if allowed.contains(&"postal_code") && row.postal_code.as_deref() != new.postal_code.as_deref()
    {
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
        if allowed.contains(&name) && old != new {
            out.push(FieldChange::new(
                name,
                Some(code_value(old)?),
                Some(code_value(new)?),
            ));
        }
    }
    if replace_capabilities {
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
    }
    Ok(out)
}

/// Hasil ubah data yang menulis sesuatu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Edited {
    /// Dokumen izin yang kembali ke Menunggu pemeriksaan (KEPUTUSAN-1824).
    pub(super) revoked_documents: usize,
    /// Rekanan Aktif kembali ke Menunggu verifikasi (KEPUTUSAN-1832).
    pub(super) returned_to_verification: bool,
}

/// Galat permintaan yang mengubah nama badan atau jenis rekanan Aktif tanpa konfirmasi kembali ke verifikasi.
fn confirmation_required() -> CatalogError {
    CatalogError::Validation(vec![FieldError::new(
        "confirm_reverification",
        "required",
        "Konfirmasi bahwa rekanan kembali ke Menunggu verifikasi karena nama badan usaha atau jenis rekanan diubah",
    )])
}

/// Mengubah data rekanan Menunggu verifikasi atau Aktif sesuai [`editable_fields`]. `Ok(Some(_))` bila ada yang berubah
/// (E-10 `partner_updated`; dokumen izin yang kembali ke Menunggu pemeriksaan, KEPUTUSAN-1824; rekanan Aktif yang
/// kembali ke Menunggu verifikasi, KEPUTUSAN-1832), `Ok(None)` bila isian sama dengan data tersimpan (tanpa tulis,
/// tanpa event).
pub(super) async fn update(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    input: PartnerEdit,
) -> Result<Option<Edited>, CatalogError> {
    gate(principal, DETAIL_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let now = clock.now();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let Current {
                row,
                capabilities: old_caps,
                version,
            } = lock_current(conn, partner_id).await?;
            let allowed = editable_fields(&row.lifecycle_status, row.reverified);
            if allowed.is_empty() {
                return Err(CatalogError::Conflict);
            }
            if version != input.data_version {
                return Err(CatalogError::PartnerDataChanged);
            }
            let active = row.lifecycle_status == "active";
            let f = &input.fields;
            let locked = locked_fields(&row, &old_caps, f, allowed);
            if !locked.is_empty() {
                return Err(CatalogError::Validation(locked));
            }
            let reverify =
                active && (row.legal_name != f.legal_name || type_changed(&row, &old_caps, f));
            let replace_capabilities = !active || reverify;
            let field_changes = changes(&row, &old_caps, f, allowed, replace_capabilities)?;
            if field_changes.is_empty() {
                return Err(CatalogError::Unchanged);
            }
            if reverify && !input.confirm_reverification {
                return Err(confirmation_required());
            }
            // Dokumen izin dicocokkan ulang bila nama badan usaha atau kode jenis berubah (KEPUTUSAN-1824); untuk
            // rekanan Aktif keduanya hanya dapat berubah bersama kembali ke verifikasi.
            let identity_changed =
                row.legal_name != f.legal_name || row.partner_type != f.partner_type.as_str();
            let full = PartnerUpdate {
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
                // Sumber sistem di luar `allowed` sudah dipastikan sama dengan data tersimpan (`locked_fields`).
                system_source: f.system_source.as_str(),
                now,
            };
            let written = if reverify {
                repo::return_to_verification(conn, &full).await?
            } else if active {
                repo::update_active_partner_data(
                    conn,
                    &ActivePartnerUpdate {
                        id: partner_id,
                        updated_by: me,
                        display_name: &f.display_name,
                        address_line: &f.address_line,
                        province_name: &f.province_name,
                        city_name: &f.city_name,
                        postal_code: f.postal_code.as_deref(),
                        time_zone: f.time_zone,
                        now,
                    },
                )
                .await?
            } else {
                repo::update_partner_data(conn, &full).await?
            };
            if written != 1 {
                // Baris terkunci dengan status yang diperiksa di atas; selain itu invarian rusak.
                return Err(CatalogError::Internal("partner_update_rows"));
            }
            if replace_capabilities {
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
            }
            let mut events = vec![event(
                EventCode::E10,
                "partner_updated",
                &tx_actor,
                &PARTNER_POLICY,
                partner_id,
                partner_id,
                field_changes,
                &ctx,
            )?];
            if reverify {
                events.push(event(
                    EventCode::E10,
                    "partner_returned_to_verification",
                    &tx_actor,
                    &PARTNER_POLICY,
                    partner_id,
                    partner_id,
                    vec![FieldChange::new(
                        "lifecycle_status",
                        Some(code_value("active")?),
                        Some(code_value("pending_verification")?),
                    )],
                    &ctx,
                )?);
            }
            let revoked = if identity_changed {
                repo::revoke_approved_documents(conn, partner_id, me, now).await?
            } else {
                Vec::new()
            };
            for doc in &revoked {
                events.push(event(
                    EventCode::E10,
                    "partner_license_document_review_revoked",
                    &tx_actor,
                    &LICENSE_DOCUMENT_POLICY,
                    *doc,
                    partner_id,
                    vec![FieldChange::new(
                        "review_status",
                        Some(code_value("approved")?),
                        Some(code_value("pending")?),
                    )],
                    &ctx,
                )?);
            }
            Ok((
                Edited {
                    revoked_documents: revoked.len(),
                    returned_to_verification: reverify,
                },
                events,
            ))
        })
    })
    .await;
    match audited(result) {
        Ok(edited) => {
            tracing::info!(
                partner_id = %partner_id,
                revoked_documents = edited.revoked_documents,
                returned_to_verification = edited.returned_to_verification,
                "partner_data_updated"
            );
            Ok(Some(edited))
        }
        Err(CatalogError::Unchanged) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::super::onboarding::SystemSource;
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
            reverified: false,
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

    fn codes(e: &[FieldError]) -> Vec<(String, String)> {
        e.iter()
            .map(|f| (f.field.clone(), f.code.clone()))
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
        let ok = edit_input(&raw(), V, false).unwrap();
        assert_eq!(ok.fields.legal_name, "PT Klinik Sintetis");
        assert_eq!(ok.fields.capabilities, ["clinic"]);
        let mut bad = raw();
        bad.legal_name = " ";
        bad.time_zone = "Asia/Singapore";
        bad.partner_type = PartnerType::Lab;
        bad.also_outlet = true;
        let Err(CatalogError::Validation(e)) = edit_input(&bad, "bukan-token", false) else {
            panic!("harus galat validasi");
        };
        let got = codes(&e);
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
        assert!(edit_input(&raw(), &V.to_uppercase(), false).is_err());
        assert!(edit_input(&raw(), &V[1..], false).is_err());
        let Err(CatalogError::Validation(e)) = edit_input(&raw(), "", false) else {
            panic!("versi kosong harus galat validasi");
        };
        assert_eq!(
            codes(&e),
            [("data_version".to_string(), "invalid_format".to_string())]
        );
    }

    // trace: TD-656 (E-10 hanya field yang berubah; teks bebas hanya nama field; kode dan kemampuan dengan nilai)
    #[test]
    fn changes_lists_only_changed_fields() {
        let r = row();
        let caps = vec!["clinic".to_string()];
        let same = edit_input(&raw(), V, false).unwrap();
        assert!(
            changes(&r, &caps, &same.fields, PENDING_FIELDS, true)
                .unwrap()
                .is_empty()
        );

        let mut x = raw();
        x.display_name = "Klinik Sintetis Baru";
        x.postal_code = None;
        x.partner_type = PartnerType::Lab;
        x.system_source = SystemSource::RmeMinimal;
        let e = edit_input(&x, V, false).unwrap();
        let c = changes(&r, &caps, &e.fields, PENDING_FIELDS, true).unwrap();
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
        let e = edit_input(&outlet, V, false).unwrap();
        assert_eq!(
            names(&changes(&r, &caps, &e.fields, PENDING_FIELDS, true).unwrap()),
            ["serves_outlet"]
        );
        // Kemampuan tidak ditulis ulang (rekanan Aktif tanpa kembali ke verifikasi): `serves_*` tidak dicatat.
        assert_eq!(
            names(&changes(&r, &caps, &e.fields, ACTIVE_FIELDS, false).unwrap()),
            Vec::<String>::new()
        );
    }

    // trace: TD-761 / KEPUTUSAN-1823, TD-764 / KEPUTUSAN-1832 (rekanan Aktif: nama tampil, alamat, zona waktu, nama badan,
    // jenis; sumber sistem terkunci; rekanan yang dikembalikan ke verifikasi tetap tanpa sumber sistem; Nonaktif dan
    // Ditolak terkunci)
    #[test]
    fn editable_fields_follow_lifecycle_status() {
        assert_eq!(editable_fields("pending_verification", false).len(), 9);
        let without_source = [
            "legal_name",
            "display_name",
            "partner_type",
            "address_line",
            "province_name",
            "city_name",
            "postal_code",
            "time_zone",
        ];
        assert_eq!(editable_fields("active", false), without_source);
        assert_eq!(editable_fields("active", true), without_source);
        assert_eq!(
            editable_fields("pending_verification", true),
            without_source
        );
        for s in ["inactive", "rejected", "", "lain"] {
            assert!(editable_fields(s, false).is_empty(), "{s}");
            assert!(editable_fields(s, true).is_empty(), "{s}");
            assert!(reverification_fields(s).is_empty(), "{s}");
        }
        assert_eq!(
            reverification_fields("active"),
            ["legal_name", "partner_type"]
        );
        assert!(reverification_fields("pending_verification").is_empty());
        for f in ACTIVE_FIELDS.iter().chain(REVERIFICATION_FIELDS) {
            assert!(PENDING_FIELDS.contains(f), "{f}");
            assert!(ACTIVE_FIELDS.contains(f), "{f}");
        }
    }

    // trace: TD-764 / KEPUTUSAN-1832 (jenis berubah = kode jenis atau pilihan sekaligus outlet; rekanan lama tanpa baris
    // kemampuan tidak dianggap berubah)
    #[test]
    fn type_change_includes_also_outlet() {
        let r = row();
        let caps = vec!["clinic".to_string()];
        let e = edit_input(&raw(), V, false).unwrap();
        assert!(!type_changed(&r, &caps, &e.fields));
        let mut lab = raw();
        lab.partner_type = PartnerType::Lab;
        let e = edit_input(&lab, V, false).unwrap();
        assert!(type_changed(&r, &caps, &e.fields));
        let mut outlet = raw();
        outlet.also_outlet = true;
        let e = edit_input(&outlet, V, false).unwrap();
        assert!(type_changed(&r, &caps, &e.fields));
        let both = vec!["clinic".to_string(), "outlet".to_string()];
        assert!(!type_changed(&r, &both, &e.fields));
        let mut old_lab = row();
        old_lab.partner_type = "lab".into();
        let e = edit_input(&lab, V, false).unwrap();
        assert!(!type_changed(&old_lab, &[], &e.fields));
    }

    // trace: TD-761 / KEPUTUSAN-1823, TD-764 / KEPUTUSAN-1832 negatif (field di luar cakupan per field `not_allowed`:
    // sumber sistem rekanan Aktif dan rekanan yang dikembalikan ke verifikasi; nama badan dan jenis bila di luar cakupan;
    // field yang boleh diubah tidak dianggap terkunci; rekanan lama tanpa baris kemampuan)
    #[test]
    fn locked_fields_outside_allowed_scope() {
        let caps = vec!["clinic".to_string()];
        let mut allowed = raw();
        allowed.legal_name = "PT Nama Badan Baru";
        allowed.display_name = "Nama Tampil Baru";
        allowed.partner_type = PartnerType::Lab;
        allowed.address_line = "Jl. Baru No. 2";
        allowed.province_name = "Sulawesi Selatan";
        allowed.city_name = "Makassar";
        allowed.postal_code = None;
        allowed.time_zone = "Asia/Makassar";
        let e = edit_input(&allowed, V, false).unwrap();
        assert!(locked_fields(&row(), &caps, &e.fields, ACTIVE_FIELDS).is_empty());
        assert!(locked_fields(&row(), &caps, &e.fields, PENDING_FIELDS).is_empty());

        let mut source = raw();
        source.system_source = SystemSource::RmeMinimal;
        let e = edit_input(&source, V, false).unwrap();
        assert_eq!(
            codes(&locked_fields(&row(), &caps, &e.fields, ACTIVE_FIELDS)),
            [("system_source".to_string(), "not_allowed".to_string())]
        );
        assert!(locked_fields(&row(), &caps, &e.fields, PENDING_FIELDS).is_empty());

        // Cakupan tanpa nama badan dan jenis: ketiganya terkunci per field.
        let narrow: &[&str] = &["display_name", "address_line", "time_zone"];
        let mut locked = raw();
        locked.legal_name = "PT Nama Lain";
        locked.system_source = SystemSource::RmeMinimal;
        locked.also_outlet = true;
        let e = edit_input(&locked, V, false).unwrap();
        assert_eq!(
            codes(&locked_fields(&row(), &caps, &e.fields, narrow)),
            [
                ("legal_name".to_string(), "not_allowed".to_string()),
                ("also_outlet".to_string(), "not_allowed".to_string()),
                ("system_source".to_string(), "not_allowed".to_string()),
            ]
        );
        let mut lab = raw();
        lab.partner_type = PartnerType::Lab;
        let e = edit_input(&lab, V, false).unwrap();
        assert_eq!(
            codes(&locked_fields(&row(), &caps, &e.fields, narrow)),
            [("partner_type".to_string(), "not_allowed".to_string())]
        );
        // Rekanan lab lama tanpa baris kemampuan: isian yang sama tidak terkunci.
        let mut old_lab = row();
        old_lab.partner_type = "lab".into();
        old_lab.lifecycle_status = "active".into();
        assert!(locked_fields(&old_lab, &[], &e.fields, narrow).is_empty());
    }

    #[test]
    fn audit_codes_are_valid() {
        for c in [
            "partner_updated",
            "partner_license_document_review_revoked",
            "partner_returned_to_verification",
            "approved",
            "pending",
            "active",
            "pending_verification",
        ] {
            assert!(audit::Code::new(c).is_ok(), "{c}");
        }
    }
}
