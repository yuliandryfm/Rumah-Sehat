//! Use case anggota keluarga (US-108 tambah, US-109 ubah dan hapus; AB-03, AB-04, AB-05; BR-002, BR-008, BR-104).
//! Pola sama dengan `service.rs` (reference implementation US-106): validasi dan IP klien dulu, panggilan ke pihak
//! luar (object storage, OpenBao Transit) sebelum transaksi, lalu satu `audit::in_audited_tx` untuk semua tulisan
//! beserta event-nya.
//!
//! - Tambah (US-108 AC1-AC6): satu permintaan membawa data diri, NIK, slot foto dokumen, dan persetujuan. Alur
//!   dewasa/anak ditentukan sistem dari tanggal lahir ([`family_rules::age_group`]); jenis dokumen (KTP/KK) dan jenis
//!   teks persetujuan (pernyataan dewasa / persetujuan orang tua-wali) mengikutinya. Persetujuan yang tidak dipilih
//!   = `422` tanpa efek (AC3); versi teks basi = `409` `3104`. Anggota keluarga, dokumen, permintaan verifikasi
//!   `pending`, dan bukti persetujuan (`consent_record` dengan `care_recipient_id`, BR-104) tersimpan bersama atau
//!   tidak sama sekali. NIK yang sama dengan penerima layanan aktif lain di akun (pemilik akun atau anggota keluarga)
//!   = `409` `3216` (AC4, AC5); NIK anggota keluarga boleh tercatat di akun lain (UP-40, TC-US-108-7).
//! - Ubah (US-109 AC1): nama atau tanggal lahir yang berubah saat "Disetujui" membuat permintaan `profile_changed`
//!   (status kembali "Menunggu verifikasi"), seperti US-105 AC3. NIK atau dokumen diubah lewat pengajuan identitas
//!   biasa (`identity-submissions`). Tanggal lahir yang memindahkan kelompok usia ditolak `3217` (persetujuan yang
//!   tersimpan tidak sesuai lagi).
//! - Hapus (US-109 AC3): soft delete; dokumen, permintaan verifikasi, dan bukti persetujuan tetap ada. Penambahan ulang
//!   NIK yang sama menjadi entri baru (AC4). Anggota keluarga yang masih menjadi penerima layanan pesanan terjadwal
//!   terbayar yang belum selesai ("Terkonfirmasi" atau "Check-in", dibaca lewat `ordering::api` di transaksi
//!   penghapusan sesudah baris anggota keluarga dikunci) ditolak `3219` tanpa efek (AC2).
//! - Relasi: anggota keluarga hanya dapat dibaca/diubah/dihapus akun pemiliknya; ID orang lain, ID pemilik akun, dan
//!   ID yang tidak ada dijawab `404` yang sama (KU-03); percobaan atas anggota keluarga milik akun lain dicatat E-05
//!   hasil gagal (data anak termasuk data sensitif, KEPUTUSAN-07).
//! - Audit (PRD §7): E-15 tambah/ubah/hapus anggota keluarga, E-13 per butir persetujuan, E-10 pengajuan dan
//!   verifikasi ulang identitas, E-16 soft delete. Nilai data pribadi tidak disalin ke audit trail (nama field saja).
//! - Penanda "perlu KTP" (KEPUTUSAN-2808): anak yang didaftarkan dengan Kartu Keluarga lalu genap 17 tahun (WIB, jam
//!   `Clock`) tetap berfungsi; daftar dan detail memberi `ktp_required` = `true` sampai KTP diajukan lewat
//!   `identity-submissions`. Status identitas dan gerbang pemesanan tidak berubah.
//! - Status pemrosesan (US-1601 AC2, US-1603 AC6; TD-708): akun "Persetujuan ditarik" atau "Pemrosesan dibatasi"
//!   tidak dapat menambah atau mengubah anggota keluarga (`3228`/`3229`, tanpa efek); hapus tetap boleh.

use super::api::{
    FamilyMemberInput, FamilyMemberView, FamilyRequirementsView, HistoryRecipientView,
    IdentityServices, NewFamilyMemberInput,
};
use super::correction::open_profile_reverification;
use super::domain::{
    DocumentType, IdentityStatus, TriggerType, VerificationActor, VerificationRules,
    VerificationStatus,
};
use super::error::ProfileError;
use super::family_repo::{self, FamilyRow, FamilyUpdate, NewFamilyMember};
use super::family_rules::{
    AgeGroup, FAMILY_DELETE_REASON, MAX_FAMILY_MEMBERS, age_group, ktp_required,
    parse_family_birth_date, parse_relationship,
};
use super::profile_rules::{Errors, normalize_name, parse_sex, requires_reverification};
use super::repo::{self, EventDetails, IvrStatusStore, NewIdentityDocument, RecipientNik};
use super::service::{
    RequestEvent, actor, audit_context, audited_error, client_ip, crypto_error, discard,
    lock_processing_allowed_in_tx, owned_recipient, request_event, require_processing_allowed,
    require_processing_allowed_in_tx, require_profile_confirmed, status_change, today_wib,
    transition_error,
};
use crate::modules::lab_result::api as lab;
use crate::modules::ordering::api::{self as ordering, OrderingError};
use crate::modules::platform::api::{self as files, FileContainer, UploadPurpose};
use crate::modules::privacy::api::{
    self as privacy, ConsentItem, ConsentSubject, DraftPolicy, PrivacyError, SelectionCheck,
    check_selection,
};
use audit::{
    AuditContext, AuditEvent, Code, EventCode, FieldChange, FieldRule, ObjectPolicy, ObjectRef,
    Outcome, Subject, Value, in_audited_tx,
};
use authz::{Principal, Sensitivity};
use crypto::{Container, ContainerType, EncryptionContext, Nik, insert_data_key};
use envelope::FieldError;
use foundation::{Sensitive, Uuid, new_id};
use observability::security;
use std::sync::Arc;
use time::Date;

/// Jumlah butir persetujuan maksimum per permintaan (sama dengan persetujuan pasien, US-104).
const CONSENT_ITEMS_MAX: usize = 20;

/// Objek E-15/E-16 anggota keluarga: hanya nama field yang berubah (nama, tanggal lahir, jenis kelamin, dan hubungan
/// adalah data pribadi; minimisasi, pola `PROFILE_POLICY`).
pub(super) static FAMILY_MEMBER_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "family_member",
    &[
        FieldRule::name_only("full_name"),
        FieldRule::name_only("relationship"),
        FieldRule::name_only("birth_date"),
        FieldRule::name_only("sex"),
        FieldRule::name_only("deleted_at"),
    ],
);

/// Isian data diri yang lolos validasi.
struct ValidFamilyInput {
    full_name: String,
    relationship: &'static str,
    birth_date: Date,
    sex: &'static str,
}

fn validate(
    errors: &mut Errors,
    full_name: &str,
    relationship: &str,
    birth_date: &str,
    sex: &str,
    today: Date,
) -> Option<ValidFamilyInput> {
    let full_name = errors.take(normalize_name("full_name", full_name, "Nama lengkap"));
    let relationship = errors.take(parse_relationship(relationship));
    let birth_date = errors.take(parse_family_birth_date(birth_date, today));
    let sex = errors.take(parse_sex(sex));
    Some(ValidFamilyInput {
        full_name: full_name?,
        relationship: relationship?.as_str(),
        birth_date: birth_date?,
        sex: sex?,
    })
}

fn privacy_error(e: PrivacyError) -> ProfileError {
    match e {
        PrivacyError::Unavailable | PrivacyError::RateLimited => ProfileError::Database,
        PrivacyError::Internal(what) => ProfileError::Internal(what),
    }
}

fn code(v: &str) -> Result<Code, ProfileError> {
    Code::new(v).map_err(|_| ProfileError::Internal("audit_action"))
}

fn identity_status(code: Option<&str>) -> Result<IdentityStatus, ProfileError> {
    let status = code
        .map(|c| VerificationStatus::parse(c).ok_or(ProfileError::Internal("corrupt_row")))
        .transpose()?;
    IdentityStatus::from_effective(status)
        .ok_or(ProfileError::Internal("cancelled_effective_request"))
}

fn view(row: FamilyRow, today: Date) -> Result<FamilyMemberView, ProfileError> {
    let group = age_group(row.birth_date, today);
    let submitted = row
        .submitted_document_type
        .as_deref()
        .map(|c| DocumentType::parse(c).ok_or(ProfileError::Internal("corrupt_row")))
        .transpose()?;
    Ok(FamilyMemberView {
        identity_status: identity_status(row.identity_status.as_deref())?.as_str(),
        care_recipient_id: row.id,
        relationship: row
            .relationship
            .ok_or(ProfileError::Internal("family_without_relationship"))?,
        full_name: row.full_name,
        birth_date: row.birth_date,
        sex: row.sex,
        age_group: group.as_str(),
        document_type: group.document_type().as_str(),
        ktp_required: ktp_required(group, submitted),
        nik_last4: row.nik_last4,
        created_at: row.created_at,
    })
}

/// Event E-15/E-16 atas anggota keluarga `member` (subjek data = anggota keluarga itu).
fn family_event(
    principal: &Principal,
    context: &AuditContext,
    event_code: EventCode,
    action: &str,
    member: Uuid,
    changes: Vec<FieldChange>,
) -> Result<AuditEvent, ProfileError> {
    let mut event = AuditEvent::new(
        event_code,
        code(action)?,
        actor(principal)?,
        ObjectRef::with_uuid(&FAMILY_MEMBER_POLICY, member),
    )
    .subject(Subject::care_recipient(member))
    .outcome(Outcome::success())
    .context(context);
    for c in changes {
        event = event.change(c);
    }
    Ok(event)
}

/// Relasi kepemilikan atas anggota keluarga `care_recipient_id`: milik akun pemanggil dan bukan pemilik akun
/// sendiri; selain itu `404` yang sama (KU-03). Data anak termasuk data sensitif: percobaan atas anggota keluarga
/// akun lain dicatat E-05 hasil gagal (`authz`).
async fn owned_member(
    s: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<(), ProfileError> {
    let owned = owned_recipient(
        &s.pool,
        principal,
        route,
        care_recipient_id,
        Sensitivity::Sensitive,
    )
    .await?;
    if owned.is_account_owner() {
        return Err(ProfileError::NotFound);
    }
    Ok(())
}

/// US-108 AC6: dokumen dan teks persetujuan yang diminta untuk anggota keluarga bertanggal lahir `birth_date`.
pub(super) async fn requirements(
    s: &IdentityServices,
    drafts: DraftPolicy,
    birth_date: &str,
) -> Result<FamilyRequirementsView, ProfileError> {
    let today = today_wib(s.clock.as_ref())?;
    let birth_date = parse_family_birth_date(birth_date, today)
        .map_err(|e| ProfileError::Validation(vec![e]))?;
    let group = age_group(birth_date, today);
    let consent =
        privacy::active_consent_text(&s.pool, s.clock.as_ref(), group.consent_type(), drafts)
            .await
            .map_err(privacy_error)?
            .ok_or_else(|| {
                tracing::error!("family_consent_text_missing");
                ProfileError::Database
            })?;
    Ok(FamilyRequirementsView {
        age_group: group.as_str(),
        document_type: group.document_type().as_str(),
        consent,
    })
}

/// Daftar anggota keluarga aktif akun pemanggil (US-108, US-109 AC3: yang dihapus tidak tampil).
pub(super) async fn list(
    s: &IdentityServices,
    principal: &Principal,
) -> Result<Vec<FamilyMemberView>, ProfileError> {
    let today = today_wib(s.clock.as_ref())?;
    family_repo::list_family_members(&s.pool, principal.account_id())
        .await?
        .into_iter()
        .map(|r| view(r, today))
        .collect()
}

/// TD-1641: penerima layanan akun pemanggil untuk pilihan "Tampilkan untuk" di riwayat konsultasi dan hasil lab
/// (US-310 AC3, wireframe A06 layar 5). Pemilik akun dan anggota keluarga aktif selalu ikut; anggota keluarga yang
/// sudah dihapus hanya bila punya riwayat layanan: pesanan konsultasi status apa pun atau hasil lab (sumber yang sama
/// dengan layar riwayat; keputusan orkestrator, opsi B). Daftar ringkas tanpa data klinis dan tanpa NIK, sehingga tanpa
/// event audit (KEPUTUSAN-07).
pub(super) async fn history_recipients(
    s: &IdentityServices,
    principal: &Principal,
) -> Result<Vec<HistoryRecipientView>, ProfileError> {
    let mut rows = family_repo::history_recipients(&s.pool, principal.account_id()).await?;
    if rows.iter().any(|r| r.deleted) {
        let Some(patient_id) = repo::patient_id_of_account(&s.pool, principal.account_id())
            .await
            .map_err(|_| ProfileError::Database)?
        else {
            return Ok(Vec::new());
        };
        let mut served = ordering::consultation_care_recipients(&s.pool, patient_id)
            .await
            .map_err(|_| ProfileError::Database)?;
        served.extend(
            lab::care_recipients_with_results(&s.pool, patient_id)
                .await
                .map_err(|_| ProfileError::Database)?,
        );
        rows.retain(|r| !r.deleted || served.contains(&r.id));
    }
    Ok(rows
        .into_iter()
        .map(|r| HistoryRecipientView {
            care_recipient_id: r.id,
            is_account_owner: r.is_account_owner,
            relationship: r.relationship,
            full_name: r.full_name,
            deleted: r.deleted,
        })
        .collect())
}

/// Satu anggota keluarga milik akun pemanggil.
pub(super) async fn get(
    s: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<FamilyMemberView, ProfileError> {
    owned_member(s, principal, route, care_recipient_id).await?;
    read_member(s, care_recipient_id).await
}

async fn read_member(
    s: &IdentityServices,
    care_recipient_id: Uuid,
) -> Result<FamilyMemberView, ProfileError> {
    let row = family_repo::family_member(&s.pool, care_recipient_id)
        .await?
        .ok_or(ProfileError::NotFound)?;
    view(row, today_wib(s.clock.as_ref())?)
}

fn consent_required(group: AgeGroup) -> FieldError {
    let message = match group {
        AgeGroup::Adult => {
            "Pernyataan bahwa Anda telah mendapat persetujuan anggota keluarga ini wajib dipilih"
        }
        AgeGroup::Child => "Persetujuan sebagai orang tua/wali wajib diberikan",
    };
    FieldError::new("accepted_consent_item_ids", "consent_required", message)
}

/// US-108 AC1-AC6: menambah anggota keluarga berstatus "Menunggu verifikasi".
pub(super) async fn add(
    s: &IdentityServices,
    drafts: DraftPolicy,
    principal: &Principal,
    route: &str,
    input: &NewFamilyMemberInput<'_>,
) -> Result<FamilyMemberView, ProfileError> {
    let today = today_wib(s.clock.as_ref())?;
    let mut errors = Errors::default();
    let valid = validate(
        &mut errors,
        input.full_name,
        input.relationship,
        input.birth_date,
        input.sex,
        today,
    );
    let nik = errors.take(
        Nik::parse(input.nik)
            .map_err(|_| FieldError::new("nik", "invalid_format", "NIK harus 16 digit angka")),
    );
    if input.accepted_consent_item_ids.len() > CONSENT_ITEMS_MAX {
        errors.take::<()>(Err(FieldError::new(
            "accepted_consent_item_ids",
            "invalid",
            "Terlalu banyak butir persetujuan",
        )));
    }
    errors.into_result().map_err(ProfileError::Validation)?;
    let (Some(valid), Some(nik)) = (valid, nik) else {
        return Err(ProfileError::Internal("validation"));
    };
    let ip = client_ip(principal, route)?;
    let account_id = principal.account_id();
    require_profile_confirmed(&s.pool, account_id).await?;
    // TD-708: sebelum berkas, kunci data, dan teks persetujuan dipakai; diulang di transaksi sesudah kunci pasien.
    require_processing_allowed(&s.pool, account_id).await?;
    repo::patient_id_of_account(&s.pool, account_id)
        .await
        .map_err(|_| ProfileError::Database)?
        .ok_or(ProfileError::NotFound)?;

    // AB-04: teks persetujuan jenis yang sesuai kelompok usia, versi yang berlaku sekarang (US-104 AC3 pola sama).
    let group = age_group(valid.birth_date, today);
    let text =
        privacy::active_consent_text(&s.pool, s.clock.as_ref(), group.consent_type(), drafts)
            .await
            .map_err(privacy_error)?
            .ok_or_else(|| {
                tracing::error!("family_consent_text_missing");
                ProfileError::Database
            })?;
    let chosen = match check_selection(
        text.version_id,
        &text.items,
        input.consent_text_version_id,
        input.accepted_consent_item_ids,
    ) {
        SelectionCheck::Accepted(ids) => ids,
        SelectionCheck::Outdated => return Err(ProfileError::ConsentOutdated),
        SelectionCheck::MissingRequired => {
            return Err(ProfileError::Validation(vec![consent_required(group)]));
        }
    };
    let items: Vec<ConsentItem> = text
        .items
        .iter()
        .filter(|i| chosen.contains(&i.id))
        .cloned()
        .collect();
    let version_id = text.version_id;

    let document_type = group.document_type();
    let purpose = match document_type {
        DocumentType::Ktp => UploadPurpose::KtpPhoto,
        DocumentType::Kk => UploadPurpose::KkPhoto,
    };
    let bidx = s.blind_index.compute(&nik).map_err(crypto_error)?;
    let candidates: Vec<(Vec<u8>, i16)> = s
        .blind_index
        .lookup_candidates(&nik)
        .into_iter()
        .map(|b| (b.value.to_vec(), b.key_version))
        .collect();
    let upload = files::validate_upload(
        &s.pool,
        s.clock.as_ref(),
        &s.files,
        account_id,
        input.upload_slot_id,
        purpose,
    )
    .await
    .map_err(ProfileError::File)?;
    let upload = Arc::new(upload);

    let member_id = new_id();
    let document_id = new_id();
    let request_id = new_id();
    let (data_key_row, data_key) = match s
        .keyring
        .create_data_key(Container::new(ContainerType::IdentityDocument, document_id))
        .await
    {
        Ok(v) => v,
        Err(e) => {
            discard(s, upload).await;
            return Err(crypto_error(e));
        }
    };
    let nik_enc = match data_key.seal(
        EncryptionContext::IDENTITY_DOCUMENT_NIK,
        document_id,
        nik.expose().as_bytes(),
    ) {
        Ok(c) => c,
        Err(e) => {
            discard(s, upload).await;
            return Err(crypto_error(e));
        }
    };
    let last4 = nik.last4();
    let nik_digits = Sensitive::new(nik.expose().to_string());
    let context = audit_context(principal, ip);
    let event_actor = principal.clone();
    let clock = Arc::clone(&s.clock);
    let work_upload = Arc::clone(&upload);

    let result = in_audited_tx(&s.pool, s.clock.as_ref(), move |conn| {
        Box::pin(async move {
            // Kunci baris pasien: tambah anggota keluarga satu akun berjalan berurutan (batas jumlah dan NIK ganda
            // paralel, TC-US-108-5).
            let patient = repo::lock_patient(conn, account_id)
                .await?
                .ok_or(ProfileError::NotFound)?;
            require_processing_allowed_in_tx(conn, patient.patient_id).await?;
            if family_repo::count_family_members(conn, patient.patient_id).await?
                >= MAX_FAMILY_MEMBERS
            {
                return Err(ProfileError::FamilyMemberLimit);
            }
            if family_repo::nik_in_account(conn, patient.patient_id, &candidates, None).await? {
                return Err(ProfileError::DuplicateNikInAccount);
            }
            family_repo::insert_family_member(
                conn,
                &NewFamilyMember {
                    id: member_id,
                    patient_id: patient.patient_id,
                    created_by: account_id,
                    relationship: valid.relationship,
                    full_name: &valid.full_name,
                    birth_date: valid.birth_date,
                    sex: valid.sex,
                },
            )
            .await?;
            let file_id = files::record_stored_file(
                conn,
                clock.as_ref(),
                &work_upload,
                Some(FileContainer {
                    container_type: ContainerType::IdentityDocument,
                    container_id: document_id,
                }),
            )
            .await
            .map_err(ProfileError::File)?;
            insert_data_key(conn, &data_key_row)
                .await
                .map_err(crypto_error)?;
            repo::insert_identity_document(
                conn,
                &NewIdentityDocument {
                    id: document_id,
                    created_by: account_id,
                    care_recipient_id: member_id,
                    document_type,
                    nik_enc: &nik_enc,
                    nik_bidx: &bidx.value,
                    nik_bidx_key_version: bidx.key_version,
                    nik_last4: &last4,
                    data_key_id: data_key_row.id,
                    file_id,
                    // KEPUTUSAN-4007: swafoto hanya untuk pemilik akun.
                    selfie_file_id: None,
                },
            )
            .await?;
            repo::insert_request(
                conn,
                request_id,
                account_id,
                member_id,
                document_id,
                TriggerType::DocumentSubmitted,
            )
            .await?;
            let step = {
                let mut store = IvrStatusStore {
                    conn: &mut *conn,
                    request_id,
                    details: EventDetails {
                        event_id: new_id(),
                        actor_type: "patient",
                        actor_account_id: account_id,
                        reason_code: None,
                        note_enc: None,
                        note_data_key_id: None,
                        correlation_id: event_actor.correlation_id(),
                    },
                };
                status_flow::transition(
                    &mut store,
                    &VerificationRules::new(
                        VerificationActor::Patient,
                        TriggerType::DocumentSubmitted,
                    ),
                    VerificationStatus::Pending,
                )
                .await
                .map_err(transition_error)?
            };
            repo::set_effective_request(
                conn,
                member_id,
                Some(request_id),
                Some(RecipientNik {
                    bidx: &bidx.value,
                    key_version: bidx.key_version,
                    last4: &last4,
                }),
                account_id,
            )
            .await?;
            // AB-04, BR-104: pernyataan dewasa atau persetujuan orang tua/wali tersimpan sebagai bukti (E-13).
            let mut events = privacy::record_granted_consent(
                conn,
                ConsentSubject::FamilyMember {
                    patient_id: patient.patient_id,
                    account_id,
                    care_recipient_id: member_id,
                },
                version_id,
                &items,
                &context,
                event_actor.correlation_id().as_uuid(),
            )
            .await
            .map_err(privacy_error)?;
            events.push(family_event(
                &event_actor,
                &context,
                EventCode::E15,
                "family_member_added",
                member_id,
                ["full_name", "relationship", "birth_date", "sex"]
                    .into_iter()
                    .map(FieldChange::changed)
                    .collect(),
            )?);
            let document_value = Value::code(document_type.as_str())
                .map_err(|_| ProfileError::Internal("audit_value"))?;
            events.push(request_event(
                &event_actor,
                RequestEvent {
                    code: EventCode::E10,
                    action: "identity_document_submitted",
                    request_id,
                    subject: member_id,
                    changes: vec![
                        status_change(step.from, step.to)?,
                        FieldChange::new("nik", None, Some(Value::digits(nik_digits))),
                        FieldChange::new("document_type", None, Some(document_value)),
                    ],
                    outcome: Outcome::success(),
                    context: &context,
                },
            )?);
            Ok(((), events))
        })
    })
    .await;

    match result {
        Ok(()) => {
            drop(upload);
            read_member(s, member_id).await
        }
        Err(e) => {
            discard(s, upload).await;
            let e = audited_error(e);
            if matches!(e, ProfileError::ProjectionMismatch) {
                security::status_projection_mismatch("identity_verification_request", request_id);
            }
            Err(e)
        }
    }
}

/// Galat kerja transaksi ubah: tidak ada perubahan (tanpa tulisan dan event) atau galat sebenarnya.
enum Abort {
    Unchanged,
    Error(ProfileError),
}

impl From<ProfileError> for Abort {
    fn from(e: ProfileError) -> Self {
        Self::Error(e)
    }
}

impl From<super::repo::RepoError> for Abort {
    fn from(e: super::repo::RepoError) -> Self {
        Self::Error(e.into())
    }
}

/// US-109 AC1: mengubah data diri anggota keluarga (penggantian penuh). Simpan tanpa perubahan tidak menulis apa
/// pun dan tidak menghasilkan event.
pub(super) async fn update(
    s: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
    input: &FamilyMemberInput<'_>,
) -> Result<FamilyMemberView, ProfileError> {
    let today = today_wib(s.clock.as_ref())?;
    let mut errors = Errors::default();
    let valid = validate(
        &mut errors,
        input.full_name,
        input.relationship,
        input.birth_date,
        input.sex,
        today,
    );
    errors.into_result().map_err(ProfileError::Validation)?;
    let Some(valid) = valid else {
        return Err(ProfileError::Internal("validation"));
    };
    let ip = client_ip(principal, route)?;
    owned_member(s, principal, route, care_recipient_id).await?;
    let account_id = principal.account_id();
    // TD-708: sesudah kepemilikan (anggota keluarga akun lain tetap 404 + E-05).
    require_processing_allowed(&s.pool, account_id).await?;
    let context = audit_context(principal, ip);
    let event_actor = principal.clone();

    let result = in_audited_tx(&s.pool, s.clock.as_ref(), move |conn| {
        Box::pin(async move {
            // TD-1160: gerbang diulang di transaksi (baris patient dikunci bersama sebelum baris anggota keluarga), jadi
            // tarik persetujuan/pembatasan yang berjalan bersamaan tidak terlewat.
            lock_processing_allowed_in_tx(conn, account_id).await?;
            let before = family_repo::lock_family_member(conn, care_recipient_id)
                .await?
                .ok_or(ProfileError::NotFound)?;
            let status = identity_status(before.identity_status.as_deref())?;
            let name_changed = before.full_name != valid.full_name;
            let birth_changed = before.birth_date != valid.birth_date;
            let sex_changed = before.sex != valid.sex;
            let relationship_changed = before.relationship.as_deref() != Some(valid.relationship);
            if !(name_changed || birth_changed || sex_changed || relationship_changed) {
                return Err(Abort::Unchanged);
            }
            if birth_changed
                && age_group(before.birth_date, today) != age_group(valid.birth_date, today)
            {
                return Err(ProfileError::FamilyAgeGroupChanged.into());
            }
            family_repo::update_family_member(
                conn,
                care_recipient_id,
                &FamilyUpdate {
                    relationship: valid.relationship,
                    full_name: &valid.full_name,
                    birth_date: valid.birth_date,
                    sex: valid.sex,
                },
                account_id,
            )
            .await?;
            let changes = [
                (name_changed, "full_name"),
                (relationship_changed, "relationship"),
                (birth_changed, "birth_date"),
                (sex_changed, "sex"),
            ]
            .into_iter()
            .filter(|(changed, _)| *changed)
            .map(|(_, name)| FieldChange::changed(name))
            .collect();
            let mut events = vec![family_event(
                &event_actor,
                &context,
                EventCode::E15,
                "family_member_updated",
                care_recipient_id,
                changes,
            )?];
            if requires_reverification(status, name_changed, birth_changed) {
                let latest = before
                    .latest_verification_request_id
                    .ok_or(ProfileError::Internal("approved_without_request"))?;
                events.push(
                    open_profile_reverification(
                        conn,
                        &event_actor,
                        &context,
                        care_recipient_id,
                        latest,
                        VerificationActor::Patient,
                    )
                    .await?,
                );
            }
            Ok(((), events))
        })
    })
    .await;

    match result {
        Ok(()) | Err(audit::AuditedTxError::Work(Abort::Unchanged)) => {}
        Err(audit::AuditedTxError::Work(Abort::Error(e))) => {
            if matches!(e, ProfileError::ProjectionMismatch) {
                security::status_projection_mismatch(
                    "identity_verification_request",
                    care_recipient_id,
                );
            }
            return Err(e);
        }
        Err(audit::AuditedTxError::Audit(_)) => return Err(ProfileError::Internal("audit")),
        Err(audit::AuditedTxError::Database { .. }) => return Err(ProfileError::Database),
    }
    read_member(s, care_recipient_id).await
}

/// Galat pemeriksaan pesanan (modul `ordering`) saat menghapus anggota keluarga; rinciannya hanya di log modul itu.
fn ordering_error(e: OrderingError) -> ProfileError {
    match e {
        OrderingError::Database => ProfileError::Database,
        _ => ProfileError::Internal("family_member_orders"),
    }
}

/// US-109 AC3: menghapus (soft delete) anggota keluarga milik pemanggil. Mengembalikan daftar sesudahnya. US-109 AC2:
/// ditolak `3219` tanpa efek bila anggota keluarga masih punya pesanan terjadwal terbayar yang belum selesai.
pub(super) async fn delete(
    s: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<Vec<FamilyMemberView>, ProfileError> {
    let ip = client_ip(principal, route)?;
    owned_member(s, principal, route, care_recipient_id).await?;
    let account_id = principal.account_id();
    let context = audit_context(principal, ip);
    let event_actor = principal.clone();

    let result = in_audited_tx(&s.pool, s.clock.as_ref(), move |conn| {
        Box::pin(async move {
            family_repo::lock_family_member(conn, care_recipient_id)
                .await?
                .ok_or(ProfileError::NotFound)?;
            // US-109 AC2: sesudah kunci baris anggota keluarga, pesanan terjadwal terbayar yang belum selesai menahan
            // penghapusan. Tanpa efek dan tanpa event (sama dengan penolakan bisnis lain di alur ini).
            if ordering::care_recipient_has_paid_open_order_in_tx(conn, care_recipient_id)
                .await
                .map_err(ordering_error)?
            {
                return Err(ProfileError::FamilyMemberHasActiveOrder);
            }
            family_repo::soft_delete_family_member(
                conn,
                care_recipient_id,
                account_id,
                FAMILY_DELETE_REASON,
            )
            .await?;
            let events = vec![
                family_event(
                    &event_actor,
                    &context,
                    EventCode::E15,
                    "family_member_deleted",
                    care_recipient_id,
                    vec![FieldChange::changed("deleted_at")],
                )?,
                family_event(
                    &event_actor,
                    &context,
                    EventCode::E16,
                    "family_member_soft_deleted",
                    care_recipient_id,
                    vec![FieldChange::changed("deleted_at")],
                )?,
            ];
            Ok(((), events))
        })
    })
    .await;
    result.map_err(audited_error)?;
    list(s, principal).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_member_audit_policy_is_valid() {
        assert!(FAMILY_MEMBER_POLICY.validate().is_ok());
    }
}
