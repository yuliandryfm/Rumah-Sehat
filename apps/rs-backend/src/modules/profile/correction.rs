//! Perbaikan data diri penerima layanan oleh Petugas PDP atas permintaan perbaikan hak subjek data (US-1603 AC5). Modul
//! `privacy` memanggil fungsi di sini lewat `profile::api` di transaksinya sendiri (coding-standards §1.3, KEPUTUSAN-114),
//! sesudah memastikan permintaan perbaikan sedang Diproses; modul ini memiliki tabel `care_recipient` dan permintaan
//! verifikasi identitas.
//!
//! - Yang dapat diperbaiki: nama lengkap, tanggal lahir, dan jenis kelamin penerima layanan subjek permintaan, baik
//!   pemilik akun maupun anggota keluarga, dengan aturan validasi yang sama seperti saat pasien mengubahnya sendiri
//!   (US-105 AC1a/AC1b untuk pemilik akun, US-108/US-109 untuk anggota keluarga, termasuk penolakan tanggal lahir yang
//!   memindahkan kelompok usia anggota keluarga, `3217`).
//! - Nama atau tanggal lahir yang berubah saat identitas "Disetujui" membuat permintaan verifikasi baru berpemicu
//!   `profile_changed` atas dokumen dan NIK yang sama, jadi status kembali "Menunggu verifikasi" (US-105 AC3, US-1603
//!   AC5). Pelakunya Petugas PDP (`rs_admin`), bukan pasien (`VerificationActor::PrivacyOfficer`).
//! - Audit: E-10 `profile_corrected` (nama field saja, tanpa nilai data pribadi; `PROFILE_POLICY`) dan E-10
//!   `identity_reverification_requested` bila verifikasi ulang dibuka. E-13 atas permintaan hak subjek ditulis modul
//!   `privacy`.
//! - Isian tanpa perubahan tidak menulis apa pun dan tidak menghasilkan event.

use super::correction_repo::{self, SubjectRow};
use super::domain::{
    IdentityStatus, TriggerType, VerificationActor, VerificationRules, VerificationStatus,
};
use super::error::ProfileError;
use super::family_repo::{self, FamilyUpdate};
use super::family_rules::{age_group, parse_family_birth_date};
use super::profile_rules::{
    Errors, normalize_name, parse_birth_date, parse_sex, requires_reverification,
};
use super::profile_service::PROFILE_POLICY;
use super::repo::{self, EventDetails, IvrStatusStore, RecipientNik};
use super::service::{RequestEvent, actor, request_event, status_change, transition_error};
use audit::{AuditContext, AuditEvent, Code, EventCode, FieldChange, ObjectRef, Outcome, Subject};
use authz::Principal;
use foundation::{Uuid, new_id};
use sqlx::PgConnection;
use std::fmt;
use time::Date;

/// Data diri subjek permintaan perbaikan untuk Petugas PDP. `Debug` manual: nama dan tanggal lahir tidak tercetak.
#[derive(Clone)]
pub struct CorrectionSubject {
    /// Penerima layanan subjek data.
    pub care_recipient_id: Uuid,
    /// Pemilik akun (`true`) atau anggota keluarga (`false`).
    pub is_account_owner: bool,
    /// Nama lengkap.
    pub full_name: String,
    /// Tanggal lahir.
    pub birth_date: Date,
    /// `male` atau `female`.
    pub sex: String,
    /// Status identitas tampilan: `not_uploaded`, `pending`, `approved`, `rejected`.
    pub identity_status: &'static str,
}

impl fmt::Debug for CorrectionSubject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorrectionSubject")
            .field("care_recipient_id", &self.care_recipient_id)
            .field("is_account_owner", &self.is_account_owner)
            .field("identity_status", &self.identity_status)
            .finish_non_exhaustive()
    }
}

/// Isian perbaikan apa adanya dari Petugas PDP (penggantian penuh ketiga field). `Debug` manual.
#[derive(Clone, Copy)]
pub struct CorrectionInput<'a> {
    /// Nama lengkap.
    pub full_name: &'a str,
    /// Tanggal lahir `YYYY-MM-DD`.
    pub birth_date: &'a str,
    /// `male` atau `female`.
    pub sex: &'a str,
}

impl fmt::Debug for CorrectionInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorrectionInput").finish_non_exhaustive()
    }
}

/// Pelaku perbaikan dan konteks audit-nya (Petugas PDP yang terautentikasi, IP klien sudah dipastikan pemanggil).
#[derive(Clone, Copy)]
pub struct CorrectionActor<'a> {
    /// Petugas PDP.
    pub principal: &'a Principal,
    /// Konteks audit (ID korelasi, sumber Backoffice, IP).
    pub context: &'a AuditContext,
    /// Tanggal hari ini menurut WIB (acuan usia).
    pub today_wib: Date,
}

/// Hasil perbaikan.
#[derive(Debug, Clone)]
pub struct CorrectionOutcome {
    /// Nama field yang berubah (`full_name`, `birth_date`, `sex`); kosong = tanpa perubahan, tanpa tulisan dan event.
    pub changed_fields: Vec<&'static str>,
    /// `true` bila permintaan verifikasi ulang dibuat (status identitas kembali "Menunggu verifikasi").
    pub reverification_requested: bool,
    /// Data diri sesudah perbaikan.
    pub subject: CorrectionSubject,
    /// Event E-10 untuk ditulis pemanggil di transaksi yang sama (kosong bila tanpa perubahan).
    pub events: Vec<AuditEvent>,
}

fn identity_status(code: Option<&str>) -> Result<IdentityStatus, ProfileError> {
    let status = code
        .map(|c| VerificationStatus::parse(c).ok_or(ProfileError::Internal("corrupt_row")))
        .transpose()?;
    IdentityStatus::from_effective(status)
        .ok_or(ProfileError::Internal("cancelled_effective_request"))
}

fn subject_view(
    care_recipient_id: Uuid,
    row: SubjectRow,
) -> Result<CorrectionSubject, ProfileError> {
    let status = identity_status(row.identity_status.as_deref())?;
    Ok(CorrectionSubject {
        care_recipient_id,
        is_account_owner: row.is_account_owner,
        full_name: row.full_name,
        birth_date: row.birth_date,
        sex: row.sex,
        identity_status: status.as_str(),
    })
}

/// Data diri penerima layanan `care_recipient_id` milik pasien `patient_id` (US-1603 AC5). `None` bila penerima layanan
/// atau pasiennya tidak ada, terhapus, atau penerima layanan bukan milik pasien itu. Pemanggil wajib sudah mencatat E-05
/// pembukaan data ini.
pub async fn correction_subject(
    conn: &mut PgConnection,
    patient_id: Uuid,
    care_recipient_id: Uuid,
) -> Result<Option<CorrectionSubject>, ProfileError> {
    correction_repo::subject(conn, patient_id, care_recipient_id)
        .await?
        .map(|r| subject_view(care_recipient_id, r))
        .transpose()
}

/// Isian yang lolos validasi. `Debug` manual tanpa isi (data pribadi).
struct Valid {
    full_name: String,
    birth_date: Date,
    sex: &'static str,
}

impl fmt::Debug for Valid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Valid").finish_non_exhaustive()
    }
}

fn validate(
    input: &CorrectionInput<'_>,
    is_account_owner: bool,
    today: Date,
) -> Result<Valid, ProfileError> {
    let mut errors = Errors::default();
    let full_name = errors.take(normalize_name("full_name", input.full_name, "Nama lengkap"));
    let birth_date = errors.take(if is_account_owner {
        parse_birth_date(input.birth_date, today)
    } else {
        parse_family_birth_date(input.birth_date, today)
    });
    let sex = errors.take(parse_sex(input.sex));
    errors.into_result().map_err(ProfileError::Validation)?;
    match (full_name, birth_date, sex) {
        (Some(full_name), Some(birth_date), Some(sex)) => Ok(Valid {
            full_name,
            birth_date,
            sex,
        }),
        _ => Err(ProfileError::Internal("validation")),
    }
}

fn code(v: &str) -> Result<Code, ProfileError> {
    Code::new(v).map_err(|_| ProfileError::Internal("audit_action"))
}

/// US-1603 AC5: Petugas PDP memperbaiki nama, tanggal lahir, dan jenis kelamin penerima layanan `care_recipient_id` milik
/// pasien `patient_id` di transaksi pemanggil. Baris penerima layanan dikunci dulu. Penerima layanan tidak ada/terhapus =
/// [`ProfileError::NotFound`]; isian tidak sah = [`ProfileError::Validation`]; tanggal lahir anggota keluarga yang
/// memindahkan kelompok usia = [`ProfileError::FamilyAgeGroupChanged`]. Semua tanpa tulisan.
pub async fn correct_subject(
    conn: &mut PgConnection,
    patient_id: Uuid,
    care_recipient_id: Uuid,
    input: &CorrectionInput<'_>,
    by: CorrectionActor<'_>,
) -> Result<CorrectionOutcome, ProfileError> {
    let before = correction_repo::lock_subject(conn, patient_id, care_recipient_id)
        .await?
        .ok_or(ProfileError::NotFound)?;
    let status = identity_status(before.identity_status.as_deref())?;
    let valid = validate(input, before.is_account_owner, by.today_wib)?;
    let name_changed = before.full_name != valid.full_name;
    let birth_changed = before.birth_date != valid.birth_date;
    let sex_changed = before.sex != valid.sex;
    let changed_fields: Vec<&'static str> = [
        (name_changed, "full_name"),
        (birth_changed, "birth_date"),
        (sex_changed, "sex"),
    ]
    .into_iter()
    .filter_map(|(changed, name)| changed.then_some(name))
    .collect();
    if changed_fields.is_empty() {
        return Ok(CorrectionOutcome {
            changed_fields,
            reverification_requested: false,
            subject: subject_view(care_recipient_id, before)?,
            events: Vec::new(),
        });
    }
    let officer = by.principal.account_id();
    if before.is_account_owner {
        repo::update_owner_profile(
            conn,
            care_recipient_id,
            &valid.full_name,
            valid.birth_date,
            valid.sex,
            officer,
        )
        .await?;
    } else {
        if birth_changed
            && age_group(before.birth_date, by.today_wib)
                != age_group(valid.birth_date, by.today_wib)
        {
            return Err(ProfileError::FamilyAgeGroupChanged);
        }
        let relationship = before
            .relationship
            .as_deref()
            .ok_or(ProfileError::Internal("family_member_without_relationship"))?;
        family_repo::update_family_member(
            conn,
            care_recipient_id,
            &FamilyUpdate {
                relationship,
                full_name: &valid.full_name,
                birth_date: valid.birth_date,
                sex: valid.sex,
            },
            officer,
        )
        .await?;
    }
    let mut event = AuditEvent::new(
        EventCode::E10,
        code("profile_corrected")?,
        actor(by.principal)?,
        ObjectRef::with_uuid(&PROFILE_POLICY, care_recipient_id),
    )
    .subject(Subject::care_recipient(care_recipient_id))
    .outcome(Outcome::success())
    .context(by.context);
    for name in &changed_fields {
        event = event.change(FieldChange::changed(name));
    }
    let mut events = vec![event];
    let reverification_requested = requires_reverification(status, name_changed, birth_changed);
    let mut identity = status;
    if reverification_requested {
        let latest = before
            .latest_verification_request_id
            .ok_or(ProfileError::Internal("approved_without_request"))?;
        events.push(
            open_profile_reverification(
                conn,
                by.principal,
                by.context,
                care_recipient_id,
                latest,
                VerificationActor::PrivacyOfficer,
            )
            .await?,
        );
        identity = IdentityStatus::Pending;
    }
    Ok(CorrectionOutcome {
        changed_fields,
        reverification_requested,
        subject: CorrectionSubject {
            care_recipient_id,
            is_account_owner: before.is_account_owner,
            full_name: valid.full_name,
            birth_date: valid.birth_date,
            sex: valid.sex.to_owned(),
            identity_status: identity.as_str(),
        },
        events,
    })
}

/// US-105 AC3, US-109 AC1, US-1603 AC5: permintaan verifikasi baru berpemicu `profile_changed` atas dokumen dan NIK
/// permintaan efektif `latest`, status `pending`, oleh pasien atau Petugas PDP. Tidak dapat dibatalkan pasien
/// (`VerificationRules`). Mengembalikan event E-10 `identity_reverification_requested`.
pub(super) async fn open_profile_reverification(
    conn: &mut PgConnection,
    principal: &Principal,
    context: &AuditContext,
    care_recipient_id: Uuid,
    latest: Uuid,
    by: VerificationActor,
) -> Result<AuditEvent, ProfileError> {
    let actor_type = match by {
        VerificationActor::Patient => "patient",
        VerificationActor::PrivacyOfficer => "rs_admin",
        VerificationActor::Verifier => return Err(ProfileError::Internal("reverification_actor")),
    };
    let account_id = principal.account_id();
    let doc = repo::effective_document(conn, latest)
        .await?
        .ok_or(ProfileError::Internal("dangling_document"))?;
    let request_id = new_id();
    repo::insert_request(
        conn,
        request_id,
        account_id,
        care_recipient_id,
        doc.document_id,
        TriggerType::ProfileChanged,
    )
    .await?;
    let step = {
        let mut store = IvrStatusStore {
            conn: &mut *conn,
            request_id,
            details: EventDetails {
                event_id: new_id(),
                actor_type,
                actor_account_id: account_id,
                reason_code: None,
                note_enc: None,
                note_data_key_id: None,
                correlation_id: principal.correlation_id(),
            },
        };
        status_flow::transition(
            &mut store,
            &VerificationRules::new(by, TriggerType::ProfileChanged),
            VerificationStatus::Pending,
        )
        .await
        .map_err(transition_error)?
    };
    repo::set_effective_request(
        conn,
        care_recipient_id,
        Some(request_id),
        Some(RecipientNik {
            bidx: &doc.nik_bidx,
            key_version: doc.nik_bidx_key_version,
            last4: &doc.nik_last4,
        }),
        account_id,
    )
    .await?;
    request_event(
        principal,
        RequestEvent {
            code: EventCode::E10,
            action: "identity_reverification_requested",
            request_id,
            subject: care_recipient_id,
            changes: vec![status_change(step.from, step.to)?],
            outcome: Outcome::success(),
            context,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    const TODAY: Date = date!(2027 - 03 - 01);

    fn input<'a>(name: &'a str, birth: &'a str, sex: &'a str) -> CorrectionInput<'a> {
        CorrectionInput {
            full_name: name,
            birth_date: birth,
            sex,
        }
    }

    fn fields(e: ProfileError) -> Vec<(String, String)> {
        match e {
            ProfileError::Validation(v) => v
                .iter()
                .map(|f| (f.field.clone(), f.code.clone()))
                .collect(),
            other => panic!("bukan galat validasi: {other:?}"),
        }
    }

    // trace: US-1603 AC5 (aturan isian sama dengan perubahan oleh pasien: US-105 AC1a/AC1b pemilik, US-108 anggota keluarga)
    #[test]
    fn owner_and_family_member_follow_their_own_birth_date_rules() {
        let v = validate(
            &input("  Sari Sintetis ", "1990-05-17", "female"),
            true,
            TODAY,
        )
        .unwrap();
        assert_eq!(v.full_name, "Sari Sintetis");
        assert_eq!(v.sex, "female");
        // Pemilik akun wajib berusia minimum; anggota keluarga boleh anak.
        let e = validate(&input("Anak Sintetis", "2020-01-01", "male"), true, TODAY).unwrap_err();
        assert_eq!(
            fields(e),
            [("birth_date".to_owned(), "below_minimum_age".to_owned())]
        );
        assert!(validate(&input("Anak Sintetis", "2020-01-01", "male"), false, TODAY).is_ok());
    }

    // trace: US-1603 AC5 (negatif: semua isian salah dilaporkan sekaligus, tanpa tulisan)
    #[test]
    fn every_invalid_field_is_reported() {
        let e = validate(&input(" ", "2027-13-01", "x"), false, TODAY).unwrap_err();
        let f = fields(e);
        assert_eq!(f.len(), 3, "{f:?}");
        assert!(f.iter().any(|(n, _)| n == "full_name"));
        assert!(
            f.iter()
                .any(|(n, c)| n == "birth_date" && c == "invalid_format")
        );
        assert!(f.iter().any(|(n, _)| n == "sex"));
        let e = validate(&input("Nama", "2027-03-02", "male"), false, TODAY).unwrap_err();
        assert_eq!(
            fields(e),
            [("birth_date".to_owned(), "out_of_range".to_owned())]
        );
    }

    #[test]
    fn debug_never_prints_personal_data() {
        let s = CorrectionSubject {
            care_recipient_id: Uuid::nil(),
            is_account_owner: true,
            full_name: "Nama Rahasia".to_owned(),
            birth_date: TODAY,
            sex: "male".to_owned(),
            identity_status: "approved",
        };
        let out = format!("{s:?} {:?}", input("Nama Rahasia", "1990-01-01", "male"));
        assert!(!out.contains("Rahasia") && !out.contains("1990"), "{out}");
    }
}
