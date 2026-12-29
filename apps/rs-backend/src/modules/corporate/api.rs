//! Antarmuka publik modul `corporate` untuk perakitan aplikasi dan modul lain.
//!
//! F1-T100: [`CorporateDirectory`] dipasang ke `authz::Enforcement::with_corporate_scopes` sebagai pembaca
//! keanggotaan aktif HR (ADR-028 butir 1). Dibaca langsung dari PostgreSQL di setiap permintaan endpoint HR,
//! tanpa cache, supaya pencabutan keanggotaan dan penonaktifan perusahaan berlaku pada permintaan berikutnya
//! (US-1904 AC5, US-1916 AC2, KU-10, M-51).
//!
//! F1-T104: verifikasi perusahaan oleh Verifikator (US-1902): antrean, detail, URL dokumen, setujui/tolak,
//! dan daftar alasan penolakan, dengan dependensi [`CorporateVerification`].
//! F1-T107: operasi keanggotaan HR untuk use case kelola anggota HR di modul `identity` (pemilik akun):
//! kunci tabel, daftar keanggotaan aktif per perusahaan, pemilik keanggotaan, dan pencabutan (hapus lunak).

use super::{admin_create, documents, registration, repo, verification};
use crate::modules::platform::api::{DownloadTicket, FileStorage, UploadTicket};
use crate::rate_limit::RateLimiter;
use authz::{
    CorporateClientStatus, CorporateMemberRole, CorporateMembership, CorporateScope,
    CorporateScopeResolver, MembershipFuture, Principal, ResolveError,
};
use foundation::{Clock, Sensitive, Uuid};
use sqlx::{PgConnection, PgPool};
use std::fmt;
use time::OffsetDateTime;

pub use super::admin_create::{CreatedCorporateClientView, NewCorporateClientInput};
/// Konfigurasi penagihan korporat (CR-047 Paket 5a): jangka jatuh tempo invoice dan rekening transfer manual US-1910
/// (tanpa rekening = pencatatan mutasi bank `409` `3124`; invoice tidak memuat rekening sejak US-1909 AC7).
pub use super::billing::config::{
    BankAccount, BankAccountError, CorporateBilling, DEFAULT_PAYMENT_TERM_DAYS,
    MAX_PAYMENT_TERM_DAYS,
};
/// Pembayaran invoice korporat lewat payment gateway (CR-057 Paket 3): layanan HR dan penerima kanal korporat job
/// notifikasi.
pub use super::billing::gateway_payment_config::{
    CorporatePayments, CorporatePaymentsConfigError, MAX_INSTRUCTION_MINUTES,
};
pub use super::billing::gateway_payment_sink::CorporatePaymentSink;
/// Rekonsiliasi harian pembayaran korporat (CR-057 Paket 5, US-1924): job harian di `rs-backend worker` dan port biaya
/// aktual penyedia (PT-36).
pub use super::billing::reconciliation::{
    ActualFeeSource, CaptureFee, ReconciliationError, RunSummary, SimulatedFeeSource,
    UnknownFeeSource, run_reconciliation_scheduler, scheduled_reconciliation,
};
pub use super::correction::CompanyCorrectionInput;
pub use super::domain::QueueCursor;
pub use super::error::CorporateError;
/// Undangan peserta korporat (US-1908): pengaturan dari konfigurasi, dependensi API, dan pekerja email.
pub use super::invitation::domain::{
    InvalidInvitationLinkUrl, InvitationConfigError, InvitationLinkUrl, InvitationSettings,
    InvitationSupportContact, SendAfter,
};
pub use super::invitation::worker::{
    InvitationRoundReport, InvitationWorkerSettings, invitation_round, run_invitation_worker,
};
pub use super::invitation::{CorporateInvitations, INVITATION_ANSWER_BUDGET};
/// Kehadiran peserta pesanan korporat dari klinik pelaksana lewat Partner Integration API (US-1917 AC4, KEPUTUSAN-1788).
pub use super::order::attendance::{
    AttendanceCounts, AttendanceStatus, MAX_PARTNER_RECORDS, PartnerAttendanceError,
    PartnerAttendanceRecord, record_partner_attendance, validate_partner_records,
};
pub use super::order::domain::CorporateOrderStatus;
/// Penautan dan rilis hasil lab lengkap peserta pesanan korporat untuk modul `lab_result` (US-1915, UP-87).
pub use super::order::participant_result::{
    LinkedParticipantAccount, ParticipantResultAccess, ParticipantResultError, PartnerResultTarget,
    ReleasedParticipant, lock_partner_result_target, participant_result_access,
    participant_result_access_in_tx, partner_result_target, released_participants_of_account,
};
/// Penyusun pesan keluar pesanan korporat dan skema isi `data`-nya (kontrak webhook partner-v1, TD-1321).
pub use super::order::partner_message::{
    CORPORATE_ORDER_ENTITY, CorporateOrderCancelledData, CorporateOrderComposer,
    CorporateOrderLocation, CorporateOrderPaidData, CorporateOrderParticipant,
    CorporateOrderSchedule, CorporateOrderScheduledData,
};
pub use super::order::repo::OrderActor;
/// Isi email penetapan jadwal pertama pesanan korporat, dibaca pekerja email saat kirim (US-1911 AC1, KEPUTUSAN-1809).
pub use super::order::schedule_notice::{
    CorporateScheduleNotice, for_company as schedule_notice_for_company,
    for_participant as schedule_notice_for_participant,
};
pub use super::order::service::OrderTransitionError;
pub use super::recovery_domain::RecoveryTimings;
pub use super::recovery_notice::{
    APPROVED_TOKEN_GRACE, CancelUrl, InvalidCancelUrl, InvalidNoticePayload,
    LOG_FAILED as NOTICE_LOG_FAILED, LOG_SENT as NOTICE_LOG_SENT, NOTICE_SUBJECT, NoticeKind,
    NoticeMailError, NoticeMailFuture, ProviderRecoveryNoticeMailer, RecoveryNoticeJobs,
    RecoveryNoticeMailer, RecoveryNoticeMessage, RecoveryNoticeSettings, notice_mime,
    parse_notice_payload, run_recovery_notice_jobs,
};
/// Aturan autentikasi ulang `auth_time` ≤ 5 menit (KEPUTUSAN-910, ADR-011 butir 9); dipakai juga pengajuan ubah email
/// pasien di modul `identity` (US-105 AC4a, KEPUTUSAN-195; F1-T57) supaya satu aturan berlaku untuk keduanya.
pub use super::recovery_reauth::{
    REAUTH_CLOCK_SKEW, REAUTH_WINDOW, ReauthRequired, require_recent_authentication,
};
pub use super::recovery_service::{
    CancelToken, CancelTokenError, CorporateRecoveryServices, NOTICE_JOB_TYPE, NOTICE_KIND_KEY,
    NOTICE_REQUEST_KEY, issue_cancel_token,
};
pub use super::recovery_worker::{
    DAILY_EXECUTION_LIMIT, RecoveryContextUnavailable, RecoveryExecutionContext,
    RecoveryRoundReport, RecoveryWorker, RecoveryWorkerSettings, record_recovery_flag_state,
    recovery_execution_context, recovery_round, run_recovery_worker,
};
pub use super::registration::{NewCorporateRegistration, RegistrationDeps};
/// Angka antrean dan keputusan per sub-peran untuk Beranda staf backoffice (CR-055); `None` = sub-peran pemanggil tidak
/// boleh melihat angka itu.
pub use super::staff_home::{
    AccessRecoveryQueueStats, StaffDecisionDayCount, StaffQueueStats,
    access_recovery_decisions_per_day, access_recovery_queue_stats,
    corporate_verification_decisions_per_day, corporate_verification_queue_stats,
    finance_approval_decisions_per_day, finance_approval_queue_stats,
};

/// Satu-satunya jalur tulis status pesanan korporat (CR-047 Paket 2, ADR-008 butir 2-3, KEPUTUSAN-1164): transisi
/// pesanan `order_id` milik `corporate_client_id` ke `to` lewat `status_flow::transition` dengan tabel transisi UP-80
/// modul ini, **di dalam transaksi pemanggil** (tipe `Transaction`, sehingga mode autocommit tidak mungkin; di dalam
/// `audit::in_audited_tx` pemanggil membuka savepoint dengan `sqlx::Connection::begin` pada koneksinya; galat apa pun =
/// pemanggil membatalkan transaksinya). Versi 1 (`AwaitingPayment`) = pesanan baru, ditulis bersama baris
/// `corporate_order` oleh alur konfirmasi (Paket 3); `PaidAwaitingSchedule` oleh pelunasan (Paket 6).
///
/// Penjaga di sini (review CR-047 Paket 2 C1/CATATAN-1): tabel pelaku per transisi gagal-tertutup
/// ([`OrderTransitionError::ActorNotAllowed`]: pesanan baru hanya HR, Lunas dan Terjadwal hanya admin Ruang Sehat), HR
/// wajib anggota aktif perusahaan pemilik, pesanan yang tidak ada atau milik perusahaan lain
/// ([`OrderTransitionError::OrderNotFound`], nol baris), dan transisi yang menunggu PT-63
/// ([`OrderTransitionError::NotAllowed`]). Sub-peran admin (Keuangan), aturan orang kedua, dan event audit tetap
/// tanggung jawab use case pemanggil (TD-352).
///
/// Dibatalkan (US-1920) tidak dapat ditulis lewat jalur ini ([`OrderTransitionError::ActorNotAllowed`]): pembatalan
/// wajib membatalkan invoice berlaku di transaksi yang sama, jadi hanya use case pembatalan pesanan modul ini yang
/// menulisnya (KEPUTUSAN-1434). Ditutup manual (US-1925) juga tidak: hanya use case penutupan manual modul ini yang
/// menulisnya bersama keputusan persetujuan orang kedua (KEPUTUSAN-1639).
pub async fn record_corporate_order_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    order_id: Uuid,
    corporate_client_id: Uuid,
    to: CorporateOrderStatus,
    actor: OrderActor,
    correlation_id: foundation::CorrelationId,
) -> Result<status_flow::Step<CorporateOrderStatus>, OrderTransitionError> {
    if matches!(
        to,
        CorporateOrderStatus::Cancelled | CorporateOrderStatus::ClosedManually
    ) {
        return Err(OrderTransitionError::ActorNotAllowed);
    }
    super::order::service::transition(
        tx,
        order_id,
        corporate_client_id,
        to,
        actor,
        None,
        correlation_id,
    )
    .await
}

/// Pembaca keanggotaan aktif HR di atas pool role `rs_app`.
#[derive(Clone)]
pub struct CorporateDirectory {
    pool: PgPool,
}

impl CorporateDirectory {
    /// `pool` = login `rs_api` (anggota `rs_app`, hak SELECT pada `corporate_member` dan `corporate_client`).
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Keanggotaan aktif akun `account_id`. Status perusahaan yang tidak dikenal = galat (ditolak `503`),
    /// tidak pernah dianggap Aktif.
    pub async fn membership(
        &self,
        account_id: Uuid,
    ) -> Result<Option<CorporateMembership>, ResolveError> {
        let row = repo::active_membership(&self.pool, account_id)
            .await
            .map_err(|_| {
                tracing::warn!("corporate_membership_read_failed");
                ResolveError
            })?;
        let Some(row) = row else {
            return Ok(None);
        };
        let Some(client_status) = CorporateClientStatus::parse(&row.client_status) else {
            tracing::error!("corporate_client_status_unparseable");
            return Err(ResolveError);
        };
        // Peran tidak dikenal = galat (CHECK menjamin tidak terjadi), tidak pernah dianggap HR biasa atau Super Admin.
        let Some(member_role) = CorporateMemberRole::parse(&row.member_role) else {
            tracing::error!("corporate_member_role_unparseable");
            return Err(ResolveError);
        };
        Ok(Some(CorporateMembership {
            corporate_member_id: row.corporate_member_id,
            corporate_client_id: row.corporate_client_id,
            client_status,
            member_role,
        }))
    }
}

/// Keanggotaan aktif satu HR di perusahaan (F1-T107).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberRef {
    /// `corporate_member.id`.
    pub corporate_member_id: Uuid,
    /// `account.id` akun HR.
    pub account_id: Uuid,
    /// Jabatan (boleh kosong untuk HR yang diundang).
    pub job_title: Option<String>,
    /// Peran HR di dalam perusahaan (CR-054 P2).
    pub role: CorporateMemberRole,
}

/// Alasan baris riwayat peran (`corporate_member_role_event.reason`, `ck_corp_member_role_event_reason`; CR-054 P2).
/// `migration_oldest_active` hanya ditulis migrasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleChangeReason {
    /// HR pendaftar perusahaan daftar sendiri (Q1 butir 1).
    Registrant,
    /// HR pertama yang diundang untuk perusahaan dibuatkan Verifikator (Q1 butir 2).
    FirstInvitee,
    /// Diundang Super Admin dengan opsi "jadikan Super Admin" (Q2).
    InvitedAsSuperAdmin,
    /// Diangkat Super Admin lain.
    Promoted,
    /// Diturunkan Super Admin lain.
    Demoted,
    /// Super Admin menurunkan dirinya sendiri (mundur, Q2).
    Resigned,
    /// Ditetapkan Verifikator dari Back Office (Q3 KEPUTUSAN-1599, CR-054 P2 Bagian B).
    VerifierAssigned,
}

impl RoleChangeReason {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Registrant => "registrant",
            Self::FirstInvitee => "first_invitee",
            Self::InvitedAsSuperAdmin => "invited_as_super_admin",
            Self::Promoted => "promoted",
            Self::Demoted => "demoted",
            Self::Resigned => "resigned",
            Self::VerifierAssigned => "verifier_assigned",
        }
    }
}

/// Mencatat riwayat peran di transaksi pemanggil (hanya `INSERT`). `previous` kosong = pemberian awal saat keanggotaan
/// dibuat. Mengembalikan ID baris riwayat (subjek dedupe email ubah peran, KEPUTUSAN-1970).
#[allow(clippy::too_many_arguments)]
pub async fn record_role_event(
    conn: &mut PgConnection,
    corporate_member_id: Uuid,
    account_id: Uuid,
    corporate_client_id: Uuid,
    previous: Option<CorporateMemberRole>,
    new: CorporateMemberRole,
    reason: RoleChangeReason,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<Uuid, sqlx::Error> {
    let id = foundation::new_id();
    repo::insert_role_event(
        conn,
        &repo::NewRoleEvent {
            id,
            created_by: Some(by),
            corporate_member_id,
            account_id,
            corporate_client_id,
            previous_role: previous.map(CorporateMemberRole::as_str),
            new_role: new.as_str(),
            reason: reason.as_str(),
            now,
        },
    )
    .await?;
    Ok(id)
}

/// Mengubah peran keanggotaan hidup di transaksi pemanggil setelah [`lock_members`] (CR-054 P2). `false` bila baris
/// tidak lagi pada keadaan yang diperiksa pemanggil.
pub async fn change_member_role(
    conn: &mut PgConnection,
    corporate_member_id: Uuid,
    corporate_client_id: Uuid,
    from: CorporateMemberRole,
    to: CorporateMemberRole,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    repo::update_member_role(
        conn,
        corporate_member_id,
        corporate_client_id,
        from.as_str(),
        to.as_str(),
        by,
        now,
    )
    .await
}

/// Mengunci `corporate_member` sampai akhir transaksi pemanggil (KEPUTUSAN-290 diterapkan ke invarian "HR
/// aktif terakhir per perusahaan", ADR-027/ADR-028). **Setiap** transaksi yang mencabut keanggotaan atau
/// menonaktifkan akun HR wajib memanggil ini lebih dulu, lalu membaca ulang [`active_members`] di transaksi
/// yang sama. Pembaca keanggotaan (`ACCESS SHARE`) tidak terhalang.
pub async fn lock_members(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    repo::lock_members(conn).await
}

/// Keanggotaan aktif perusahaan `corporate_client_id`. Peran tidak dikenal = galat (CHECK menjamin tidak terjadi).
pub async fn active_members(
    conn: &mut PgConnection,
    corporate_client_id: Uuid,
) -> Result<Vec<MemberRef>, sqlx::Error> {
    repo::active_members(conn, corporate_client_id)
        .await?
        .into_iter()
        .map(|r| {
            let role = CorporateMemberRole::parse(&r.member_role).ok_or_else(|| {
                tracing::error!("corporate_member_role_unparseable");
                sqlx::Error::Decode("corporate_member.member_role".into())
            })?;
            Ok(MemberRef {
                corporate_member_id: r.id,
                account_id: r.account_id,
                job_title: r.job_title,
                role,
            })
        })
        .collect()
}

/// Perusahaan pemilik keanggotaan aktif `corporate_member_id`, untuk keputusan objek `authz::corporate_object`
/// (perusahaan lain dan tidak ada = `404` yang sama, KU-03).
pub async fn member_owner(
    pool: &PgPool,
    corporate_member_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    repo::member_owner(pool, corporate_member_id).await
}

/// Perusahaan yang dicatat sebagai `tenant_id` event audit atas akun HR `account_id` dari luar modul ini
/// (pengambil event Keycloak E-01–E-04 dan hasil worker IdP E-10, F1-T109): keanggotaan aktif, atau keanggotaan
/// terakhir bila sudah dicabut. `None` bila akun tidak pernah menjadi anggota perusahaan.
pub async fn hr_account_tenant(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    repo::hr_account_tenant(conn, account_id).await
}

/// Mencabut keanggotaan aktif (hapus lunak dengan alasan) di transaksi pemanggil setelah [`lock_members`].
/// `false` bila tidak ada keanggotaan aktif `corporate_member_id` milik `corporate_client_id`.
pub async fn revoke_member(
    conn: &mut PgConnection,
    corporate_member_id: Uuid,
    corporate_client_id: Uuid,
    by: Uuid,
    reason: &str,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    repo::revoke_member(
        conn,
        corporate_member_id,
        corporate_client_id,
        by,
        reason,
        now,
    )
    .await
}

/// Menambah keanggotaan HR di transaksi pemanggil setelah [`lock_members`] (undangan HR, F1-T107): satu
/// keanggotaan aktif per akun, berperan `role` (CR-054 P2: opsi "jadikan Super Admin"). Mengembalikan
/// `corporate_member.id`. Riwayat pemberian Super Admin dicatat pemanggil lewat [`record_role_event`].
pub async fn add_member(
    conn: &mut PgConnection,
    corporate_client_id: Uuid,
    account_id: Uuid,
    by: Uuid,
    now: OffsetDateTime,
    role: CorporateMemberRole,
) -> Result<Uuid, sqlx::Error> {
    let id = foundation::new_id();
    repo::insert_member(
        conn,
        id,
        corporate_client_id,
        account_id,
        by,
        now,
        role.as_str(),
    )
    .await?;
    Ok(id)
}

impl CorporateScopeResolver for CorporateDirectory {
    fn active_membership<'a>(&'a self, account_id: Uuid) -> MembershipFuture<'a> {
        Box::pin(self.membership(account_id))
    }
}

// ----------------------------------------------------------------------------------------------------
// Verifikasi perusahaan oleh Verifikator (F1-T104, US-1902). Dipanggil handler backoffice modul ini;
// kebijakan rute = sub-peran Verifikator.

/// Dependensi use case verifikasi perusahaan (dipinjam dari keadaan aplikasi per permintaan).
#[derive(Clone, Copy)]
pub struct CorporateVerification<'a> {
    /// Pool role aplikasi (`rs_app`).
    pub pool: &'a PgPool,
    /// Jam server (KEPUTUSAN-131).
    pub clock: &'a dyn Clock,
    /// Layanan berkas (URL unduh dokumen).
    pub files: &'a FileStorage,
}

impl fmt::Debug for CorporateVerification<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorporateVerification")
            .finish_non_exhaustive()
    }
}

/// Satu pengajuan di antrean Verifikator (US-1902 AC1). Tanpa NPWP (hanya di detail).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporateQueueItemView {
    /// Perusahaan.
    pub corporate_client_id: Uuid,
    /// Nama badan usaha.
    pub legal_name: String,
    /// NIB.
    pub nib: String,
    /// `self_registered` | `created_by_admin`.
    pub origin: &'static str,
    /// Putaran pengajuan (naik saat diajukan ulang setelah ditolak).
    pub submission_round: i32,
    /// Waktu pengajuan terakhir.
    pub submitted_at: OffsetDateTime,
    /// NIB, NPWP, dan bukti kewenangan sudah diunggah semua (pengajuan "siap diverifikasi", F1-T102).
    pub documents_complete: bool,
    /// NIB yang sama dipakai perusahaan lain yang belum terhapus, status apa pun (CR-035, Q10 = B2).
    pub nib_used_by_other_company: bool,
}

/// Pilihan isi antrean verifikasi menurut kelengkapan dokumen (F1-T102, keputusan user Q8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QueueReadiness {
    /// Hanya pengajuan yang ketiga jenis dokumennya lengkap ("siap diverifikasi"); bawaan.
    #[default]
    Ready,
    /// Hanya pengajuan yang dokumennya belum lengkap.
    Incomplete,
    /// Semua pengajuan menunggu verifikasi.
    All,
}

/// Detail perusahaan untuk Verifikator (US-1902 AC1). NPWP Terbatas (DD A20): dibungkus [`Sensitive`],
/// `Debug` manual tanpa NPWP.
#[derive(Clone)]
pub struct CorporateDetailView {
    /// Perusahaan.
    pub corporate_client_id: Uuid,
    /// Nama badan usaha.
    pub legal_name: String,
    /// NIB.
    pub nib: String,
    /// NPWP (Terbatas: tidak pernah ke log, audit, atau pesan galat).
    pub npwp: Sensitive<String>,
    /// Alamat kantor.
    pub office_address: String,
    /// Telepon kantor.
    pub office_phone: String,
    /// `pending_verification` | `active` | `rejected` | `inactive`.
    pub status: &'static str,
    /// `self_registered` | `created_by_admin`.
    pub origin: &'static str,
    /// Putaran pengajuan berjalan.
    pub submission_round: i32,
    /// Waktu pengajuan terakhir.
    pub submitted_at: OffsetDateTime,
    /// Jenis dokumen aktif (`authority_proof`, `nib`, `npwp`); lengkap bila ketiganya ada (persetujuan ditolak
    /// `3113` bila belum, F1-T102).
    pub documents: Vec<&'static str>,
    /// Token versi pengajuan (putaran + dokumen aktif, KEPUTUSAN-415); wajib dikirim kembali saat menyetujui atau
    /// menolak (`3114` bila dokumen diganti atau data dikoreksi dan diajukan ulang sejak detail dilihat).
    pub documents_version: String,
    /// Kode alasan penolakan putaran berjalan (hanya bila `rejected`).
    pub rejection_reason: Option<String>,
    /// Waktu keputusan putaran berjalan, bila sudah diputuskan.
    pub decided_at: Option<OffsetDateTime>,
    /// Setuju/tolak tersedia (masih menunggu verifikasi).
    pub can_decide: bool,
    /// NIB yang sama dipakai perusahaan lain yang belum terhapus, status apa pun (CR-035, Q10 = B2). Persetujuan
    /// ditolak `3116` bila salah satunya Aktif.
    pub nib_used_by_other_company: bool,
    /// Field yang dikoreksi HR pada putaran berjalan dibandingkan putaran sebelumnya, beserta nilai sebelumnya
    /// (CR-040, Q34 = A). Kosong bila putaran ini bukan pengajuan ulang dengan data yang berubah.
    pub corrected_fields: Vec<CorrectedFieldView>,
}

/// Satu field yang dikoreksi HR (CR-040). `Debug` manual tanpa nilai.
#[derive(Clone)]
pub struct CorrectedFieldView {
    /// `legal_name` | `nib` | `npwp` | `office_address` | `office_phone`.
    pub field: &'static str,
    /// Nilai putaran sebelumnya; NIB dan NPWP termasking (`************` + 4 karakter terakhir).
    pub previous_value: String,
}

impl fmt::Debug for CorrectedFieldView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorrectedFieldView")
            .field("field", &self.field)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for CorporateDetailView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorporateDetailView")
            .field("corporate_client_id", &self.corporate_client_id)
            .field("npwp", &self.npwp)
            .field("status", &self.status)
            .field("submission_round", &self.submission_round)
            .finish_non_exhaustive()
    }
}

/// Hasil keputusan Verifikator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporateDecisionView {
    /// Perusahaan.
    pub corporate_client_id: Uuid,
    /// `active` | `rejected`.
    pub status: &'static str,
    /// Putaran yang diputuskan.
    pub submission_round: i32,
    /// Kode alasan (hanya penolakan).
    pub rejection_reason: Option<&'static str>,
}

/// Satu alasan penolakan aktif (data migrasi, US-1902 AC3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectionReasonView {
    /// Kode alasan.
    pub code: &'static str,
    /// Label tampilan.
    pub label: String,
}

/// US-1902 AC1: antrean "Menunggu verifikasi" terlama lebih dulu (`cursor` = posisi `(submitted_at, id)`
/// item terakhir halaman sebelumnya, [`QueueCursor`]; `limit` 1-100).
pub async fn corporate_verification_queue(
    deps: &CorporateVerification<'_>,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
    readiness: QueueReadiness,
) -> Result<(Vec<CorporateQueueItemView>, envelope::Meta), CorporateError> {
    verification::queue(deps, cursor, limit, readiness).await
}

/// US-1902 AC1: detail perusahaan termasuk NPWP dan jenis dokumen aktif. CR-037 (keputusan user Q29 = A): E-05
/// akses data Terbatas di-commit sebelum detail dikembalikan; gagal mencatat = tidak ada detail.
pub async fn corporate_verification_detail(
    deps: &CorporateVerification<'_>,
    principal: &Principal,
    route: &str,
    corporate_client_id: Uuid,
) -> Result<CorporateDetailView, CorporateError> {
    verification::detail(deps, principal, route, corporate_client_id).await
}

/// US-1902 AC1: URL unduh dokumen perusahaan berumur pendek (E-05 dulu, `FileAccess::StaffCorporate`).
pub async fn corporate_document_url(
    deps: &CorporateVerification<'_>,
    principal: &Principal,
    route: &str,
    corporate_client_id: Uuid,
    document_kind: &str,
) -> Result<DownloadTicket, CorporateError> {
    verification::document_url(deps, principal, route, corporate_client_id, document_kind).await
}

/// US-1902 AC2, AC4: menyetujui pengajuan.
pub async fn approve_corporate_client(
    deps: &CorporateVerification<'_>,
    principal: &Principal,
    route: &str,
    corporate_client_id: Uuid,
    documents_version: &str,
) -> Result<CorporateDecisionView, CorporateError> {
    verification::approve(
        deps,
        principal,
        route,
        corporate_client_id,
        documents_version,
    )
    .await
}

/// US-1902 AC3, AC4: menolak pengajuan dengan kode alasan.
pub async fn reject_corporate_client(
    deps: &CorporateVerification<'_>,
    principal: &Principal,
    route: &str,
    corporate_client_id: Uuid,
    reason_code: &str,
    documents_version: &str,
) -> Result<CorporateDecisionView, CorporateError> {
    verification::reject(
        deps,
        principal,
        route,
        corporate_client_id,
        reason_code,
        documents_version,
    )
    .await
}

/// US-1902 AC3: daftar alasan penolakan aktif.
pub async fn corporate_rejection_reasons(
    deps: &CorporateVerification<'_>,
) -> Result<Vec<RejectionReasonView>, CorporateError> {
    verification::rejection_reasons(deps).await
}

// ----------------------------------------------------------------------------------------------------
// Dokumen perusahaan oleh HR (F1-T102, US-1901 AC2). Dipanggil handler `/v1/corporate` modul ini; kebijakan
// rute = HR perusahaan Menunggu verifikasi, Ditolak, atau Aktif (status dibatasi lagi oleh use case:
// hanya Menunggu verifikasi dan Ditolak). Perusahaan selalu dari cakupan sesi (`CorporateScope`).

/// Dependensi use case dokumen perusahaan (dipinjam dari keadaan aplikasi per permintaan).
#[derive(Clone, Copy)]
pub struct CorporateDocuments<'a> {
    /// Pool role aplikasi (`rs_app`).
    pub pool: &'a PgPool,
    /// Jam server (KEPUTUSAN-131).
    pub clock: &'a dyn Clock,
    /// Layanan berkas (slot unggah, validasi isi, URL unduh).
    pub files: &'a FileStorage,
    /// Batas laju pengajuan ulang per akun HR (F1-T109, KEPUTUSAN-389).
    pub resubmission_limit: &'a RateLimiter<Uuid>,
}

impl fmt::Debug for CorporateDocuments<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorporateDocuments").finish_non_exhaustive()
    }
}

/// Status satu jenis dokumen wajib.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentStatusView {
    /// `nib` | `npwp` | `authority_proof`.
    pub kind: &'static str,
    /// Dokumen aktif jenis ini sudah diunggah.
    pub uploaded: bool,
    /// Waktu dokumen aktif dicatat.
    pub uploaded_at: Option<OffsetDateTime>,
}

/// Profil perusahaan pemanggil untuk halaman status HR (US-1901 AC6, TD-47 b, F1-T102b): hanya perusahaan dari
/// cakupan sesi. NPWP Terbatas (DD A20): dibungkus [`Sensitive`], `Debug` manual tanpa isian.
#[derive(Clone)]
pub struct CompanyProfileView {
    /// Nama badan usaha.
    pub legal_name: String,
    /// NIB.
    pub nib: String,
    /// NPWP (Terbatas: tidak pernah ke log, audit, atau pesan galat; hanya ke HR perusahaan itu sendiri).
    pub npwp: Sensitive<String>,
    /// Alamat kantor.
    pub office_address: String,
    /// Telepon kantor.
    pub office_phone: String,
    /// Waktu pengajuan terakhir (naik saat diajukan ulang).
    pub submitted_at: OffsetDateTime,
}

impl fmt::Debug for CompanyProfileView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompanyProfileView").finish_non_exhaustive()
    }
}

/// Status verifikasi dan kelengkapan dokumen perusahaan pemanggil (US-1901 AC6, Q8).
#[derive(Debug, Clone)]
pub struct DocumentsOverviewView {
    /// Profil perusahaan pemanggil (US-1901 AC6, F1-T102b).
    pub company: CompanyProfileView,
    /// `pending_verification` | `rejected`.
    pub status: &'static str,
    /// Putaran pengajuan berjalan.
    pub submission_round: i32,
    /// Kode alasan penolakan putaran berjalan (hanya bila `rejected`).
    pub rejection_reason: Option<String>,
    /// Ketiga jenis dokumen wajib, urut `nib`, `npwp`, `authority_proof`.
    pub documents: Vec<DocumentStatusView>,
    /// Ketiganya sudah diunggah (pengajuan "siap diverifikasi").
    pub complete: bool,
}

/// US-1901 AC2, AC6: status verifikasi, alasan penolakan, dan kelengkapan dokumen perusahaan pemanggil.
/// Perusahaan Aktif: [`CorporateError::DocumentsNotManageable`].
pub async fn corporate_documents_overview(
    deps: &CorporateDocuments<'_>,
    scope: &CorporateScope,
) -> Result<DocumentsOverviewView, CorporateError> {
    documents::overview(deps, scope).await
}

/// US-1901 AC2, langkah 1: slot unggah untuk akun HR pemanggil (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB; kuota
/// per akun per jam).
pub async fn create_corporate_document_slot(
    deps: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, CorporateError> {
    documents::create_slot(deps, scope, route, content_type, size_bytes).await
}

/// US-1901 AC2, langkah 3: memvalidasi berkas yang sudah diunggah dan mencatatnya sebagai dokumen aktif
/// `document_kind` (menggantikan yang lama), dengan E-10.
pub async fn confirm_corporate_document(
    deps: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
    document_kind: &str,
    upload_slot_id: Uuid,
) -> Result<DocumentsOverviewView, CorporateError> {
    documents::confirm(deps, scope, route, document_kind, upload_slot_id).await
}

/// US-1902 AC3 (F1-T102b, TD-47 a): HR perusahaan Ditolak mengajukan ulang; status kembali "Menunggu
/// verifikasi" putaran berikutnya dan pengajuan masuk antrean lagi. Dokumen wajib lengkap (`3115`);
/// perusahaan Menunggu verifikasi `3005`, Aktif `3112`. E-10 `corporate_verification_resubmitted`.
pub async fn resubmit_corporate_verification(
    deps: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
) -> Result<DocumentsOverviewView, CorporateError> {
    documents::resubmit(deps, scope, route).await
}

/// CR-036 (Q20 = A, KEPUTUSAN-410): HR perusahaan Ditolak mengoreksi data perusahaannya sekaligus mengajukan
/// ulang (satu aksi, satu transaksi). Validasi sama dengan pendaftaran (422 per field); aturan status, dokumen,
/// dan batas laju sama dengan [`resubmit_corporate_verification`]. E-10 `corporate_client_data_corrected`
/// (nama field yang berubah saja) + `corporate_verification_resubmitted`.
pub async fn correct_and_resubmit_corporate_verification(
    deps: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
    input: &CompanyCorrectionInput,
) -> Result<DocumentsOverviewView, CorporateError> {
    documents::correct_and_resubmit(deps, scope, route, input).await
}

/// URL unduh berumur pendek untuk dokumen aktif `document_kind` perusahaan pemanggil (E-12 dulu).
pub async fn corporate_document_download_url(
    deps: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
    document_kind: &str,
) -> Result<DownloadTicket, CorporateError> {
    documents::download_url(deps, scope, route, document_kind).await
}

/// US-1903 AC1-AC4 (F1-T105): Verifikator membuat perusahaan langsung Aktif dan mengundang HR pertama
/// (akun `pending_provisioning` + niat penyediaan; email aktivasi dikirim worker IdP, ADR-030). NIB atau
/// email HR ganda = `409` tanpa efek, tercatat E-10 hasil gagal.
pub async fn create_corporate_client_by_admin(
    deps: &CorporateVerification<'_>,
    principal: &Principal,
    route: &str,
    input: &NewCorporateClientInput,
) -> Result<CreatedCorporateClientView, CorporateError> {
    admin_create::create(deps, principal, route, input).await
}

/// US-1901 AC1, AC3-AC7 (F1-T101): mendaftarkan perusahaan mandiri tanpa login. NIB yang sudah dipakai perusahaan
/// lain diproses sama dengan NIB baru (CR-035); email yang sudah terdaftar `Ok(())` tanpa efek data, hanya audit
/// gagal (jawaban seragam, KEPUTUSAN-324).
pub async fn register_corporate_client(
    deps: &RegistrationDeps<'_>,
    input: &NewCorporateRegistration,
) -> Result<(), CorporateError> {
    registration::register(deps, input).await
}

/// Teks persetujuan HR yang berlaku untuk layar pendaftaran (US-1901 AC1, US-104 AC1), tanpa login. Teks
/// draf ditolak sebagai tidak tersedia bila `drafts` = `Reject` (production, KEPUTUSAN-289).
pub async fn corporate_registration_consent_text(
    pool: &PgPool,
    clock: &dyn Clock,
    drafts: crate::modules::privacy::api::DraftPolicy,
) -> Result<crate::modules::privacy::api::ActiveConsentText, CorporateError> {
    use crate::modules::privacy::api::{ConsentType, PrivacyError, active_consent_text};
    match active_consent_text(pool, clock, ConsentType::CorporateHrRegistration, drafts).await {
        Ok(Some(t)) => Ok(t),
        Ok(None) => {
            tracing::error!("corporate_consent_text_missing");
            Err(CorporateError::Database)
        }
        Err(PrivacyError::Internal(w)) => Err(CorporateError::Internal(w)),
        Err(_) => Err(CorporateError::Database),
    }
}
