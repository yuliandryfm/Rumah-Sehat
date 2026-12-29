//! Klien Admin REST pengguna Keycloak untuk worker IdP (ADR-030 butir 1-3, 6). Satu-satunya pemegang kredensial
//! klien `manage-users` realm yang disediakan worker; hanya boleh dirakit di subcommand `worker` dan modul
//! worker IdP (arch-check `idp-admin-client`).
//!
//! Permukaan sengaja sempit: tipe ini hanya menyediakan operasi daftar tertutup ADR-030 butir 3 (buat pengguna
//! tanpa kredensial dengan atribut `rs_intent_id`, cari menurut atribut, baca keadaan pengguna, kirim email aksi,
//! nonaktifkan, akhiri sesi, hapus) ditambah metode reset faktor WhatsApp amandemen ADR-030 2026-12-05 (A32-T14 B4,
//! rancangan A32-T14 §2.5): baca representasi utuh, PUT atribut daftar izin (tanpa `enabled`/email/username/nama),
//! baca dan hapus kredensial menurut ID, baca sesi, baca status brute force. Reset password, ubah
//! email/username, pemetaan peran, grup, dan impersonation tidak punya metode. Bentuk panggilan reset dibekukan
//! `infra/keycloak/test/kontrak-reset-wa.json` (KEPUTUSAN-992).
//!
//! Endpoint (kode sumber `UserResource` Keycloak 26.8.2, SRC-672, dan `UsersResource.getUsers`, SRC-852; pencarian
//! atribut `q=<nama>:<nilai>` dan `briefRepresentation=false` mengembalikan `attributes`, diamati
//! `scripts/keycloak-check.sh` langkah pekerja IdP):
//! - `POST /admin/realms/{realm}/users` → 201 + `Location`; 409 bila username/email sudah ada.
//! - `GET /admin/realms/{realm}/users?q=rs_intent_id:<id>&briefRepresentation=false&max=2`.
//! - `GET /admin/realms/{realm}/users/{id}` dan `GET .../users/{id}/credentials` (hanya `type` dibaca).
//! - `PUT .../users/{id}/execute-actions-email?lifespan=<detik>` (204).
//! - `PUT .../users/{id}` `{"enabled":false}` (204), `POST .../users/{id}/logout` (204), `DELETE .../users/{id}`.
//!
//! - Reset (SRC-1721 `UserResource` 26.8.2): `PUT .../users/{id}` `{"attributes":..,"requiredActions":[]}` (204),
//!   `GET .../users/{id}/sessions` (200, hanya `id` dibaca), `DELETE .../users/{id}/credentials/{credentialId}`
//!   (204); SRC-1724 `AttackDetectionResource`: `GET /admin/realms/{realm}/attack-detection/brute-force/users/{id}`.
//!
//! Isi jawaban yang memuat data pribadi (email, username, nama, nomor, IP) tidak pernah diuraikan ke field tipe
//! Rust: hanya `id`, `enabled`, atribut, jenis dan ID kredensial, ID sesi, dan angka brute force. Pengecualian US-110
//! (ADR-030 amandemen 2026-12-13): alamat IP sesi untuk potret daftar sesi pemilik akun, hanya di [`Sensitive`]
//! ([`KcSessionDetail`]). Representasi utuh
//! untuk diff reset hanya disimpan di [`Sensitive`] ([`KcUserSnapshot`]).

use super::domain::IdpRealm;
use super::idp_domain::{
    ActivationPlan, INTENT_ATTRIBUTE, KcUserFacts, RECOVERY_CODES_CREDENTIAL, ResetPending,
    WA_PHONE_ATTRIBUTE, WA_PHONE_PENDING_ATTRIBUTE, WA_RESET_PENDING_ATTRIBUTE,
};
use super::keycloak::{
    InvalidKeycloakAddress, KeycloakAddress, KeycloakClient, KeycloakError, RealmCredential,
    valid_user_id,
};
use foundation::{Clock, Sensitive, Uuid};
use http::{Method, StatusCode};
use phone_id::LoginPhone;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use time::OffsetDateTime;

/// Panggilan Admin REST terbanyak dalam satu job IdP. Sejak A32-T14 B4 terbanyak `idp_reset_wa_factor` (rancangan
/// A32-T14 §2.5; jumlah `maks_per_job` di `infra/keycloak/test/kontrak-reset-wa.json`): GET pengguna awal dan
/// verifikasi (2), GET kredensial (1), PUT atribut (1), GET sesi sesudah PUT dan verifikasi (2), DELETE kredensial
/// kode pemulihan (1), logout dengan 3 percobaan ulang cepat (4), status brute force (1) = 12. Jenis lain:
/// `idp_delete_orphan` 4, `idp_create_user` 3, `idp_send_activation` 3, `idp_disable_user` 3 (PUT, GET sesi, logout;
/// US-207), `idp_enable_user` paling banyak 6 (GET sesi, logout, PUT aktifkan, lalu pembalik PUT, GET sesi, logout
/// bila akun dinonaktifkan lagi; akun sudah tidak aktif saat mulai: GET pengguna + pembalik 3 = 4), `idp_sync_wa_phone` 1
/// (GET pengguna; KEPUTUSAN-752). Dipakai validasi sewa
/// saat start ([`super::idp_config::IdpWorkerConfig::load`]); handler reset (B5b) tidak boleh melampauinya.
pub const MAX_ADMIN_CALLS_PER_JOB: u64 = 12;

/// Jeda terlama di dalam satu job (detik): percobaan ulang logout cepat 2 + 4 + 8 detik sebelum job dikembalikan
/// `Retry` (rancangan A32-T14 §2.5 langkah 7, review keamanan S-13). Ikut dihitung validasi sewa.
pub const MAX_IN_JOB_WAIT_SECS: u64 = 14;

/// Margin waktu (detik) antara akhir panggilan terlama dan akhir sewa job (review keamanan B3-B4 L-3): menampung
/// selisih jam antar-instans worker dan penyapu sewa. Ikut validasi sewa saat start dan penjaga [`IdpAdminCalls`].
pub const LEASE_MARGIN_SECS: u64 = 30;

/// Pengiriman HTTP terbanyak per panggilan Admin REST (`KeycloakClient::admin_call`): token + panggilan, diulang
/// sekali bila 401; masing-masing dibatasi batas waktu klien.
pub const HTTP_SENDS_PER_ADMIN_CALL: u64 = 4;

/// Hasil `POST users`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateOutcome {
    /// Dibuat; ID pengguna dari `Location`.
    Created(String),
    /// Username/email sudah dipakai (409).
    Conflict,
}

/// Klien pengguna Keycloak worker IdP.
pub struct IdpUserAdmin {
    client: KeycloakClient,
    realms: Vec<IdpRealm>,
    /// Batas waktu satu pengiriman HTTP (dipakai anggaran sewa [`IdpAdminCalls`]).
    timeout: Duration,
}

impl fmt::Debug for IdpUserAdmin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IdpUserAdmin")
            .field("realms", &self.realms)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct KcUser {
    id: String,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    attributes: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct KcCredential {
    id: String,
    #[serde(rename = "type")]
    kind: String,
}

/// Satu kredensial pengguna: ID (untuk `DELETE credentials/{id}`) dan jenis. Tanpa label atau data rahasia. Field
/// privat (review keamanan bagian 3 L-D): nilai hanya lahir dari jawaban [`IdpAdminCalls::credentials`] yang sudah
/// memeriksa ID aman untuk path, sehingga [`IdpAdminCalls::delete_credential`] tidak dapat diberi rujukan karangan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KcCredentialRef {
    id: String,
    kind: String,
}

impl KcCredentialRef {
    /// `id` kredensial (aman untuk path).
    pub fn id(&self) -> &str {
        &self.id
    }

    /// `type` (`password`, `otp`, `recovery-authn-codes`, ...).
    pub fn kind(&self) -> &str {
        &self.kind
    }
}

#[derive(Deserialize)]
struct KcSession {
    id: String,
}

/// Satu sesi `UserSessionRepresentation` untuk daftar sesi aktif pemilik akun (US-110 AC1; SRC-275, kode sumber
/// `ModelToRepresentation.toRepresentation(UserSessionModel)` 26.8.2: `start` dan `lastAccess` milidetik epoch,
/// `clients` = peta ID klien internal → `clientId`). Alamat IP hanya di [`Sensitive`]; username dan userId tidak
/// diuraikan.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KcSessionRep {
    id: String,
    #[serde(default)]
    ip_address: Option<String>,
    #[serde(default)]
    start: Option<i64>,
    #[serde(default)]
    last_access: Option<i64>,
    #[serde(default)]
    clients: BTreeMap<String, String>,
}

/// Sesi aktif pengguna untuk potret daftar sesi (US-110 AC1). Tidak memuat token; alamat IP tidak ke `Debug` atau log.
#[derive(Clone)]
pub struct KcSessionDetail {
    /// ID sesi Keycloak (pola aman untuk path).
    pub id: String,
    /// Alamat IP sesi seperti dicatat Keycloak (paling banyak 64 karakter; lebih panjang = tidak dibawa).
    pub ip_address: Option<Sensitive<String>>,
    /// Waktu mulai sesi.
    pub started_at: Option<OffsetDateTime>,
    /// Waktu terakhir aktif (penyegaran sesi terakhir).
    pub last_access_at: Option<OffsetDateTime>,
    /// `clientId` klien yang memakai sesi itu (paling banyak 20, urut, hanya pola aman).
    pub client_ids: Vec<String>,
}

impl PartialEq for KcSessionDetail {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.ip_address.as_ref().map(|i| i.expose())
                == other.ip_address.as_ref().map(|i| i.expose())
            && self.started_at == other.started_at
            && self.last_access_at == other.last_access_at
            && self.client_ids == other.client_ids
    }
}

impl Eq for KcSessionDetail {}

impl fmt::Debug for KcSessionDetail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KcSessionDetail")
            .field("id", &self.id)
            .field("client_ids", &self.client_ids)
            .finish_non_exhaustive()
    }
}

/// Batas jumlah klien per sesi yang dibawa ke potret (sama dengan CHECK `ck_idp_session_list_entry_client_ids`).
const MAX_SESSION_CLIENTS: usize = 20;

fn epoch_ms(ms: Option<i64>) -> Option<OffsetDateTime> {
    let ms = ms.filter(|m| *m > 0)?;
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

fn safe_client_id(c: &str) -> bool {
    !c.is_empty()
        && c.len() <= 255
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

impl KcSessionRep {
    fn into_detail(self) -> Result<KcSessionDetail, KeycloakError> {
        if !valid_user_id(&self.id) {
            return Err(KeycloakError::Json);
        }
        let ip_address = self
            .ip_address
            .filter(|ip| !ip.is_empty() && ip.len() <= 64)
            .map(Sensitive::new);
        let mut client_ids: Vec<String> = self
            .clients
            .into_values()
            .filter(|c| safe_client_id(c))
            .collect();
        client_ids.sort();
        client_ids.dedup();
        client_ids.truncate(MAX_SESSION_CLIENTS);
        Ok(KcSessionDetail {
            id: self.id,
            ip_address,
            started_at: epoch_ms(self.start),
            last_access_at: epoch_ms(self.last_access),
            client_ids,
        })
    }
}

/// Status brute force pengguna (`GET attack-detection/brute-force/users/{id}`, SRC-1724). Tanpa `lastIPFailure`
/// (alamat IP tidak diuraikan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BruteForceStatus {
    /// Terkunci (sementara atau permanen) menurut catatan kegagalan.
    pub disabled: bool,
    /// `numFailures`.
    pub num_failures: i64,
    /// `numSecondaryAuthFailures`.
    pub num_secondary_auth_failures: i64,
    /// `numTemporaryLockouts`.
    pub num_temporary_lockouts: i64,
    /// `failedLoginNotBefore`; `i64::MAX` (`Long.MAX_VALUE`) untuk penguncian permanen (SRC-1724).
    pub failed_login_not_before: i64,
}

impl BruteForceStatus {
    /// Terkunci permanen: `disabled` dengan `failedLoginNotBefore == Long.MAX_VALUE` (rancangan A32-T14 §2.5, B7c).
    pub fn permanently_locked(&self) -> bool {
        self.disabled && self.failed_login_not_before == i64::MAX
    }
}

/// Representasi `GET users/{id}` utuh untuk reset faktor WhatsApp (rancangan A32-T14 §2.5 langkah 1): disimpan di
/// memori untuk badan PUT daftar izin dan diff verifikasi (B5b). Isi pribadi (email, username, nama, nomor) hanya di
/// [`Sensitive`]; `Debug` hanya `enabled` dan nama atribut.
pub struct KcUserSnapshot {
    enabled: bool,
    attributes: BTreeMap<String, Vec<String>>,
    raw: Sensitive<serde_json::Value>,
}

impl fmt::Debug for KcUserSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KcUserSnapshot")
            .field("enabled", &self.enabled)
            .field(
                "attribute_names",
                &self.attributes.keys().collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl KcUserSnapshot {
    fn parse(body: &[u8]) -> Result<Self, KeycloakError> {
        let raw: serde_json::Value =
            serde_json::from_slice(body).map_err(|_| KeycloakError::Json)?;
        let user: KcUser = serde_json::from_value(raw.clone()).map_err(|_| KeycloakError::Json)?;
        if !valid_user_id(&user.id) {
            return Err(KeycloakError::Json);
        }
        Ok(Self {
            enabled: user.enabled,
            attributes: user.attributes,
            raw: Sensitive::new(raw),
        })
    }

    /// `enabled`.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Representasi utuh (memuat data pribadi; hanya untuk perbandingan di memori, B5b).
    pub fn raw(&self) -> &Sensitive<serde_json::Value> {
        &self.raw
    }

    /// Email akun di Keycloak; `None` bila tidak ada atau kosong.
    pub(super) fn email(&self) -> Option<Sensitive<String>> {
        self.raw
            .expose()
            .get("email")
            .and_then(serde_json::Value::as_str)
            .filter(|e| !e.is_empty())
            .map(|e| Sensitive::new(e.to_string()))
    }

    fn values(&self, name: &str) -> Vec<String> {
        self.attributes.get(name).cloned().unwrap_or_default()
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.raw
            .expose()
            .get(key)
            .and_then(serde_json::Value::as_str)
    }

    /// Email Keycloak sama dengan `email` tanpa beda huruf besar/kecil (ubah email, F1-T57).
    pub fn email_is(&self, email: &str) -> bool {
        self.text("email")
            .is_some_and(|e| e.eq_ignore_ascii_case(email))
    }

    /// Verifikasi sesudah PUT ubah email terhadap GET awal `self` (ADR-030 amandemen 2026-12-07 langkah 4): email dan
    /// username sama dengan `email` (tanpa beda huruf besar/kecil), `emailVerified` benar, `enabled` dan atribut sama
    /// persis dengan GET awal.
    pub fn email_change_applied(&self, after: &KcUserSnapshot, email: &str) -> bool {
        after.email_is(email)
            && after
                .text("username")
                .is_some_and(|u| u.eq_ignore_ascii_case(email))
            && after.raw.expose().get("emailVerified") == Some(&serde_json::Value::Bool(true))
            && after.enabled == self.enabled
            && after.attributes == self.attributes
    }

    /// Fakta prasyarat dari representasi ini dan daftar kredensialnya.
    pub fn facts(&self, credentials: &[KcCredentialRef]) -> KcUserFacts {
        KcUserFacts {
            intent_attribute: self.values(INTENT_ATTRIBUTE),
            credential_types: credentials.iter().map(|c| c.kind.clone()).collect(),
            enabled: self.enabled,
            wa_verified: self
                .values(WA_PHONE_ATTRIBUTE)
                .iter()
                .any(|v| !v.is_empty()),
            reset_pending: ResetPending::from_values(&self.values(WA_RESET_PENDING_ATTRIBUTE)),
        }
    }

    /// Nomor WhatsApp terverifikasi (`rs_wa_phone`, ADR-032 butir 6) untuk disalin ke nomor HP profil (KEPUTUSAN-752,
    /// TD-460). Hanya tepat satu nilai dalam bentuk simpan `+62...` yang diterima; tidak ada, kosong, lebih dari satu,
    /// atau bentuk lain = `None` (tidak pernah ditebak). `rs_wa_phone_pending` (belum terverifikasi) tidak pernah
    /// dibaca.
    pub fn verified_wa_phone(&self) -> Option<LoginPhone> {
        match self.attributes.get(WA_PHONE_ATTRIBUTE).map(Vec::as_slice) {
            Some([v]) => LoginPhone::from_stored(v),
            _ => None,
        }
    }
}

/// Jawaban `GET users?email=..`: hanya `id` dan `email` (untuk pencocokan ulang di memori).
#[derive(Deserialize)]
struct KcUserEmail {
    id: String,
    email: Option<String>,
}

/// Kunci puncak representasi pengguna yang boleh berubah di luar `attributes` dan `requiredActions` di antara GET awal dan
/// GET verifikasi reset (rancangan A32-T14 §2.5 langkah 8, review keamanan S-2; kontrak `diff.kunci_boleh_berubah`):
/// `notBefore` dinaikkan `POST users/{id}/logout` (`setNotBeforeForUser`, SRC-1721). Diamati di Keycloak 26.8.2 lewat
/// `keycloak-check` B7a. Kunci lain apa pun yang berubah = [`Refusal::ResetLostUpdate`](super::idp_domain::Refusal).
pub const RESET_DIFF_VOLATILE_KEYS: [&str; 1] = ["notBefore"];

/// Selisih tak terduga hasil [`KcUserSnapshot::reset_diff`]: hanya NAMA kunci puncak dan nama atribut (tanpa nilai),
/// aman untuk security log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetDrift(pub Vec<String>);

impl KcUserSnapshot {
    /// Diff penuh GET verifikasi `after` terhadap GET awal (`self`) sesudah urutan tulis reset niat `intent`
    /// (rancangan A32-T14 §2.5 langkah 8, KEPUTUSAN-987, review keamanan S-2). Yang boleh berbeda hanya: atribut
    /// nomor ([`RESET_REMOVED_ATTRIBUTES`]) yang wajib hilang, `rs_wa_reset_pending` yang wajib tepat `[intent]`,
    /// `requiredActions` yang wajib kosong, dan [`RESET_DIFF_VOLATILE_KEYS`]. Kunci lain (termasuk `enabled`, `email`,
    /// `emailVerified`, `username`, `firstName`, `lastName`, atribut lain) wajib sama persis.
    pub fn reset_diff(&self, after: &KcUserSnapshot, intent: Uuid) -> Result<(), ResetDrift> {
        let mut drift = Vec::new();
        let empty = serde_json::Map::new();
        let before_obj = self.raw.expose().as_object().unwrap_or(&empty);
        let after_obj = after.raw.expose().as_object().unwrap_or(&empty);
        let mut keys: Vec<&String> = before_obj.keys().chain(after_obj.keys()).collect();
        keys.sort_unstable();
        keys.dedup();
        for key in keys {
            let (b, a) = (before_obj.get(key), after_obj.get(key));
            match key.as_str() {
                "attributes" => {}
                "requiredActions" => {
                    let empty_after = a.is_none_or(|v| v.as_array().is_some_and(Vec::is_empty));
                    if !empty_after {
                        drift.push(key.clone());
                    }
                }
                k if RESET_DIFF_VOLATILE_KEYS.contains(&k) => {}
                _ => {
                    if b != a {
                        drift.push(key.clone());
                    }
                }
            }
        }
        let mut names: Vec<&String> = self
            .attributes
            .keys()
            .chain(after.attributes.keys())
            .collect();
        names.sort_unstable();
        names.dedup();
        let want_pending = vec![intent.hyphenated().to_string()];
        for name in names {
            let (b, a) = (self.attributes.get(name), after.attributes.get(name));
            let ok = if RESET_REMOVED_ATTRIBUTES.contains(&name.as_str()) {
                a.is_none_or(Vec::is_empty)
            } else if name == WA_RESET_PENDING_ATTRIBUTE {
                a == Some(&want_pending)
            } else {
                b == a
            };
            if !ok {
                drift.push(format!("attributes.{name}"));
            }
        }
        if !after.attributes.contains_key(WA_RESET_PENDING_ATTRIBUTE) {
            let k = format!("attributes.{WA_RESET_PENDING_ATTRIBUTE}");
            if !drift.contains(&k) {
                drift.push(k);
            }
        }
        if drift.is_empty() {
            Ok(())
        } else {
            Err(ResetDrift(drift))
        }
    }
}

/// Kunci puncak satu-satunya di badan `PUT users/{id}` reset faktor WhatsApp (daftar izin, review keamanan S-2;
/// dibekukan `infra/keycloak/test/kontrak-reset-wa.json`, KEPUTUSAN-992). `email` wajib ikut dan disalin apa adanya
/// dari GET awal: validasi user profile Keycloak 26.8.2 menolak PUT berisi `attributes` tanpa `email` (HTTP 400
/// `error-user-attribute-required`, dibuktikan B7a, KEPUTUSAN-1198). `enabled`, `emailVerified`, `username`,
/// `firstName`, `lastName`, `credentials`, dan `id` tidak pernah dikirim: `enabled: true` menghapus catatan brute force
/// dan dapat mengaktifkan kembali pengguna yang baru dinonaktifkan (SRC-1721).
pub const RESET_BODY_KEYS: [&str; 3] = ["attributes", "email", "requiredActions"];

/// Nama field puncak representasi pengguna yang tidak boleh ikut di peta `attributes` badan PUT reset (review keamanan
/// B3-B4 L-1; kontrak `atribut_terlarang`). GET Keycloak 26.8.2 dapat meneruskan `firstName`/`lastName` lewat atribut
/// mentah; mengirimnya kembali di `attributes` adalah jalur ubah nama/email/username/status yang tidak direncanakan.
pub const RESET_FORBIDDEN_ATTRIBUTES: [&str; 7] = [
    "firstName",
    "lastName",
    "username",
    "email",
    "emailVerified",
    "enabled",
    "locale",
];

/// Atribut yang dihapus reset (nomor terverifikasi dan nomor calon).
pub const RESET_REMOVED_ATTRIBUTES: [&str; 2] = [WA_PHONE_ATTRIBUTE, WA_PHONE_PENDING_ATTRIBUTE];

/// Badan PUT reset dari daftar izin (rancangan A32-T14 §2.5, KEPUTUSAN-987): semua atribut yang terlihat di GET
/// awal, dikurangi [`RESET_REMOVED_ATTRIBUTES`], ditambah `rs_wa_reset_pending = [intent]`, serta
/// `requiredActions: []`. Atribut lain (termasuk `rs_intent_id` dan atribut read-only) dikirim apa adanya supaya tidak
/// terhapus oleh `profile.update(removeAttributes = true)` (SRC-1721, SRC-1722). Nama field puncak
/// ([`RESET_FORBIDDEN_ATTRIBUTES`]) yang ikut di atribut mentah GET tidak pernah dikirim ulang (review keamanan B3-B4
/// L-1); bahwa `firstName`/`lastName` read-only di realm `korporat` sehingga tidak di-null-kan dibuktikan B7a, dan diff
/// penuh B5b menolak perubahan nama.
fn reset_body(current: &KcUserSnapshot, intent: Uuid) -> Result<serde_json::Value, KeycloakError> {
    let mut attributes = serde_json::Map::new();
    for (name, values) in &current.attributes {
        if RESET_REMOVED_ATTRIBUTES.contains(&name.as_str())
            || RESET_FORBIDDEN_ATTRIBUTES.contains(&name.as_str())
            || name == WA_RESET_PENDING_ATTRIBUTE
        {
            continue;
        }
        attributes.insert(name.clone(), serde_json::json!(values));
    }
    attributes.insert(
        WA_RESET_PENDING_ATTRIBUTE.to_string(),
        serde_json::json!([intent.hyphenated().to_string()]),
    );
    let email = current.email().ok_or(KeycloakError::UnsafeRequest)?;
    let body = serde_json::json!({
        "attributes": attributes,
        "email": email.expose(),
        "requiredActions": [],
    });
    check_reset_body(&body, current, intent)?;
    Ok(body)
}

/// Penjaga terakhir sebelum PUT reset dikirim: kunci puncak tepat [`RESET_BODY_KEYS`], `email` sama persis dengan
/// GET awal `current` (KEPUTUSAN-1198), `requiredActions` kosong, tanpa atribut nomor, tanpa nama field puncak di
/// `attributes` ([`RESET_FORBIDDEN_ATTRIBUTES`]), dan `rs_wa_reset_pending` tepat `[intent]`. Selain itu
/// [`KeycloakError::UnsafeRequest`] tanpa panggilan.
fn check_reset_body(
    body: &serde_json::Value,
    current: &KcUserSnapshot,
    intent: Uuid,
) -> Result<(), KeycloakError> {
    let refused = KeycloakError::UnsafeRequest;
    let obj = body.as_object().ok_or(refused)?;
    let keys_ok =
        obj.len() == RESET_BODY_KEYS.len() && RESET_BODY_KEYS.iter().all(|k| obj.contains_key(*k));
    let email_ok = match (
        obj.get("email").and_then(serde_json::Value::as_str),
        current.email(),
    ) {
        (Some(sent), Some(seen)) => sent == seen.expose().as_str(),
        _ => false,
    };
    let actions_ok = obj
        .get("requiredActions")
        .and_then(serde_json::Value::as_array)
        .is_some_and(Vec::is_empty);
    let attrs = obj
        .get("attributes")
        .and_then(serde_json::Value::as_object)
        .ok_or(refused)?;
    let removed_ok = RESET_REMOVED_ATTRIBUTES
        .iter()
        .chain(RESET_FORBIDDEN_ATTRIBUTES.iter())
        .all(|a| !attrs.contains_key(*a));
    let pending_ok = attrs.get(WA_RESET_PENDING_ATTRIBUTE)
        == Some(&serde_json::json!([intent.hyphenated().to_string()]));
    if keys_ok && email_ok && actions_ok && removed_ok && pending_ok {
        Ok(())
    } else {
        Err(refused)
    }
}

/// Kunci badan PUT ubah email (ADR-030 amandemen 2026-12-07): tanpa `attributes` (atribut lama digabung, SRC-1721),
/// `enabled`, `username` (diisi Keycloak dari email, SRC-1941), `requiredActions`, atau `credentials`.
pub const EMAIL_BODY_KEYS: [&str; 2] = ["email", "emailVerified"];

/// Penjaga terakhir sebelum PUT ubah email: realm `pasien`, kunci puncak tepat [`EMAIL_BODY_KEYS`], `email` bentuk
/// ternormalisasi, `emailVerified` tepat `true`. Selain itu [`KeycloakError::UnsafeRequest`] tanpa panggilan.
pub fn check_email_body(realm: IdpRealm, body: &serde_json::Value) -> Result<(), KeycloakError> {
    let refused = KeycloakError::UnsafeRequest;
    let obj = body.as_object().ok_or(refused)?;
    let keys_ok =
        obj.len() == EMAIL_BODY_KEYS.len() && EMAIL_BODY_KEYS.iter().all(|k| obj.contains_key(*k));
    let email_ok = obj
        .get("email")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|e| super::email::normalize_email(e).as_deref() == Some(e));
    let verified_ok = obj.get("emailVerified") == Some(&serde_json::Value::Bool(true));
    if realm == IdpRealm::Pasien && keys_ok && email_ok && verified_ok {
        Ok(())
    } else {
        Err(refused)
    }
}

/// Pengodean persen nilai query (RFC 3986): selain huruf, angka, `-`, `.`, `_`, `~` dikodekan `%XX`.
fn query_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Realm yang boleh dibaca dan diakhiri sesinya atas permintaan pemilik akun atau ubah email (US-110: aplikasi pasien
/// dan Back Office; ADR-030 amandemen 2026-12-13). Realm `korporat` dan `nakes` belum punya layar sesi aktif, sehingga
/// panggilan untuk realm itu ditolak tanpa panggilan (gagal-tertutup).
fn session_realm(realm: IdpRealm) -> bool {
    matches!(realm, IdpRealm::Pasien | IdpRealm::Admin)
}

fn status(reply_status: StatusCode, ok: StatusCode) -> Result<(), KeycloakError> {
    match reply_status {
        s if s == ok => Ok(()),
        StatusCode::CONFLICT => Err(KeycloakError::Conflict),
        StatusCode::NOT_FOUND => Err(KeycloakError::NotFound),
        s => Err(KeycloakError::Status(s.as_u16())),
    }
}

impl IdpUserAdmin {
    /// Klien untuk realm yang punya kredensial worker. Realm tanpa kredensial tidak pernah dipanggil.
    pub fn new(
        addr: KeycloakAddress,
        timeout: Duration,
        credentials: HashMap<IdpRealm, RealmCredential>,
    ) -> Result<Self, InvalidKeycloakAddress> {
        let mut realms: Vec<IdpRealm> = credentials.keys().copied().collect();
        realms.sort_by_key(|r| r.as_str());
        Ok(Self {
            client: KeycloakClient::new(addr, timeout, credentials)?,
            realms,
            timeout,
        })
    }

    /// Realm yang dilayani.
    pub fn serves(&self, realm: IdpRealm) -> bool {
        self.realms.contains(&realm)
    }

    /// Anggaran panggilan Admin REST untuk SATU job (review keamanan B3-B4 L-3): paling banyak
    /// [`MAX_ADMIN_CALLS_PER_JOB`] panggilan, dan bila `lease_until` diberikan (akhir sewa job, `Lease::locked_until`),
    /// panggilan baru hanya dikirim bila sebelum `lease_until` masih tersisa waktu satu panggilan terlama
    /// ([`HTTP_SENDS_PER_ADMIN_CALL`] × batas waktu) ditambah [`LEASE_MARGIN_SECS`]. Selain itu
    /// [`KeycloakError::CallBudget`] tanpa pengiriman (gagal-tertutup: job tidak memanggil Keycloak bila sewanya mungkin
    /// sudah diambil worker lain). Semua operasi pengguna hanya ada di [`IdpAdminCalls`].
    pub fn job<'a>(
        &'a self,
        clock: &'a dyn Clock,
        lease_until: Option<OffsetDateTime>,
    ) -> IdpAdminCalls<'a> {
        IdpAdminCalls {
            admin: self,
            clock,
            used: AtomicU64::new(0),
            lease_until,
        }
    }

    fn users_path(realm: IdpRealm) -> String {
        format!("/admin/realms/{}/users", realm.as_str())
    }

    /// Path pengguna; ID yang tidak aman untuk path = [`KeycloakError::UnsafeRequest`] tanpa panggilan (review
    /// keamanan B3-B4 L-2: bukan `NotFound`, yang dibaca beberapa handler sebagai sukses idempoten).
    fn user_path(realm: IdpRealm, user_id: &str) -> Result<String, KeycloakError> {
        if !valid_user_id(user_id) {
            return Err(KeycloakError::UnsafeRequest);
        }
        Ok(format!("{}/{user_id}", Self::users_path(realm)))
    }
}

/// Anggaran panggilan Admin REST satu job IdP (lihat [`IdpUserAdmin::job`]). Penghitungnya atomik supaya future
/// handler tetap `Send`.
pub struct IdpAdminCalls<'a> {
    admin: &'a IdpUserAdmin,
    clock: &'a dyn Clock,
    used: AtomicU64,
    lease_until: Option<OffsetDateTime>,
}

impl fmt::Debug for IdpAdminCalls<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IdpAdminCalls")
            .field("used", &self.used.load(Ordering::SeqCst))
            .field("lease_until", &self.lease_until)
            .finish_non_exhaustive()
    }
}

impl IdpAdminCalls<'_> {
    /// Jumlah panggilan yang sudah melewati penjaga anggaran (termasuk yang ditolaknya).
    pub fn calls_used(&self) -> u64 {
        self.used.load(Ordering::SeqCst)
    }

    /// Realm punya kredensial worker (tanpa panggilan, tidak memakai anggaran).
    pub fn serves(&self, realm: IdpRealm) -> bool {
        self.admin.serves(realm)
    }

    /// Penjaga anggaran sebelum setiap panggilan (review keamanan B3-B4 L-3).
    fn admit(&self) -> Result<(), KeycloakError> {
        let n = self.used.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        if n > MAX_ADMIN_CALLS_PER_JOB {
            tracing::warn!(
                calls = n,
                limit = MAX_ADMIN_CALLS_PER_JOB,
                "idp_admin_call_budget_exceeded"
            );
            return Err(KeycloakError::CallBudget);
        }
        if let Some(until) = self.lease_until {
            let sends = u32::try_from(HTTP_SENDS_PER_ADMIN_CALL).unwrap_or(u32::MAX);
            let worst = self
                .admin
                .timeout
                .saturating_mul(sends)
                .saturating_add(Duration::from_secs(LEASE_MARGIN_SECS));
            let fits = time::Duration::try_from(worst)
                .ok()
                .and_then(|w| self.clock.now().checked_add(w))
                .is_some_and(|end| end <= until);
            if !fits {
                tracing::warn!(calls = n, "idp_admin_call_lease_margin_exhausted");
                return Err(KeycloakError::CallBudget);
            }
        }
        Ok(())
    }

    async fn call(
        &self,
        realm: IdpRealm,
        method: Method,
        path: &str,
        json: Option<Vec<u8>>,
    ) -> Result<super::keycloak::Reply, KeycloakError> {
        if !self.admin.serves(realm) {
            return Err(KeycloakError::Token(0));
        }
        self.admit()?;
        self.admin
            .client
            .admin_call(realm, method, path, json, self.clock)
            .await
    }

    /// `POST users`: pengguna aktif tanpa kredensial, email sebagai username, `emailVerified=false`, atribut
    /// `rs_intent_id` = `intent`. `pending_phone` (CR-048 B48-T5) menambah atribut `rs_wa_phone_pending`: nomor
    /// WhatsApp dari formulir daftar yang BELUM terverifikasi (dibuktikan dengan kode di tautan aktivasi, ADR-032
    /// butir 6); tidak pernah `rs_wa_phone`.
    pub async fn create_user(
        &self,
        realm: IdpRealm,
        email: &str,
        intent: Uuid,
        pending_phone: Option<&LoginPhone>,
    ) -> Result<CreateOutcome, KeycloakError> {
        let mut attributes = serde_json::Map::new();
        attributes.insert(
            INTENT_ATTRIBUTE.to_string(),
            serde_json::json!([intent.hyphenated().to_string()]),
        );
        if let Some(phone) = pending_phone {
            attributes.insert(
                WA_PHONE_PENDING_ATTRIBUTE.to_string(),
                serde_json::json!([phone.expose()]),
            );
        }
        let body = serde_json::to_vec(&serde_json::json!({
            "username": email,
            "email": email,
            "enabled": true,
            "emailVerified": false,
            "attributes": attributes,
        }))
        .map_err(|_| KeycloakError::Json)?;
        let reply = self
            .call(
                realm,
                Method::POST,
                &IdpUserAdmin::users_path(realm),
                Some(body),
            )
            .await?;
        match status(reply.status, StatusCode::CREATED) {
            Ok(()) => {}
            Err(KeycloakError::Conflict) => return Ok(CreateOutcome::Conflict),
            Err(e) => return Err(e),
        }
        let id = reply
            .location
            .as_deref()
            .and_then(|l| l.rsplit('/').next())
            .filter(|id| valid_user_id(id))
            .ok_or(KeycloakError::Json)?;
        Ok(CreateOutcome::Created(id.to_string()))
    }

    /// Pengguna yang atribut `rs_intent_id`-nya tepat satu nilai yang sama persis dengan `intent` (hanya baca,
    /// ADR-030 butir 6). Lebih dari satu pengguna cocok = keadaan tidak sah ([`KeycloakError::Conflict`]).
    pub async fn find_by_intent(
        &self,
        realm: IdpRealm,
        intent: Uuid,
    ) -> Result<Option<String>, KeycloakError> {
        let want = intent.hyphenated().to_string();
        let path = format!(
            "{}?q={INTENT_ATTRIBUTE}:{want}&briefRepresentation=false&first=0&max=2",
            IdpUserAdmin::users_path(realm)
        );
        let reply = self.call(realm, Method::GET, &path, None).await?;
        status(reply.status, StatusCode::OK)?;
        let users: Vec<KcUser> =
            serde_json::from_slice(&reply.body).map_err(|_| KeycloakError::Json)?;
        let matching: Vec<KcUser> = users
            .into_iter()
            .filter(|u| {
                matches!(u.attributes.get(INTENT_ATTRIBUTE).map(Vec::as_slice), Some([v]) if *v == want)
            })
            .collect();
        match matching.as_slice() {
            [] => Ok(None),
            [u] if valid_user_id(&u.id) => Ok(Some(u.id.clone())),
            [_] => Err(KeycloakError::Json),
            _ => Err(KeycloakError::Conflict),
        }
    }

    /// `GET` yang mengembalikan badan 200, `None` untuk 404.
    async fn get_optional(
        &self,
        realm: IdpRealm,
        path: &str,
    ) -> Result<Option<Vec<u8>>, KeycloakError> {
        let reply = self.call(realm, Method::GET, path, None).await?;
        match status(reply.status, StatusCode::OK) {
            Ok(()) => Ok(Some(reply.body.to_vec())),
            Err(KeycloakError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Keadaan pengguna (`None` bila tidak ada): [`Self::user_full`] + [`Self::credentials`].
    pub async fn user_facts(
        &self,
        realm: IdpRealm,
        user_id: &str,
    ) -> Result<Option<KcUserFacts>, KeycloakError> {
        let Some(user) = self.user_full(realm, user_id).await? else {
            return Ok(None);
        };
        let Some(creds) = self.credentials(realm, user_id).await? else {
            return Ok(None);
        };
        Ok(Some(user.facts(&creds)))
    }

    /// `GET users/{id}`: representasi utuh di memori ([`KcUserSnapshot`]); `None` bila tidak ada.
    pub async fn user_full(
        &self,
        realm: IdpRealm,
        user_id: &str,
    ) -> Result<Option<KcUserSnapshot>, KeycloakError> {
        let path = IdpUserAdmin::user_path(realm, user_id)?;
        match self.get_optional(realm, &path).await? {
            Some(body) => Ok(Some(KcUserSnapshot::parse(&body)?)),
            None => Ok(None),
        }
    }

    /// `GET users/{id}/credentials`: ID dan jenis saja; `None` bila pengguna tidak ada. ID yang tidak aman untuk
    /// path = jawaban tidak sah.
    pub async fn credentials(
        &self,
        realm: IdpRealm,
        user_id: &str,
    ) -> Result<Option<Vec<KcCredentialRef>>, KeycloakError> {
        let path = format!("{}/credentials", IdpUserAdmin::user_path(realm, user_id)?);
        let Some(body) = self.get_optional(realm, &path).await? else {
            return Ok(None);
        };
        let creds: Vec<KcCredential> =
            serde_json::from_slice(&body).map_err(|_| KeycloakError::Json)?;
        creds
            .into_iter()
            .map(|c| {
                if valid_user_id(&c.id) {
                    Ok(KcCredentialRef {
                        id: c.id,
                        kind: c.kind,
                    })
                } else {
                    Err(KeycloakError::Json)
                }
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    /// `PUT users/{id}` reset faktor WhatsApp dengan badan daftar izin dari representasi `current` (rancangan
    /// A32-T14 §2.5 langkah 3, KEPUTUSAN-987). Badan diperiksa [`RESET_BODY_KEYS`] sebelum dikirim.
    pub async fn put_reset_attributes(
        &self,
        realm: IdpRealm,
        user_id: &str,
        current: &KcUserSnapshot,
        intent: Uuid,
    ) -> Result<(), KeycloakError> {
        let path = IdpUserAdmin::user_path(realm, user_id)?;
        let body =
            serde_json::to_vec(&reset_body(current, intent)?).map_err(|_| KeycloakError::Json)?;
        let reply = self.call(realm, Method::PUT, &path, Some(body)).await?;
        status(reply.status, StatusCode::NO_CONTENT)
    }

    /// `DELETE users/{id}/credentials/{credentialId}` (204), hanya untuk kredensial kode pemulihan
    /// ([`RECOVERY_CODES_CREDENTIAL`], `RecoveryAuthnCodesCredentialModel.TYPE`, SRC-623) yang dibaca lewat
    /// [`Self::credentials`] (review keamanan B3-B4 L-2). Jenis lain atau ID tidak aman untuk path =
    /// [`KeycloakError::UnsafeRequest`] tanpa panggilan. Kredensial atau pengguna tidak ada = [`KeycloakError::NotFound`];
    /// keputusan idempotensi milik handler (B5b).
    pub async fn delete_credential(
        &self,
        realm: IdpRealm,
        user_id: &str,
        credential: &KcCredentialRef,
    ) -> Result<(), KeycloakError> {
        if credential.kind != RECOVERY_CODES_CREDENTIAL || !valid_user_id(&credential.id) {
            return Err(KeycloakError::UnsafeRequest);
        }
        let path = format!(
            "{}/credentials/{}",
            IdpUserAdmin::user_path(realm, user_id)?,
            credential.id
        );
        let reply = self.call(realm, Method::DELETE, &path, None).await?;
        status(reply.status, StatusCode::NO_CONTENT)
    }

    /// `GET users/{id}/sessions` (sesi online): ID sesi saja; `None` bila pengguna tidak ada.
    pub async fn sessions(
        &self,
        realm: IdpRealm,
        user_id: &str,
    ) -> Result<Option<Vec<String>>, KeycloakError> {
        let path = format!("{}/sessions", IdpUserAdmin::user_path(realm, user_id)?);
        let Some(body) = self.get_optional(realm, &path).await? else {
            return Ok(None);
        };
        let sessions: Vec<KcSession> =
            serde_json::from_slice(&body).map_err(|_| KeycloakError::Json)?;
        sessions
            .into_iter()
            .map(|s| {
                if valid_user_id(&s.id) {
                    Ok(s.id)
                } else {
                    Err(KeycloakError::Json)
                }
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    /// `GET users/{id}/sessions` untuk daftar sesi aktif pemilik akun (US-110 AC1; ADR-030 amandemen 2026-12-13): ID,
    /// alamat IP, waktu mulai, terakhir aktif, dan `clientId`. Hanya realm `pasien` dan `admin` (US-110 bagian Back
    /// Office); realm lain = [`KeycloakError::UnsafeRequest`] tanpa panggilan. `None` bila pengguna tidak ada.
    pub async fn session_details(
        &self,
        realm: IdpRealm,
        user_id: &str,
    ) -> Result<Option<Vec<KcSessionDetail>>, KeycloakError> {
        if !session_realm(realm) {
            return Err(KeycloakError::UnsafeRequest);
        }
        let path = format!("{}/sessions", IdpUserAdmin::user_path(realm, user_id)?);
        let Some(body) = self.get_optional(realm, &path).await? else {
            return Ok(None);
        };
        let sessions: Vec<KcSessionRep> =
            serde_json::from_slice(&body).map_err(|_| KeycloakError::Json)?;
        sessions
            .into_iter()
            .map(KcSessionRep::into_detail)
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    /// `GET users?email=<email>&exact=true` (ubah email, ADR-030 amandemen 2026-12-07): ID pengguna yang emailnya sama
    /// persis (tanpa beda huruf besar/kecil) dengan `email`. Hanya `id` dan `email` jawaban yang dibaca, dan pencocokan
    /// diulang di sisi ini. Email di luar bentuk ternormalisasi = [`KeycloakError::UnsafeRequest`] tanpa panggilan.
    pub async fn find_by_email_exact(
        &self,
        realm: IdpRealm,
        email: &str,
    ) -> Result<Vec<String>, KeycloakError> {
        if super::email::normalize_email(email).as_deref() != Some(email) {
            return Err(KeycloakError::UnsafeRequest);
        }
        let path = format!(
            "{}?email={}&exact=true&briefRepresentation=true&first=0&max=5",
            IdpUserAdmin::users_path(realm),
            query_escape(email)
        );
        let reply = self.call(realm, Method::GET, &path, None).await?;
        status(reply.status, StatusCode::OK)?;
        let users: Vec<KcUserEmail> =
            serde_json::from_slice(&reply.body).map_err(|_| KeycloakError::Json)?;
        users
            .into_iter()
            .filter(|u| {
                u.email
                    .as_deref()
                    .is_some_and(|e| e.eq_ignore_ascii_case(email))
            })
            .map(|u| {
                if valid_user_id(&u.id) {
                    Ok(u.id)
                } else {
                    Err(KeycloakError::Json)
                }
            })
            .collect()
    }

    /// `PUT users/{id}` ubah email pasien (ADR-030 amandemen 2026-12-07): badan tepat [`EMAIL_BODY_KEYS`]
    /// (`{"email": <baru>, "emailVerified": true}`), diperiksa [`check_email_body`] sebelum dikirim. Hanya realm `pasien`.
    /// 409 = [`KeycloakError::Conflict`] (alamat dipegang pengguna lain).
    pub async fn put_email(
        &self,
        realm: IdpRealm,
        user_id: &str,
        new_email: &str,
    ) -> Result<(), KeycloakError> {
        let path = IdpUserAdmin::user_path(realm, user_id)?;
        let body = serde_json::json!({ "email": new_email, "emailVerified": true });
        check_email_body(realm, &body)?;
        let bytes = serde_json::to_vec(&body).map_err(|_| KeycloakError::Json)?;
        let reply = self.call(realm, Method::PUT, &path, Some(bytes)).await?;
        status(reply.status, StatusCode::NO_CONTENT)
    }

    /// `DELETE /admin/realms/{realm}/sessions/{session}` (SRC-1940 `RealmAdminResource.deleteSession`, `requireManage`):
    /// mengakhiri satu sesi lain sesudah ubah email (KEPUTUSAN-198 butir 3) atau atas permintaan pemilik akun (US-110).
    /// Hanya realm `pasien` dan `admin`; realm lain atau ID sesi yang tidak aman untuk path =
    /// [`KeycloakError::UnsafeRequest`] tanpa panggilan. Sesi tidak ada = [`KeycloakError::NotFound`].
    pub async fn delete_session(
        &self,
        realm: IdpRealm,
        session_id: &str,
    ) -> Result<(), KeycloakError> {
        if !session_realm(realm) || !valid_user_id(session_id) {
            return Err(KeycloakError::UnsafeRequest);
        }
        let path = format!("/admin/realms/{}/sessions/{session_id}", realm.as_str());
        let reply = self.call(realm, Method::DELETE, &path, None).await?;
        status(reply.status, StatusCode::NO_CONTENT)
    }

    /// `GET attack-detection/brute-force/users/{id}` (SRC-1724; `requireView`, izin token worker diuji B7b). ID tidak
    /// aman untuk path = [`KeycloakError::UnsafeRequest`] tanpa panggilan.
    ///
    /// Review keamanan B3-B4 L-4: jawaban dibangun dari catatan kegagalan login, sehingga untuk pengguna yang tidak ada
    /// (atau tanpa catatan) Keycloak menjawab 200 dengan angka nol, bukan 404 (temuan review atas SRC-1724). Status ini
    /// tidak pernah menjadi bukti keberadaan pengguna: pemakainya (cabang buka kunci B7c, TD-277) wajib lebih
    /// dulu memastikan pengguna ada lewat [`Self::user_full`] (TD-277).
    pub async fn brute_force_status(
        &self,
        realm: IdpRealm,
        user_id: &str,
    ) -> Result<BruteForceStatus, KeycloakError> {
        if !valid_user_id(user_id) {
            return Err(KeycloakError::UnsafeRequest);
        }
        let path = format!(
            "/admin/realms/{}/attack-detection/brute-force/users/{user_id}",
            realm.as_str()
        );
        let reply = self.call(realm, Method::GET, &path, None).await?;
        status(reply.status, StatusCode::OK)?;
        serde_json::from_slice(&reply.body).map_err(|_| KeycloakError::Json)
    }

    /// `execute-actions-email` dengan susunan aksi dan masa berlaku dari [`ActivationPlan`] (ditetapkan kode,
    /// bukan muatan job). Tanpa `client_id`/`redirect_uri`.
    pub async fn send_actions_email(
        &self,
        realm: IdpRealm,
        user_id: &str,
        plan: ActivationPlan,
    ) -> Result<(), KeycloakError> {
        let path = format!(
            "{}/execute-actions-email?lifespan={}",
            IdpUserAdmin::user_path(realm, user_id)?,
            plan.lifespan_seconds
        );
        let body = serde_json::to_vec(plan.actions).map_err(|_| KeycloakError::Json)?;
        let reply = self.call(realm, Method::PUT, &path, Some(body)).await?;
        status(reply.status, StatusCode::NO_CONTENT)
    }

    /// `PUT users/{id}` `enabled=false`.
    pub async fn disable(&self, realm: IdpRealm, user_id: &str) -> Result<(), KeycloakError> {
        let path = IdpUserAdmin::user_path(realm, user_id)?;
        let body = serde_json::to_vec(&serde_json::json!({ "enabled": false }))
            .map_err(|_| KeycloakError::Json)?;
        let reply = self.call(realm, Method::PUT, &path, Some(body)).await?;
        status(reply.status, StatusCode::NO_CONTENT)
    }

    /// `PUT users/{id}` `enabled=true` (US-207 AC4, satu kunci saja; atribut, email, dan aksi wajib tidak dikirim).
    pub async fn enable(&self, realm: IdpRealm, user_id: &str) -> Result<(), KeycloakError> {
        let path = IdpUserAdmin::user_path(realm, user_id)?;
        let body = serde_json::to_vec(&serde_json::json!({ "enabled": true }))
            .map_err(|_| KeycloakError::Json)?;
        let reply = self.call(realm, Method::PUT, &path, Some(body)).await?;
        status(reply.status, StatusCode::NO_CONTENT)
    }

    /// `POST users/{id}/logout`.
    pub async fn logout(&self, realm: IdpRealm, user_id: &str) -> Result<(), KeycloakError> {
        let path = format!("{}/logout", IdpUserAdmin::user_path(realm, user_id)?);
        let reply = self.call(realm, Method::POST, &path, None).await?;
        status(reply.status, StatusCode::NO_CONTENT)
    }

    /// `DELETE users/{id}`; sudah tidak ada = sukses.
    pub async fn delete(&self, realm: IdpRealm, user_id: &str) -> Result<(), KeycloakError> {
        let path = IdpUserAdmin::user_path(realm, user_id)?;
        let reply = self.call(realm, Method::DELETE, &path, None).await?;
        match status(reply.status, StatusCode::NO_CONTENT) {
            Err(KeycloakError::NotFound) => Ok(()),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;
    use serde_json::json;

    // trace: US-110 bagian Back Office (gagal-tertutup untuk realm tanpa layar sesi aktif)
    #[test]
    fn only_patient_and_admin_realms_read_or_end_sessions() {
        assert!(session_realm(IdpRealm::Pasien));
        assert!(session_realm(IdpRealm::Admin));
        assert!(!session_realm(IdpRealm::Korporat));
        assert!(!session_realm(IdpRealm::Nakes));
    }

    // trace: KEPUTUSAN-752, TD-460 (positif lalu NEGATIF): hanya tepat satu `rs_wa_phone` bentuk simpan `+62...`; nomor
    // pending, bentuk tanpa `+`, nol sesudah kode negara, nilai ganda, kosong, dan atribut hilang = `None`.
    #[test]
    fn only_one_verified_stored_form_number_is_read_for_the_profile() {
        let with = |attrs: serde_json::Value| {
            let rep = json!({
                "id": "0f0e0d0c-0000-4000-8000-000000000001", "username": "p@contoh.invalid",
                "enabled": true, "attributes": attrs
            });
            KcUserSnapshot::parse(&serde_json::to_vec(&rep).unwrap()).unwrap()
        };
        let ok = with(
            json!({"rs_wa_phone": ["+6281299990001"], "rs_wa_phone_pending": ["+6281299990002"]}),
        );
        assert_eq!(
            ok.verified_wa_phone().map(|p| p.expose().to_string()),
            Some("+6281299990001".to_string())
        );
        for bad in [
            json!({}),
            json!({"rs_wa_phone_pending": ["+6281299990002"]}),
            json!({"rs_wa_phone": []}),
            json!({"rs_wa_phone": [""]}),
            json!({"rs_wa_phone": ["6281299990001"]}),
            json!({"rs_wa_phone": ["+62081299990001"]}),
            json!({"rs_wa_phone": ["+6581299990001"]}),
            json!({"rs_wa_phone": ["+6281299990001", "+6281299990003"]}),
        ] {
            assert!(with(bad.clone()).verified_wa_phone().is_none(), "{bad}");
        }
    }

    fn snapshot() -> KcUserSnapshot {
        let rep = json!({
            "id": "0f0e0d0c-0000-4000-8000-000000000001", "username": "hr@contoh.invalid",
            "email": "hr@contoh.invalid", "emailVerified": true, "firstName": "A", "lastName": "B",
            "enabled": true, "requiredActions": ["UPDATE_PASSWORD"],
            "attributes": {
                "rs_intent_id": ["0f0e0d0c-0000-4000-8000-000000000002"],
                "rs_wa_phone": ["6281299990001"], "rs_wa_phone_pending": ["6281299990002"],
                "rs_wa_reset_pending": ["0f0e0d0c-0000-4000-8000-000000000003"],
                "rs_wa_recovery_bound_at": ["2026-01-01T00:00:00Z"]
            }
        });
        KcUserSnapshot::parse(&serde_json::to_vec(&rep).unwrap()).unwrap()
    }

    // trace: rancangan A32-T14 §2.5 langkah 8, §9 B5b, review keamanan S-2, KEPUTUSAN-1195 (positif lalu NEGATIF): diff
    // penuh hanya membolehkan atribut nomor hilang, `rs_wa_reset_pending` = `[niat]`, `requiredActions` kosong, dan
    // `notBefore`; perubahan `enabled`, email, nama, atribut lain, penanda niat lain/hilang, atau aksi tersisa = drift
    // berisi NAMA kunci saja (tanpa nilai).
    // Merah dulu: cadangan/review/a32t14-p4-b5b-merah.log
    #[test]
    fn reset_diff_allows_only_the_planned_changes() {
        let intent = new_id();
        let before = snapshot();
        let mut planned = before.raw().expose().clone();
        planned["requiredActions"] = json!([]);
        planned["notBefore"] = json!(1_700_000_000);
        let attrs = planned["attributes"].as_object_mut().unwrap();
        attrs.remove("rs_wa_phone");
        attrs.insert("rs_wa_phone_pending".into(), json!([]));
        attrs.insert(
            "rs_wa_reset_pending".into(),
            json!([intent.hyphenated().to_string()]),
        );
        let parse =
            |v: &serde_json::Value| KcUserSnapshot::parse(&serde_json::to_vec(v).unwrap()).unwrap();
        assert_eq!(before.reset_diff(&parse(&planned), intent), Ok(()));
        type Mutation = Box<dyn Fn(&mut serde_json::Value)>;
        let cases: Vec<(&str, Mutation)> = vec![
            ("enabled", Box::new(|v| v["enabled"] = json!(false))),
            (
                "email",
                Box::new(|v| v["email"] = json!("lain@contoh.invalid")),
            ),
            ("firstName", Box::new(|v| v["firstName"] = json!(null))),
            (
                "lastName",
                Box::new(|v| {
                    v.as_object_mut().unwrap().remove("lastName");
                }),
            ),
            (
                "requiredActions",
                Box::new(|v| v["requiredActions"] = json!(["rs-wa-enroll"])),
            ),
            (
                "attributes.rs_intent_id",
                Box::new(|v| v["attributes"]["rs_intent_id"] = json!([])),
            ),
            (
                "attributes.rs_wa_recovery_bound_at",
                Box::new(|v| {
                    v["attributes"]
                        .as_object_mut()
                        .unwrap()
                        .remove("rs_wa_recovery_bound_at");
                }),
            ),
            (
                "attributes.rs_wa_phone",
                Box::new(|v| v["attributes"]["rs_wa_phone"] = json!(["6281299990009"])),
            ),
            (
                "attributes.rs_wa_reset_pending",
                Box::new(|v| {
                    v["attributes"]["rs_wa_reset_pending"] =
                        json!([new_id().hyphenated().to_string()]);
                }),
            ),
            (
                "attributes.rs_wa_reset_pending",
                Box::new(|v| {
                    v["attributes"]
                        .as_object_mut()
                        .unwrap()
                        .remove("rs_wa_reset_pending");
                }),
            ),
            (
                "attributes.DISABLED_REASON",
                Box::new(|v| {
                    v["attributes"]["DISABLED_REASON"] = json!(["permanentLockout"]);
                }),
            ),
        ];
        for (key, mutate) in cases {
            let mut after = planned.clone();
            mutate(&mut after);
            let drift = before.reset_diff(&parse(&after), intent).unwrap_err();
            assert_eq!(drift.0, vec![key.to_string()], "{key}");
            let shown = format!("{drift:?}");
            assert!(
                !shown.contains("contoh.invalid") && !shown.contains("62812"),
                "{shown}"
            );
        }
    }

    // trace: rancangan A32-T14 §2.5, §9 B4, review keamanan S-2, KEPUTUSAN-987 (NEGATIF): badan PUT reset hanya
    // `attributes` + `requiredActions: []`; penjaga menolak badan yang memuat `enabled`, `email`, `username`, nama,
    // `emailVerified`, `credentials`, `id`, aksi tingkat pengguna, atribut nomor, atau penanda niat lain.
    // Merah dulu: cadangan/review/a32t14-2-b4-kontrak-merah.log
    #[test]
    fn reset_body_is_an_allowlist_and_the_guard_refuses_anything_else() {
        let intent = new_id();
        let body = reset_body(&snapshot(), intent).unwrap();
        let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
        assert_eq!(keys, vec!["attributes", "email", "requiredActions"]);
        assert_eq!(body["email"], json!("hr@contoh.invalid"));
        assert_eq!(body["requiredActions"], json!([]));
        let attrs = body["attributes"].as_object().unwrap();
        assert!(!attrs.contains_key("rs_wa_phone") && !attrs.contains_key("rs_wa_phone_pending"));
        assert_eq!(
            attrs["rs_wa_reset_pending"],
            json!([intent.hyphenated().to_string()])
        );
        assert_eq!(
            attrs["rs_intent_id"],
            json!(["0f0e0d0c-0000-4000-8000-000000000002"])
        );
        let snap = snapshot();
        assert_eq!(check_reset_body(&body, &snap, intent), Ok(()));
        // KEPUTUSAN-1198 (NEGATIF): `email` wajib ada dan sama persis dengan GET awal; nilai lain atau hilang = ditolak.
        for email in [
            json!("lain@contoh.invalid"),
            json!(""),
            json!(null),
            json!(["hr@contoh.invalid"]),
        ] {
            let mut b = body.clone();
            b["email"] = email.clone();
            assert_eq!(
                check_reset_body(&b, &snap, intent),
                Err(KeycloakError::UnsafeRequest),
                "{email}"
            );
        }
        let mut b = body.clone();
        b.as_object_mut().unwrap().remove("email");
        assert_eq!(
            check_reset_body(&b, &snap, intent),
            Err(KeycloakError::UnsafeRequest)
        );
        let tanpa_email = KcUserSnapshot::parse(
            &serde_json::to_vec(
                &json!({"id": "0f0e0d0c-0000-4000-8000-000000000001", "enabled": true}),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            reset_body(&tanpa_email, intent),
            Err(KeycloakError::UnsafeRequest)
        );
        for k in [
            "enabled",
            "emailVerified",
            "username",
            "firstName",
            "lastName",
            "credentials",
            "id",
            "federatedIdentities",
        ] {
            let mut b = body.clone();
            b[k] = json!(true);
            assert_eq!(
                check_reset_body(&b, &snap, intent),
                Err(KeycloakError::UnsafeRequest),
                "{k}"
            );
        }
        let mut b = body.clone();
        b["requiredActions"] = json!(["UPDATE_PASSWORD"]);
        assert_eq!(
            check_reset_body(&b, &snap, intent),
            Err(KeycloakError::UnsafeRequest)
        );
        let mut b = body.clone();
        b.as_object_mut().unwrap().remove("requiredActions");
        assert_eq!(
            check_reset_body(&b, &snap, intent),
            Err(KeycloakError::UnsafeRequest)
        );
        for attr in ["rs_wa_phone", "rs_wa_phone_pending"] {
            let mut b = body.clone();
            b["attributes"][attr] = json!(["6281299990009"]);
            assert_eq!(
                check_reset_body(&b, &snap, intent),
                Err(KeycloakError::UnsafeRequest),
                "{attr}"
            );
        }
        assert_eq!(
            check_reset_body(&body, &snap, new_id()),
            Err(KeycloakError::UnsafeRequest)
        );
        assert_eq!(
            check_reset_body(&json!([]), &snap, intent),
            Err(KeycloakError::UnsafeRequest)
        );
    }

    // trace: review keamanan B3-B4 L-1 (NEGATIF): nama field puncak (`firstName`, `lastName`, `username`, `email`,
    // `emailVerified`, `enabled`, `locale`) di dalam peta `attributes` tidak pernah dikirim ulang lewat PUT reset (GET
    // Keycloak 26.8.2 dapat meneruskan `firstName`/`lastName` lewat atribut mentah); penjaga menolak badan yang memuatnya.
    // Merah dulu: cadangan/review/a32t14-3-l1-merah.log
    #[test]
    fn reset_body_never_carries_top_level_names_inside_attributes() {
        let rep = json!({
            "id": "0f0e0d0c-0000-4000-8000-000000000001", "email": "hr@contoh.invalid", "enabled": true,
            "attributes": {
                "rs_intent_id": ["0f0e0d0c-0000-4000-8000-000000000002"],
                "firstName": ["A"], "lastName": ["B"], "username": ["hr@contoh.invalid"],
                "email": ["hr@contoh.invalid"], "emailVerified": ["true"], "enabled": ["true"], "locale": ["id"],
                "rs_lain": ["tetap"]
            }
        });
        let snap = KcUserSnapshot::parse(&serde_json::to_vec(&rep).unwrap()).unwrap();
        let intent = new_id();
        let body = reset_body(&snap, intent).unwrap();
        let attrs = body["attributes"].as_object().unwrap();
        let mut names: Vec<&str> = attrs.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec!["rs_intent_id", "rs_lain", "rs_wa_reset_pending"]
        );
        for k in RESET_FORBIDDEN_ATTRIBUTES {
            let mut b = body.clone();
            b["attributes"][k] = json!(["x"]);
            assert_eq!(
                check_reset_body(&b, &snap, intent),
                Err(KeycloakError::UnsafeRequest),
                "{k}"
            );
        }
        assert_eq!(
            RESET_FORBIDDEN_ATTRIBUTES,
            [
                "firstName",
                "lastName",
                "username",
                "email",
                "emailVerified",
                "enabled",
                "locale"
            ]
        );
    }

    // trace: rancangan A32-T14 §3.1, §9 B4: fakta reset hanya keberadaan nomor; `rs_wa_reset_pending` bukan tepat satu
    // UUID kanonik = Invalid (gagal-tertutup); `Debug` snapshot dan fakta tanpa nomor/email
    #[test]
    fn snapshot_facts_hold_presence_only() {
        let s = snapshot();
        let creds = vec![KcCredentialRef {
            id: "c1".into(),
            kind: "password".into(),
        }];
        let f = s.facts(&creds);
        assert!(f.wa_verified && f.has_password() && f.enabled);
        assert_eq!(
            f.reset_pending,
            ResetPending::Intent(Uuid::parse_str("0f0e0d0c-0000-4000-8000-000000000003").unwrap())
        );
        for dbg in [format!("{s:?}"), format!("{f:?}")] {
            assert!(
                !dbg.contains("62812999900") && !dbg.contains("contoh.invalid"),
                "{dbg}"
            );
        }
        let v = |xs: &[&str]| xs.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert_eq!(ResetPending::from_values(&[]), ResetPending::Absent);
        for bad in [
            v(&["bukan-uuid"]),
            v(&["0F0E0D0C-0000-4000-8000-000000000003"]),
            v(&["0f0e0d0c000040008000000000000003"]),
            v(&[
                "0f0e0d0c-0000-4000-8000-000000000003",
                "0f0e0d0c-0000-4000-8000-000000000004",
            ]),
        ] {
            assert_eq!(
                ResetPending::from_values(&bad),
                ResetPending::Invalid,
                "{bad:?}"
            );
        }
        assert_eq!(s.email().unwrap().expose(), "hr@contoh.invalid");
    }

    // trace: ADR-030 amandemen 2026-12-07: badan PUT ubah email tepat dua kunci, realm `pasien`, email ternormalisasi,
    // `emailVerified` benar; kunci lain apa pun (username, enabled, attributes, requiredActions, credentials) ditolak.
    #[test]
    fn email_body_is_exactly_two_keys_for_pasien() {
        let ok = json!({"email": "baru@example.com", "emailVerified": true});
        assert_eq!(check_email_body(IdpRealm::Pasien, &ok), Ok(()));
        assert_eq!(
            check_email_body(IdpRealm::Korporat, &ok),
            Err(KeycloakError::UnsafeRequest)
        );
        for bad in [
            json!({"email": "baru@example.com"}),
            json!({"email": "baru@example.com", "emailVerified": false}),
            json!({"email": "Baru@Example.com", "emailVerified": true}),
            json!({"email": "baru@example.com", "emailVerified": true, "username": "x"}),
            json!({"email": "baru@example.com", "emailVerified": true, "enabled": true}),
            json!({"email": "baru@example.com", "emailVerified": true, "attributes": {}}),
            json!({"email": "baru@example.com", "emailVerified": true, "requiredActions": []}),
            json!({"email": "baru@example.com", "emailVerified": true, "credentials": []}),
            json!({"emailVerified": true, "username": "baru@example.com"}),
            json!(["email"]),
        ] {
            assert_eq!(
                check_email_body(IdpRealm::Pasien, &bad),
                Err(KeycloakError::UnsafeRequest),
                "{bad}"
            );
        }
        assert_eq!(query_escape("a.b+c@d-e_f~g"), "a.b%2Bc%40d-e_f~g");
    }

    // trace: ADR-030 amandemen 2026-12-07 langkah 4: verifikasi sesudah PUT (email, username, emailVerified, enabled,
    // atribut sama dengan GET awal).
    #[test]
    fn email_change_applied_checks_every_planned_field() {
        let snap = |v: serde_json::Value| KcUserSnapshot::parse(v.to_string().as_bytes()).unwrap();
        let before = snap(
            json!({"id": "u1", "username": "lama@example.com", "email": "lama@example.com",
            "emailVerified": true, "enabled": true, "attributes": {"rs_intent_id": ["a"]}}),
        );
        let good = snap(
            json!({"id": "u1", "username": "baru@example.com", "email": "baru@example.com",
            "emailVerified": true, "enabled": true, "attributes": {"rs_intent_id": ["a"]}}),
        );
        assert!(before.email_change_applied(&good, "baru@example.com"));
        assert!(good.email_is("BARU@example.com"));
        for bad in [
            json!({"id": "u1", "username": "lama@example.com", "email": "baru@example.com",
                "emailVerified": true, "enabled": true, "attributes": {"rs_intent_id": ["a"]}}),
            json!({"id": "u1", "username": "baru@example.com", "email": "baru@example.com",
                "emailVerified": false, "enabled": true, "attributes": {"rs_intent_id": ["a"]}}),
            json!({"id": "u1", "username": "baru@example.com", "email": "baru@example.com",
                "emailVerified": true, "enabled": false, "attributes": {"rs_intent_id": ["a"]}}),
            json!({"id": "u1", "username": "baru@example.com", "email": "baru@example.com",
                "emailVerified": true, "enabled": true, "attributes": {"rs_intent_id": ["b"]}}),
        ] {
            assert!(
                !before.email_change_applied(&snap(bad.clone()), "baru@example.com"),
                "{bad}"
            );
        }
    }

    // trace: US-110 AC1 (SRC-275; representasi sesi 26.8.2): milidetik epoch, clientId urut tanpa duplikat, IP tidak ke
    // Debug, ID sesi berpola tidak aman ditolak.
    #[test]
    fn session_representation_parses_only_listed_fields() {
        let body = serde_json::json!([{
            "id": "0b6f1a8e-3c1d-4d7e-9a55-2c8f1e0d9b11", "username": "pasien@example.com",
            "userId": "u-1", "ipAddress": "203.0.113.9", "start": 1_765_000_000_000_i64,
            "lastAccess": 1_765_000_060_000_i64, "rememberMe": false,
            "clients": {"c2": "rs-pasien-mobile", "c1": "rs-pasien-mobile", "c3": "bad client"}
        }]);
        let reps: Vec<KcSessionRep> = serde_json::from_value(body).unwrap();
        let d = reps.into_iter().next().unwrap().into_detail().unwrap();
        assert_eq!(d.client_ids, vec!["rs-pasien-mobile".to_string()]);
        assert_eq!(d.started_at.unwrap().unix_timestamp(), 1_765_000_000);
        assert_eq!(d.last_access_at.unwrap().unix_timestamp(), 1_765_000_060);
        assert_eq!(d.ip_address.as_ref().unwrap().expose(), "203.0.113.9");
        let dbg = format!("{d:?}");
        assert!(
            !dbg.contains("203.0.113.9") && !dbg.contains("pasien@"),
            "{dbg}"
        );
        let bad: KcSessionRep =
            serde_json::from_value(serde_json::json!({"id": "a/../b"})).unwrap();
        assert!(bad.into_detail().is_err());
        let bare: KcSessionRep =
            serde_json::from_value(serde_json::json!({"id": "abc", "start": 0})).unwrap();
        let bare = bare.into_detail().unwrap();
        assert!(
            bare.started_at.is_none() && bare.ip_address.is_none() && bare.client_ids.is_empty()
        );
    }
}
