//! Security log (ADR-010, KEPUTUSAN-124, coding-standards §4.3).
//!
//! Kejadian dipancarkan lewat satu fungsi per jenis. Parameter hanya ID, pola rute, dan alasan
//! dari daftar tertutup (`&'static str`), tidak ada teks bebas, sehingga isinya tunduk pada daftar tolak
//! yang sama dengan application log. Layer ([`crate::log`]) merutekan target [`SECURITY_TARGET`] ke
//! sink security dengan `log_stream = "security"`; field `log_stream` dari kode lain dibuang.
//!
//! Jenis yang belum punya fungsi (penguncian akun, kegagalan MFA, log audit penyedia cloud) ditambahkan
//! oleh task pemilik fiturnya dengan pola yang sama. Percobaan ubah/hapus audit lewat API: F1-T68. Relay dan verifikasi
//! rantai audit: F1-T24/F1-T25. Event Keycloak yang diambil worker dan kegagalan/keterlambatan
//! pengambilannya: F1-T34.

use foundation::Uuid;
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::{info, warn};

/// Target tracing khusus security log. Dipakai layer untuk memilih aliran.
pub const SECURITY_TARGET: &str = "ruang_sehat::security";

/// Alasan login gagal (daftar tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginFailure {
    /// Kredensial salah.
    BadCredentials,
    /// Akun terkunci.
    AccountLocked,
    /// Kode MFA salah.
    MfaFailed,
}

impl LoginFailure {
    fn as_str(self) -> &'static str {
        match self {
            Self::BadCredentials => "bad_credentials",
            Self::AccountLocked => "account_locked",
            Self::MfaFailed => "mfa_failed",
        }
    }
}

/// Alasan akses ditolak (daftar tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessDenial {
    /// Peran tidak berhak.
    RoleNotAllowed,
    /// Percobaan mengganti ID ke milik pihak lain.
    ForeignResourceId,
    /// Token sah dari realm yang tidak diterima endpoint (mis. token HR realm `korporat` ke `/backoffice`;
    /// US-1902 AC5, TD-37). Akun belum di-resolve, sehingga `account_id` kosong.
    RealmNotAccepted,
}

impl AccessDenial {
    fn as_str(self) -> &'static str {
        match self {
            Self::RoleNotAllowed => "role_not_allowed",
            Self::ForeignResourceId => "foreign_resource_id",
            Self::RealmNotAccepted => "realm_not_accepted",
        }
    }
}

fn opt(id: Option<Uuid>) -> String {
    id.map(|u| u.hyphenated().to_string()).unwrap_or_default()
}

/// Login gagal. `account_id` kosong bila akun tidak dikenal.
pub fn login_failed(account_id: Option<Uuid>, reason: LoginFailure) {
    warn!(target: SECURITY_TARGET, event_type = "login_failed", account_id = %opt(account_id), reason = reason.as_str(), "security_event");
}

/// Akses ditolak, termasuk percobaan ganti ID. `route` harus pola rute, bukan URL berisi ID.
pub fn access_denied(account_id: Option<Uuid>, route: &str, reason: AccessDenial) {
    warn!(target: SECURITY_TARGET, event_type = "access_denied", account_id = %opt(account_id), route = route, reason = reason.as_str(), "security_event");
}

/// Permintaan mengubah atau menghapus audit log lewat API (US-1504 AC2; ADR-009: permintaan semacam itu
/// ditolak dan dicatat sebagai kejadian keamanan; F1-T68). Tidak ada endpoint ubah/hapus audit, sehingga
/// permintaan itu selalu ditolak. `method` dari daftar tertutup (`POST`, `PUT`, `PATCH`, `DELETE`); `route`
/// = pola rute terdaftar, atau `unmatched` bila tidak ada rute (URL mentah tidak pernah dicatat);
/// `authenticated` = token sah atau tidak; `account_id` kosong bila tanpa token atau akun tidak dikenal.
pub fn audit_modification_attempt(
    account_id: Option<Uuid>,
    method: &'static str,
    route: &str,
    authenticated: bool,
) {
    warn!(target: SECURITY_TARGET, event_type = "audit_modification_attempt", account_id = %opt(account_id), method = method, route = route, authenticated = authenticated, "security_event");
}

/// Batas laju terlampaui.
pub fn rate_limited(account_id: Option<Uuid>, route: &str) {
    warn!(target: SECURITY_TARGET, event_type = "rate_limited", account_id = %opt(account_id), route = route, "security_event");
}

/// Anggaran batas laju GLOBAL sebuah rute publik terlampaui (seluruh sumber): endpoint menolak semua orang sampai
/// jendela berganti. Dicatat sekali per jendela; tanda kemungkinan serangan terdistribusi atau anggaran terlalu kecil
/// (review keamanan S2 F1-T50).
pub fn rate_limit_global_exceeded(route: &str) {
    warn!(target: SECURITY_TARGET, event_type = "rate_limit_global_exceeded", route = route, "security_event");
}

/// Tanda tangan webhook rekanan tidak valid.
pub fn webhook_signature_invalid(partner_id: Option<Uuid>, route: &str) {
    warn!(target: SECURITY_TARGET, event_type = "webhook_signature_invalid", partner_id = %opt(partner_id), route = route, "security_event");
}

/// Anomali webhook masuk yang tanda tangannya sah (daftar tertutup; US-802).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookAnomaly {
    /// Stempel waktu di luar jendela kesegaran (kemungkinan putar ulang atau kirim ulang manual).
    StaleTimestamp,
    /// Stempel waktu bukan RFC 3339.
    MalformedTimestamp,
    /// ID kejadian sama dengan isi berbeda (kemungkinan rahasia bocor).
    ContentConflict,
    /// Sebagian atau seluruh isi tidak terbaca.
    UnreadableContent,
    /// Notifikasi pembayaran berhasil ber-tanda-tangan sah, tetapi cek status ke penyedia tidak membenarkannya
    /// (status lain atau nominal berbeda; kemungkinan rahasia bocor atau kiriman tidak wajar; ADR-033 butir 10).
    StatusCheckMismatch,
}

impl WebhookAnomaly {
    fn as_str(self) -> &'static str {
        match self {
            Self::StaleTimestamp => "stale_timestamp",
            Self::MalformedTimestamp => "malformed_timestamp",
            Self::ContentConflict => "content_conflict",
            Self::UnreadableContent => "unreadable_content",
            Self::StatusCheckMismatch => "status_check_mismatch",
        }
    }
}

/// Webhook masuk bertanda tangan sah tetapi anomali.
pub fn webhook_anomaly(route: &str, reason: WebhookAnomaly) {
    warn!(target: SECURITY_TARGET, event_type = "webhook_anomaly", route = route, reason = reason.as_str(), "security_event");
}

/// Kredensial klien rekanan tidak valid.
pub fn partner_credential_invalid(partner_id: Option<Uuid>, route: &str) {
    warn!(target: SECURITY_TARGET, event_type = "partner_credential_invalid", partner_id = %opt(partner_id), route = route, "security_event");
}

/// Relay audit terlambat atau gagal.
pub fn audit_relay_delayed(lag_seconds: u64) {
    warn!(target: SECURITY_TARGET, event_type = "audit_relay_delayed", lag_seconds = lag_seconds, "security_event");
}

/// Tahap kegagalan relay audit (daftar tertutup; F1-T24).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditRelayFailure {
    /// Membaca atau menghapus `audit_outbox` gagal.
    Outbox,
    /// Payload outbox tidak dapat dipetakan ke kolom `audit_event` (relay berhenti di event ini).
    InvalidPayload,
    /// `seq` sudah dipakai: relay lain menulis rantai bersamaan; batch dibatalkan (KEPUTUSAN-284).
    SeqConflict,
    /// Penulisan ke database audit gagal; batch dibatalkan, event tetap di outbox.
    AuditStore,
    /// Koneksi atau kunci relay hilang.
    Connection,
    /// Jangkar kepala rantai tidak dapat ditulis (F1-T25).
    Anchor,
}

impl AuditRelayFailure {
    fn as_str(self) -> &'static str {
        match self {
            Self::Outbox => "outbox",
            Self::InvalidPayload => "invalid_payload",
            Self::SeqConflict => "seq_conflict",
            Self::AuditStore => "audit_store",
            Self::Connection => "connection",
            Self::Anchor => "anchor",
        }
    }
}

/// Relay audit gagal memproses batch; event tetap di outbox dan dicoba ulang (ADR-009 butir 3).
/// `event_id` hanya untuk payload tidak valid (ID event, bukan data pribadi).
pub fn audit_relay_failed(stage: AuditRelayFailure, event_id: Option<Uuid>) {
    warn!(target: SECURITY_TARGET, event_type = "audit_relay_failed", stage = stage.as_str(), event_id = %opt(event_id), "security_event");
}

/// Kepala rantai audit dijangkarkan (ADR-009 butir 5: "ke WORM dan ke security log"). `event_hash_hex`
/// = SHA-256 kepala rantai dalam heksadesimal (bukan data pribadi).
pub fn audit_chain_anchored(seq: i64, event_hash_hex: &str) {
    info!(target: SECURITY_TARGET, event_type = "audit_chain_anchored", seq = seq, event_hash = event_hash_hex, "security_event");
}

/// Alasan ketidakcocokan rantai audit (daftar tertutup; F1-T25, klarifikasi T-22).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditChainMismatch {
    /// `seq` yang diharapkan tidak ada (event dihapus dari tengah rantai).
    SeqGap,
    /// `seq` muncul lebih dari sekali (event disisipkan).
    SeqDuplicate,
    /// `prev_hash` tidak sama dengan hash event sebelumnya.
    PrevHash,
    /// `event_hash` tidak sama dengan hasil hitung ulang (isi event diubah).
    EventHash,
    /// `canonical_version` tidak dikenal atau bentuk kanonis tidak dapat dibentuk.
    CanonicalVersion,
    /// Hasil hitung ulang di `seq` terjangkar berbeda dengan jangkar (rantai ditulis ulang).
    AnchorHash,
    /// Jangkar menunjuk `seq` di atas ujung rantai (ujung rantai dipotong).
    AnchorBeyondChain,
    /// `audit_event_key` memuat `seq` di atas ujung rantai (event ujung dihapus).
    KeyBeyondChain,
    /// Baris `audit_event_subject` milik event ini dengan `recorded_at` berbeda (subjek dipindah/disisipkan).
    SubjectRecordedAt,
    /// Baris `audit_event_subject` tanpa event (yatim).
    SubjectOrphan,
}

impl AuditChainMismatch {
    fn as_str(self) -> &'static str {
        match self {
            Self::SeqGap => "seq_gap",
            Self::SeqDuplicate => "seq_duplicate",
            Self::PrevHash => "prev_hash",
            Self::EventHash => "event_hash",
            Self::CanonicalVersion => "canonical_version",
            Self::AnchorHash => "anchor_hash",
            Self::AnchorBeyondChain => "anchor_beyond_chain",
            Self::KeyBeyondChain => "key_beyond_chain",
            Self::SubjectRecordedAt => "subject_recorded_at",
            Self::SubjectOrphan => "subject_orphan",
        }
    }
}

/// Verifikasi rantai audit menemukan ketidakcocokan (ADR-009 butir 5, US-1504 AC3).
pub fn audit_chain_mismatch(first_mismatch_seq: i64, reason: AuditChainMismatch) {
    warn!(target: SECURITY_TARGET, event_type = "audit_chain_mismatch", first_mismatch_seq = first_mismatch_seq, reason = reason.as_str(), "security_event");
}

/// Tahap kegagalan verifikasi rantai (daftar tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditVerifyFailure {
    /// Jangkar WORM tidak dapat dibaca.
    AnchorStore,
    /// Database audit tidak dapat dibaca (koneksi, hak, kunci).
    Database,
    /// Hasil verifikasi tidak dapat ditulis ke `audit_chain_verification`.
    RecordResult,
    /// Katalog partisi tidak dapat dibaca.
    PartitionCheck,
}

impl AuditVerifyFailure {
    fn as_str(self) -> &'static str {
        match self {
            Self::AnchorStore => "anchor_store",
            Self::Database => "database",
            Self::RecordResult => "record_result",
            Self::PartitionCheck => "partition_check",
        }
    }
}

/// Verifikasi rantai audit tidak dapat diselesaikan.
pub fn audit_chain_verification_failed(stage: AuditVerifyFailure) {
    warn!(target: SECURITY_TARGET, event_type = "audit_chain_verification_failed", stage = stage.as_str(), "security_event");
}

/// Partisi `audit_event` masa depan kurang dari 6 bulan, atau bulan berjalan tidak tercakup (skema fisik
/// §6.2 butir 2, TD-12). Tanpa partisi, relay berhenti dan event tertahan di outbox.
pub fn audit_partition_runway_low(future_partitions: u32, current_covered: bool) {
    warn!(target: SECURITY_TARGET, event_type = "audit_partition_runway_low", future_partitions = future_partitions, current_covered = current_covered, "security_event");
}

/// Tahap kegagalan penulisan event audit (daftar tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditWriteFailure {
    /// Event ditolak pustaka audit (field wajib, daftar izin, masking).
    InvalidEvent,
    /// Penulisan ke `audit_outbox` gagal di database.
    StoreError,
    /// Aksi bisnis mengakhiri transaksi teraudit (SQL kendali transaksi mentah).
    TransactionEscaped,
}

impl AuditWriteFailure {
    fn as_str(self) -> &'static str {
        match self {
            Self::InvalidEvent => "invalid_event",
            Self::StoreError => "store_error",
            Self::TransactionEscaped => "transaction_escaped",
        }
    }
}

/// Relay email membuang pesan karena batas laju per penerima tercapai (ADR-026 butir 4; review keamanan F1-T36):
/// dasar peringatan atas kemungkinan penahanan email korban. Hanya ID korelasi relay; tanpa alamat.
pub fn email_recipient_rate_dropped(correlation_id: Uuid) {
    warn!(target: SECURITY_TARGET, event_type = "email_recipient_rate_dropped", relay_correlation_id = %correlation_id.hyphenated(), "security_event");
}

/// Permintaan tantangan faktor kedua di relay (A32-T3, ADR-032 butir 3). Semua teks dari daftar tertutup; tanpa
/// kode, nomor, atau ID akun. Relay hanya dipanggil sesudah password benar, jadi `outcome=rate_limited` dengan
/// `purpose=login` adalah dasar peringatan "password bocor" (KEPUTUSAN-758, docs/05-stack.md §4.3).
pub fn mfa_challenge(
    purpose: &'static str,
    outcome: &'static str,
    latency_ms: u64,
    correlation_id: Uuid,
) {
    let id = correlation_id.hyphenated().to_string();
    if matches!(outcome, "issued" | "replayed") {
        info!(target: SECURITY_TARGET, event_type = "mfa_challenge", purpose = purpose, outcome = outcome, latency_ms = latency_ms, relay_correlation_id = %id, "security_event");
    } else {
        warn!(target: SECURITY_TARGET, event_type = "mfa_challenge", purpose = purpose, outcome = outcome, latency_ms = latency_ms, relay_correlation_id = %id, "security_event");
    }
}

/// Ringkasan permintaan ke relay kode masuk tanpa token yang sah: `count` permintaan dalam selang `interval_s`
/// detik. Satu baris per selang, bukan per permintaan, agar log tidak dapat dibanjiri sebelum autentikasi (temuan
/// S2 review keamanan d3ae443). Tanpa alamat, header, atau isi permintaan.
pub fn mfa_challenge_unauthorized(count: u64, interval_s: u64) {
    warn!(target: SECURITY_TARGET, event_type = "mfa_challenge", purpose = "none", outcome = "unauthorized", count = count, interval_s = interval_s, "security_event");
}

/// Tantangan reverse OTP (ADR-037): tujuan, kelas hasil, dan sumber pesan masuk, semuanya daftar tertutup. Tanpa
/// token, nomor, atau badan permintaan.
pub fn mfa_reverse_challenge(
    purpose: &'static str,
    outcome: &'static str,
    inbound: &'static str,
    correlation_id: Uuid,
) {
    let id = correlation_id.hyphenated().to_string();
    if outcome == "issued" {
        info!(target: SECURITY_TARGET, event_type = "mfa_reverse_challenge", purpose = purpose, outcome = outcome, inbound = inbound, relay_correlation_id = %id, "security_event");
    } else {
        warn!(target: SECURITY_TARGET, event_type = "mfa_reverse_challenge", purpose = purpose, outcome = outcome, inbound = inbound, relay_correlation_id = %id, "security_event");
    }
}

/// Pemeriksaan status tantangan reverse oleh Keycloak (ADR-037): kelas jawaban (daftar tertutup). `mismatch`
/// (pesan dari nomor lain) dicatat sebagai peringatan.
pub fn mfa_reverse_status(outcome: &'static str, correlation_id: Uuid) {
    let id = correlation_id.hyphenated().to_string();
    if matches!(outcome, "pending" | "verified" | "expired" | "superseded") {
        info!(target: SECURITY_TARGET, event_type = "mfa_reverse_status", outcome = outcome, relay_correlation_id = %id, "security_event");
    } else {
        warn!(target: SECURITY_TARGET, event_type = "mfa_reverse_status", outcome = outcome, relay_correlation_id = %id, "security_event");
    }
}

/// Satu pesan masuk reverse OTP diproses (ADR-037 butir 5): sumber (`simulator`) dan kelas hasil (daftar tertutup).
/// Tanpa isi pesan, token, nomor pengirim, atau ID pesan penyedia.
pub fn mfa_reverse_inbound(source: &'static str, outcome: &'static str, correlation_id: Uuid) {
    let id = correlation_id.hyphenated().to_string();
    if outcome == "verified" {
        info!(target: SECURITY_TARGET, event_type = "mfa_reverse_inbound", source = source, outcome = outcome, relay_correlation_id = %id, "security_event");
    } else {
        warn!(target: SECURITY_TARGET, event_type = "mfa_reverse_inbound", source = source, outcome = outcome, relay_correlation_id = %id, "security_event");
    }
}

/// Ringkasan listener webhook publik WhatsApp Cloud API (ADR-037 butir 8a, TD-785): `count` kejadian kelas `outcome`
/// (daftar tertutup: `unauthorized`, `too_large`, `rate_limited`, `not_found`, `subscribe_failed`, `subscribe_ok`,
/// `body_timeout`)
/// dalam selang `interval_s` detik. Satu baris per kelas per selang, bukan per permintaan, karena kejadian ini terjadi
/// sebelum tanda tangan terbukti. Tanpa alamat, header, query, atau isi permintaan.
pub fn mfa_reverse_webhook(outcome: &'static str, count: u64, interval_s: u64) {
    if outcome == "subscribe_ok" {
        info!(target: SECURITY_TARGET, event_type = "mfa_reverse_webhook", outcome = outcome, count = count, interval_s = interval_s, "security_event");
    } else {
        warn!(target: SECURITY_TARGET, event_type = "mfa_reverse_webhook", outcome = outcome, count = count, interval_s = interval_s, "security_event");
    }
}

/// Relay menyala dengan pengirim `mode` (daftar tertutup). Kode tetap selalu dicatat sebagai peringatan (ADR-032
/// butir 4).
pub fn mfa_relay_started(mode: &'static str) {
    warn!(target: SECURITY_TARGET, event_type = "mfa_relay_started", mode = mode, "security_event");
}

/// Penghitung kegagalan pencatatan event audit sejak proses mulai (US-1501 AC3 Fase 1, KEPUTUSAN-197:
/// "menaikkan metrik penghitung"). Pengekspor metrik ke Prometheus belum ada (agen metrik
/// `[TIDAK DIKETAHUI]`, docs/05-stack.md §4); nilainya dibaca lewat [`audit_write_failures_total`].
static AUDIT_WRITE_FAILURES: AtomicU64 = AtomicU64::new(0);

/// Jumlah kegagalan pencatatan event audit di proses ini (monoton naik).
pub fn audit_write_failures_total() -> u64 {
    AUDIT_WRITE_FAILURES.load(Ordering::Relaxed)
}

/// Penulisan event audit gagal; aksi pemanggil dibatalkan (ADR-009 butir 2, klarifikasi T-21 US-1501 AC3).
/// Hanya kode event dan tahap kegagalan; isi event dan pesan galat database tidak dicatat. Setiap panggilan
/// = satu entri security log dan penghitung [`audit_write_failures_total`] naik satu.
pub fn audit_write_failed(event_code: &'static str, stage: AuditWriteFailure) {
    AUDIT_WRITE_FAILURES.fetch_add(1, Ordering::Relaxed);
    warn!(target: SECURITY_TARGET, event_type = "audit_write_failed", event_code = event_code, stage = stage.as_str(), "security_event");
}

/// Event autentikasi Keycloak (E-01–E-04) yang sudah ditulis ke `audit_outbox`, diteruskan juga ke
/// security log (ADR-011 butir 10; F1-T34). Semua parameter dari daftar tertutup pemetaan; email,
/// username, alamat IP, dan token tidak pernah masuk ke sini. `failure_reason` = kode alasan bila gagal.
pub fn idp_event(
    realm: &'static str,
    event_code: &'static str,
    action: &'static str,
    account_id: Option<Uuid>,
    failure_reason: Option<&'static str>,
) {
    match failure_reason {
        None => {
            info!(target: SECURITY_TARGET, event_type = "idp_event", realm = realm, event_code = event_code, action = action, account_id = %opt(account_id), outcome = "success", "security_event");
        }
        Some(reason) => {
            warn!(target: SECURITY_TARGET, event_type = "idp_event", realm = realm, event_code = event_code, action = action, account_id = %opt(account_id), outcome = "failure", reason = reason, "security_event");
        }
    }
}

/// Tahap kegagalan pengambil event Keycloak (daftar tertutup; F1-T34).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdpEventPullFailure {
    /// Admin REST Keycloak tidak tersedia, melewati batas waktu, atau menjawab status tak terduga.
    KeycloakUnavailable,
    /// Kredensial klien layanan pembaca event ditolak endpoint token.
    KeycloakAuth,
    /// Event dari Keycloak tidak valid; pengambilan realm itu berhenti di event ini (posisi tidak maju).
    InvalidEvent,
    /// Event ditolak pustaka audit atau `audit_outbox` gagal ditulis.
    AuditWrite,
    /// Database (posisi baca, tanda terima) atau koneksi kunci gagal.
    Database,
    /// Terlalu banyak event dalam satu milidetik untuk diselesaikan.
    TooManyEvents,
}

impl IdpEventPullFailure {
    fn as_str(self) -> &'static str {
        match self {
            Self::KeycloakUnavailable => "keycloak_unavailable",
            Self::KeycloakAuth => "keycloak_auth",
            Self::InvalidEvent => "invalid_event",
            Self::AuditWrite => "audit_write",
            Self::Database => "database",
            Self::TooManyEvents => "too_many_events",
        }
    }
}

/// Pengambilan event Keycloak satu realm gagal; posisi baca tidak maju dan dicoba lagi putaran berikutnya.
/// `realm` = nama realm, atau `-` untuk kegagalan sesi pengambil.
pub fn idp_event_pull_failed(realm: &'static str, stage: IdpEventPullFailure) {
    warn!(target: SECURITY_TARGET, event_type = "idp_event_pull_failed", realm = realm, stage = stage.as_str(), "security_event");
}

/// Pengambilan event Keycloak satu realm terlambat melewati ambang (ADR-011 butir 10: lebih dari 5 menit).
pub fn idp_event_pull_delayed(realm: &'static str, lag_seconds: u64) {
    warn!(target: SECURITY_TARGET, event_type = "idp_event_pull_delayed", realm = realm, lag_seconds = lag_seconds, "security_event");
}

/// Entri potret daftar sesi aktif (berisi alamat IP; DD A1.15) melewati ambang umur (TD-700: lebih dari 30 menit,
/// sedangkan umur pakainya 10 menit): penyapu worker IdP tidak berjalan atau gagal terus. `age_seconds` = umur entri
/// tertua; tanpa ID akun, ID sesi, atau alamat.
pub fn idp_session_list_stale(age_seconds: u64) {
    warn!(target: SECURITY_TARGET, event_type = "idp_session_list_stale", age_seconds = age_seconds, "security_event");
}

/// Proyeksi status tidak cocok dengan ledger status (ADR-008).
pub fn status_projection_mismatch(entity: &'static str, entity_id: Uuid) {
    warn!(target: SECURITY_TARGET, event_type = "status_projection_mismatch", entity = entity, entity_id = %entity_id.hyphenated(), "security_event");
}

/// Pengajuan nomor identitas ditahan karena ambang penolakan tercapai (US-106 AC4: "setiap penahanan
/// tercatat sebagai kejadian keamanan"; F1-T60). `scope` dari daftar tertutup: `account`,
/// `identity_number`, `ip`. Nomor identitas dan alamat IP tidak dicatat.
pub fn identity_submission_held(account_id: Option<Uuid>, scope: &'static str) {
    warn!(target: SECURITY_TARGET, event_type = "identity_submission_held", account_id = %opt(account_id), scope = scope, "security_event");
}

/// Penolakan pengajuan nomor identitas di seluruh sistem melewati ambang per jam (US-106 AC4: lebih dari 20
/// per jam memicu peringatan; F1-T60). Dipancarkan sekali per jam saat ambang terlewati.
pub fn identity_rejection_surge(rejections_this_hour: u64) {
    warn!(target: SECURITY_TARGET, event_type = "identity_rejection_surge", rejections_this_hour = rejections_this_hour, "security_event");
}

/// Hak akses seseorang berubah.
pub fn access_rights_changed(actor_id: Uuid, subject_id: Uuid) {
    warn!(target: SECURITY_TARGET, event_type = "access_rights_changed", actor_id = %actor_id.hyphenated(), subject_id = %subject_id.hyphenated(), "security_event");
}
