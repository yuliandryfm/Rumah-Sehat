//! Use case persetujuan berbagi ringkasan hasil oleh peserta tertaut (US-1913; ADR-028 butir 3, KEPUTUSAN-257).
//!
//! Urutan (gagal-tertutup):
//! 1. penautan pemanggil ke pesanan dibaca dari akun token (bukan dari permintaan): akun yang tidak menautkan peserta
//!    pesanan itu (pesanan tidak ada, milik perusahaan lain, undangan ditolak, akun pasien lain) = `404 3001` yang sama
//!    dan security log (AC3, KU-03); HR dan admin sudah ditolak kebijakan rute (`401`/`403`);
//!    Sesudahnya gerbang identitas (hanya untuk MEMBERI persetujuan; temuan keamanan B-1, AB-87): penerima layanan
//!    penautan pemanggil wajib berstatus identitas "Disetujui" (US-201) dengan nama dan tanggal lahir sama dengan
//!    snapshot peserta, aturan yang sama dengan rilis hasil lengkap (`participant_result::identity_match`). Belum
//!    terverifikasi atau tidak cocok = `404 3001` yang sama dengan langkah 1 (KU-03; tidak membedakan "bukan peserta"
//!    dari "identitas belum cocok"), tanpa bukti, dengan E-13 hasil gagal tanpa data pribadi (alasan berupa kode). Tidak
//!    cocok juga tercatat di security log. MENARIK tidak digerbang: mengurangi pembagian selalu aman dan peserta yang
//!    identitasnya kembali "Menunggu verifikasi" tetap dapat menarik. Pembacaan HR menghitung ulang gerbang yang sama
//!    (`result_summary::shared_rows`), jadi persetujuan lama dari akun yang tidak cocok tidak pernah dihormati;
//! 2. teks persetujuan jenis `corporate_result_sharing` yang berlaku dibaca lewat `privacy::api` (draf ditolak di
//!    production, KEPUTUSAN-289); versi yang dikirim klien harus versi itu, selain itu `409 3106` tanpa efek (AC2);
//! 3. satu transaksi beraudit: kunci penautan, baca bukti terakhir, lalu tulis bukti baru + E-13 hanya bila keputusan
//!    berubah atau versi teksnya berbeda. Keputusan yang sama atas versi yang sama tidak menulis apa pun (idempoten);
//!    menarik tanpa pernah memberi juga tanpa tulisan (bawaan sudah tidak berbagi, AC1).
//!
//! **Status untuk aplikasi (TD-2872, KEPUTUSAN-4003):** `GET` dan respons `PUT` membawa `identity_status`: `ready` bila
//! identitas penerima layanan penautan pemanggil "Disetujui" dan cocok dengan snapshot peserta, selain itu
//! `identity_verification_required`. Belum terverifikasi dan tidak cocok sama-sama `identity_verification_required`
//! (tidak ada oracle cocok/tidak, sama dengan `404` seragam saat memberi). `sharing` = keputusan terakhir memberi DAN
//! persetujuan itu dihormati pembacaan HR saat ini (`participant_result::consent_gate`: penautan tunggal milik
//! pemanggil dan identitas cocok, syarat yang sama dengan `result_summary::shared_rows`). Persetujuan yang tersimpan
//! tetapi tidak dihormati tetap tampil sebagai `decision: granted` (catatan apa yang diputuskan pasien) dengan
//! `sharing: false` (keadaan efektif); tidak ada data yang ditulis atau dibatalkan. Tanpa kode respons baru.
//!
//! Penarikan berlaku ke depan: baris lama tetap, status terkini = baris terbaru (AC2). Status terkini tidak menilai
//! apakah persetujuan atas versi teks lama tetap berlaku sesudah versi baru terbit: respons memuat versi keduanya
//! (`decided_text_version_id` dan teks berlaku) dan aturannya ditetapkan pemilik bersama L-18 [TIDAK DIKETAHUI].

use super::repo::{self, LinkRow, NewRecord};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::order::participant_result::{
    self as participant_result, ConsentGate, IdentityMatch, ParticipantResultError,
};
use crate::modules::privacy::api::{
    ActiveConsentText, ConsentType, DraftPolicy, PrivacyError, active_consent_text,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::Principal;
use foundation::{Clock, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use time::OffsetDateTime;

/// Pola rute (security log).
pub(super) const ROUTE: &str =
    "/patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent";

/// Objek E-13: satu bukti persetujuan berbagi; nilai yang boleh dicatat hanya kode aksinya.
pub(super) static SHARE_CONSENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_share_consent_record",
    &[FieldRule::value("action")],
);

/// Nama aksi audit.
pub(super) const ACTION_GRANTED: &str = "corporate_result_sharing_granted";
pub(super) const ACTION_WITHDRAWN: &str = "corporate_result_sharing_withdrawn";
/// Alasan E-13 hasil gagal: identitas penerima layanan penautan belum "Disetujui".
pub(super) const REFUSED_NOT_VERIFIED: &str = "identity_not_verified";
/// Alasan E-13 hasil gagal: identitas "Disetujui" tetapi nama atau tanggal lahir berbeda dari snapshot peserta.
pub(super) const REFUSED_MISMATCH: &str = "identity_mismatch";

/// Keputusan peserta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Decision {
    Granted,
    Withdrawn,
}

impl Decision {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Withdrawn => "withdrawn",
        }
    }

    const fn action_name(self) -> &'static str {
        match self {
            Self::Granted => ACTION_GRANTED,
            Self::Withdrawn => ACTION_WITHDRAWN,
        }
    }

    fn parse(v: &str) -> Option<Self> {
        match v {
            "granted" => Some(Self::Granted),
            "withdrawn" => Some(Self::Withdrawn),
            _ => None,
        }
    }
}

/// Keputusan terakhir yang tercatat.
pub(super) struct Decided {
    pub(super) decision: Decision,
    pub(super) text_version_id: Uuid,
    pub(super) at: OffsetDateTime,
}

/// Status identitas penautan pemanggil untuk aplikasi (TD-2872). Tidak membedakan "belum terverifikasi" dari "tidak
/// cocok" (KEPUTUSAN-4003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IdentityStatus {
    /// Identitas "Disetujui" dan cocok dengan snapshot peserta: persetujuan dapat diberikan.
    Ready,
    /// Belum terverifikasi, menunggu, ditolak, atau tidak cocok: arahkan pasien ke verifikasi identitas.
    VerificationRequired,
}

impl IdentityStatus {
    const fn of(m: IdentityMatch) -> Self {
        match m {
            IdentityMatch::Matched => Self::Ready,
            IdentityMatch::NotVerified | IdentityMatch::Mismatch => Self::VerificationRequired,
        }
    }
}

/// Keadaan persetujuan berbagi satu penautan beserta teks yang berlaku.
pub(super) struct ShareConsentView {
    pub(super) corporate_order_id: Uuid,
    pub(super) company_name: String,
    /// `None` = belum pernah memutuskan (tidak berbagi).
    pub(super) last: Option<Decided>,
    pub(super) text: ActiveConsentText,
    /// Status identitas penautan pemanggil (TD-2872).
    pub(super) identity_status: IdentityStatus,
    /// Persetujuan dari penautan pemanggil dihormati pembacaan HR saat ini (`participant_result::consent_gate`).
    pub(super) honoured: bool,
}

impl ShareConsentView {
    /// `true` hanya bila keputusan terakhir memberi persetujuan DAN persetujuan itu dihormati HR saat ini (TD-2872).
    pub(super) fn sharing(&self) -> bool {
        self.honoured
            && matches!(
                self.last,
                Some(Decided {
                    decision: Decision::Granted,
                    ..
                })
            )
    }
}

/// Dependensi use case.
pub(super) struct Deps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) drafts: DraftPolicy,
}

fn privacy_error(e: PrivacyError) -> CorporateError {
    match e {
        PrivacyError::Internal(w) => CorporateError::Internal(w),
        PrivacyError::RateLimited | PrivacyError::Unavailable => CorporateError::Database,
    }
}

fn audit_code(v: &str) -> Result<Code, CorporateError> {
    Code::new(v).map_err(|_| CorporateError::Internal("audit_code"))
}

fn decided(row: Option<repo::RecordRow>) -> Result<Option<Decided>, CorporateError> {
    row.map(|r| {
        Ok(Decided {
            decision: Decision::parse(&r.action)
                .ok_or(CorporateError::Internal("share_consent_action"))?,
            text_version_id: r.consent_text_version_id,
            at: r.created_at,
        })
    })
    .transpose()
}

/// Penautan pemanggil ke pesanan (langkah 1). Tidak tertaut = `404` seragam + security log.
async fn link(
    pool: &PgPool,
    principal: &Principal,
    corporate_order_id: Uuid,
) -> Result<LinkRow, CorporateError> {
    let mut conn = pool.acquire().await.map_err(|_| CorporateError::Database)?;
    let found = repo::link_of(&mut conn, principal.account_id(), corporate_order_id)
        .await
        .map_err(|_| CorporateError::Database)?;
    found.ok_or_else(|| {
        security::access_denied(
            Some(principal.account_id()),
            ROUTE,
            AccessDenial::ForeignResourceId,
        );
        CorporateError::NotFound
    })
}

/// Gerbang persetujuan penautan `l` (identitas dan penautan tunggal), dihitung ulang setiap pemanggilan.
async fn gate_of(deps: &Deps<'_>, l: &LinkRow) -> Result<ConsentGate, CorporateError> {
    let mut conn = deps
        .pool
        .acquire()
        .await
        .map_err(|_| CorporateError::Database)?;
    participant_result::consent_gate(
        &mut conn,
        l.corporate_client_id,
        l.corporate_order_id,
        l.corporate_participant_id,
        l.care_recipient_id,
    )
    .await
    .map_err(|e| match e {
        ParticipantResultError::Unavailable => CorporateError::Database,
        ParticipantResultError::Internal(w) => CorporateError::Internal(w),
    })
}

/// Teks persetujuan berbagi yang berlaku (langkah 2). Tidak ada versi berlaku = `503` (konfigurasi, bukan masukan).
async fn current_text(deps: &Deps<'_>) -> Result<ActiveConsentText, CorporateError> {
    active_consent_text(
        deps.pool,
        deps.clock,
        ConsentType::CorporateResultSharing,
        deps.drafts,
    )
    .await
    .map_err(privacy_error)?
    .ok_or_else(|| {
        tracing::error!("corporate_share_consent_text_missing");
        CorporateError::Database
    })
}

/// Keadaan persetujuan berbagi untuk pesanan `corporate_order_id` milik penautan pemanggil (AC1). Tanpa efek dan tanpa
/// event audit: pemanggil membaca keputusannya sendiri.
pub(super) async fn view(
    deps: &Deps<'_>,
    principal: &Principal,
    corporate_order_id: Uuid,
) -> Result<ShareConsentView, CorporateError> {
    let l = link(deps.pool, principal, corporate_order_id).await?;
    let gate = gate_of(deps, &l).await?;
    let text = current_text(deps).await?;
    let mut conn = deps
        .pool
        .acquire()
        .await
        .map_err(|_| CorporateError::Database)?;
    let last = decided(
        repo::latest(&mut conn, l.invitation_id)
            .await
            .map_err(|_| CorporateError::Database)?,
    )?;
    Ok(ShareConsentView {
        corporate_order_id: l.corporate_order_id,
        company_name: l.company_name,
        last,
        text,
        identity_status: IdentityStatus::of(gate.identity),
        honoured: gate.honoured,
    })
}

fn context(principal: &Principal) -> AuditContext {
    let mut source = Source::component(SourceComponent::PatientApp);
    if let Some(ip) = principal.client_ip() {
        source = source.ip(ip);
    }
    AuditContext::new(principal.correlation_id(), source)
}

fn event(
    actor: Actor,
    ctx: &AuditContext,
    l: &LinkRow,
    record_id: Uuid,
    previous: Option<Decision>,
    decision: Decision,
) -> Result<AuditEvent, CorporateError> {
    let value =
        |d: Decision| Value::code(d.as_str()).map_err(|_| CorporateError::Internal("audit_value"));
    Ok(AuditEvent::new(
        EventCode::E13,
        audit_code(decision.action_name())?,
        actor,
        ObjectRef::with_uuid(&SHARE_CONSENT_POLICY, record_id),
    )
    .tenant(l.corporate_client_id)
    .subject(Subject::corporate_participant(l.corporate_participant_id))
    .subject(Subject::care_recipient(l.care_recipient_id))
    .outcome(Outcome::success())
    .context(ctx)
    .change(FieldChange::new(
        "action",
        previous.map(value).transpose()?,
        Some(value(decision)?),
    )))
}

/// E-13 hasil gagal untuk pemberian persetujuan yang ditolak gerbang identitas. Objek = ID percobaan baru (tidak ada
/// bukti yang ditulis); subjek = peserta dan penerima layanan (ID, bukan nama atau tanggal lahir); alasan berupa kode.
/// Gagal mencatat hanya di log: jawaban tetap `404` seragam.
async fn record_refusal(deps: &Deps<'_>, principal: &Principal, l: &LinkRow, reason: &'static str) {
    let build = || -> Result<AuditEvent, CorporateError> {
        Ok(AuditEvent::new(
            EventCode::E13,
            audit_code(ACTION_GRANTED)?,
            Actor::account(
                principal.account_id(),
                audit_code(principal.account_type().as_str())?,
                Vec::new(),
            ),
            ObjectRef::with_uuid(&SHARE_CONSENT_POLICY, new_id()),
        )
        .tenant(l.corporate_client_id)
        .subject(Subject::corporate_participant(l.corporate_participant_id))
        .subject(Subject::care_recipient(l.care_recipient_id))
        .outcome(Outcome::failure(audit_code(reason)?))
        .context(&context(principal)))
    };
    let Ok(ev) = build() else {
        tracing::error!(reason, "corporate_share_consent_refusal_audit_failed");
        return;
    };
    let written = in_audited_tx(deps.pool, deps.clock, move |_conn| {
        Box::pin(async move { Ok::<_, std::convert::Infallible>(((), vec![ev])) })
    })
    .await;
    if written.is_err() {
        tracing::error!(reason, "corporate_share_consent_refusal_audit_failed");
    }
}

/// Gerbang identitas sebelum memberi persetujuan (langkah 1, gerbang identitas). Lihat dokumentasi modul.
async fn require_matching_identity(
    deps: &Deps<'_>,
    principal: &Principal,
    l: &LinkRow,
    identity: IdentityMatch,
) -> Result<(), CorporateError> {
    let reason = match identity {
        IdentityMatch::Matched => return Ok(()),
        IdentityMatch::NotVerified => REFUSED_NOT_VERIFIED,
        IdentityMatch::Mismatch => {
            security::access_denied(
                Some(principal.account_id()),
                ROUTE,
                AccessDenial::ForeignResourceId,
            );
            REFUSED_MISMATCH
        }
    };
    record_refusal(deps, principal, l, reason).await;
    tracing::info!(reason, "corporate_share_consent_identity_refused");
    Err(CorporateError::NotFound)
}

/// Hasil langkah transaksi yang tidak di-commit: keputusan tidak berubah (tanpa tulisan) atau gagal.
enum Step {
    Unchanged(Option<Decided>),
    Failed(CorporateError),
}

impl From<CorporateError> for Step {
    fn from(e: CorporateError) -> Self {
        Self::Failed(e)
    }
}

/// Memberi atau menarik persetujuan berbagi (AC2). Lihat dokumentasi modul.
pub(super) async fn decide(
    deps: &Deps<'_>,
    principal: &Principal,
    corporate_order_id: Uuid,
    text_version_id: Uuid,
    decision: Decision,
) -> Result<ShareConsentView, CorporateError> {
    let l = link(deps.pool, principal, corporate_order_id).await?;
    // Gerbang dihitung sekali: syarat memberi (identitas) dan status respons (TD-2872). Menarik tidak digerbang.
    let gate = gate_of(deps, &l).await?;
    if decision == Decision::Granted {
        require_matching_identity(deps, principal, &l, gate.identity).await?;
    }
    let text = current_text(deps).await?;
    if text.version_id != text_version_id {
        return Err(CorporateError::ConsentOutdated);
    }
    let actor = Actor::account(
        principal.account_id(),
        audit_code(principal.account_type().as_str())?,
        Vec::new(),
    );
    let ctx = context(principal);
    let correlation_id = principal.correlation_id().as_uuid();
    let invitation_id = l.invitation_id;
    let link_row = LinkRow {
        invitation_id: l.invitation_id,
        corporate_client_id: l.corporate_client_id,
        corporate_order_id: l.corporate_order_id,
        corporate_participant_id: l.corporate_participant_id,
        care_recipient_id: l.care_recipient_id,
        company_name: String::new(),
    };
    let result = in_audited_tx(deps.pool, deps.clock, move |conn| {
        Box::pin(async move {
            // Kunci penautan: keputusan serentak berurutan, dan bukti terakhir dibaca sesudah keputusan pendahulunya.
            let status = repo::lock_link(&mut *conn, invitation_id)
                .await
                .map_err(|_| CorporateError::Database)?;
            if status.as_deref() != Some("accepted") {
                // Penautan final tidak berubah (US-1908); selain `accepted` = data rusak.
                return Err(CorporateError::Internal("share_consent_link_state").into());
            }
            let last = decided(
                repo::latest(&mut *conn, invitation_id)
                    .await
                    .map_err(|_| CorporateError::Database)?,
            )?;
            let unchanged = match &last {
                None => decision == Decision::Withdrawn,
                Some(d) => d.decision == decision && d.text_version_id == text_version_id,
            };
            if unchanged {
                // Transaksi beraudit menolak nol event; tanpa perubahan = batalkan transaksi (tidak ada yang ditulis).
                return Err(Step::Unchanged(last));
            }
            let id = new_id();
            let at = repo::insert(
                &mut *conn,
                &NewRecord {
                    id,
                    corporate_client_id: link_row.corporate_client_id,
                    corporate_order_id: link_row.corporate_order_id,
                    corporate_participant_id: link_row.corporate_participant_id,
                    invitation_id,
                    consent_text_version_id: text_version_id,
                    action: decision.as_str(),
                    correlation_id,
                },
            )
            .await
            .map_err(|_| CorporateError::Database)?;
            let ev = event(
                actor,
                &ctx,
                &link_row,
                id,
                last.as_ref().map(|d| d.decision),
                decision,
            )?;
            Ok((
                Some(Decided {
                    decision,
                    text_version_id,
                    at,
                }),
                vec![ev],
            ))
        })
    })
    .await;
    let last = match result {
        Ok(last) => last,
        Err(AuditedTxError::Work(Step::Unchanged(last))) => last,
        Err(AuditedTxError::Work(Step::Failed(e))) => return Err(e),
        Err(AuditedTxError::Audit(_)) => return Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => return Err(CorporateError::Database),
    };
    tracing::info!(
        corporate_order_id = %l.corporate_order_id,
        decision = decision.as_str(),
        "corporate_share_consent_decided"
    );
    Ok(ShareConsentView {
        corporate_order_id: l.corporate_order_id,
        company_name: l.company_name,
        last,
        text,
        identity_status: IdentityStatus::of(gate.identity),
        honoured: gate.honoured,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_and_actions_are_valid() {
        assert!(SHARE_CONSENT_POLICY.validate().is_ok());
        for a in [
            ACTION_GRANTED,
            ACTION_WITHDRAWN,
            REFUSED_NOT_VERIFIED,
            REFUSED_MISMATCH,
        ] {
            assert!(Code::new(a).is_ok(), "{a}");
        }
        for d in [Decision::Granted, Decision::Withdrawn] {
            assert_eq!(Decision::parse(d.as_str()), Some(d));
        }
        assert_eq!(Decision::parse("shared"), None);
    }

    // trace: TD-2872, KEPUTUSAN-4003 (tanpa oracle: belum terverifikasi dan tidak cocok satu status), US-1913 AC3b
    #[test]
    fn unverified_and_mismatched_share_one_identity_status() {
        assert_eq!(
            IdentityStatus::of(IdentityMatch::NotVerified),
            IdentityStatus::of(IdentityMatch::Mismatch)
        );
        assert_eq!(
            IdentityStatus::of(IdentityMatch::Matched),
            IdentityStatus::Ready
        );
        assert_ne!(
            IdentityStatus::of(IdentityMatch::Mismatch),
            IdentityStatus::Ready
        );
    }
}
