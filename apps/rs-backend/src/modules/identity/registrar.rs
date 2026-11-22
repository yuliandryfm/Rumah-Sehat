//! Klien Admin REST Keycloak untuk pendaftaran pasien di realm `pasien` (F1-T50, F1-T51; ADR-011 butir 6).
//!
//! Klien layanan `rs-backend-registrar` (client credentials, `fullScopeAllowed` mati, cakupan bawaan
//! `kc-admin-api`, scope mapping dan peran efektif persis `realm-management/manage-users`; konfigurasi di
//! `infra/keycloak/realms/pasien.json`, diperiksa `scripts/keycloak-check.sh`). Keycloak 26.8.2 tidak punya peran
//! yang lebih sempit untuk membuat user: `UsersResource.createUser` mewajibkan `users().requireManage()`, dan jalur
//! satu-satunya tanpa peran itu (izin admin rinci `manage-members` grup) mencakup populasi yang sama di realm
//! `pasien` (SRC-640, SRC-643; TD-30).
//!
//! Operasi sengaja sedikit dan berbasis ID:
//! - [`RegistrarClient::create_user`]: `POST /admin/realms/pasien/users` (email = username, `emailVerified`
//!   false, required action `VERIFY_EMAIL`, password tidak sementara, atribut [`REGISTRATION_ID_ATTRIBUTE`] = ID
//!   permintaan pendaftaran). 201 + `Location` → ID user; 409 → email sudah terdaftar; 400 kebijakan password →
//!   kunci pesan Keycloak dari daftar izin (SRC-640, SRC-644).
//! - [`RegistrarClient::find_user_by_email`]: `GET /admin/realms/pasien/users?email=..&exact=true` (SRC-640).
//! - [`RegistrarClient::find_user_by_registration_id`]: `GET /admin/realms/pasien/users?q=rs_registration_id:<id>
//!   &exact=true` (atribut kustom dicocokkan persis tanpa membedakan huruf: `SearchQueryUtils.getFields`,
//!   `JpaUserProvider` 26.8.2, SRC-649). Dipakai saat jawaban `create_user` hilang (habis waktu, 5xx): user yang
//!   mungkin sudah dibuat permintaan itu ditemukan lewat ID permintaannya dan dihapus berdasarkan ID-nya.
//! - [`RegistrarClient::send_verify_email`]: `PUT /admin/realms/pasien/users/{id}/send-verify-email` dengan
//!   `client_id` dan `lifespan` detik (SRC-641). Email dikirim Keycloak lewat relay ADR-026.
//! - [`RegistrarClient::delete_user`]: `DELETE /admin/realms/pasien/users/{id}` untuk kompensasi, hanya untuk ID
//!   yang dibuat permintaan itu sendiri (US-101 AC1b, KEPUTUSAN-201). 404 = sudah tidak ada.
//!
//! Password hanya ada di badan permintaan `create_user` (dibungkus `Sensitive`), tidak pernah di log, galat, atau
//! `Debug`. Isi respons Keycloak tidak diteruskan ke pemanggil kecuali kunci pesan kebijakan password yang
//! dicocokkan ke daftar izin.

use super::domain::IdpRealm;
use super::keycloak::{
    Body, CachedToken, KeycloakAddress, KeycloakError, RealmCredential, Transport, form_encode,
};
use foundation::{Clock, Sensitive, Uuid};
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::fmt;
use std::time::Duration;
use tokio::sync::Mutex;

/// `client_id` bawaan klien layanan pendaftaran (`infra/keycloak/realms/pasien.json`).
pub const DEFAULT_REGISTRAR_CLIENT_ID: &str = "rs-backend-registrar";

/// Batas ukuran respons Admin REST user (byte).
const MAX_USER_BYTES: usize = 64 * 1024;

/// Atribut user Keycloak berisi ID permintaan pendaftaran (UUIDv7 acak per permintaan). Dideklarasikan di profil
/// user realm `pasien` (`infra/keycloak/realms/pasien.json`): hanya admin yang dapat melihat dan mengubahnya,
/// sehingga tidak tampil di konsol akun pasien. Bukan data pribadi.
pub const REGISTRATION_ID_ATTRIBUTE: &str = "rs_registration_id";

/// Aturan kebijakan password realm yang ditolak Keycloak (kunci pesan `PolicyError`, SRC-644).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordRule {
    /// `invalidPasswordMinLengthMessage`.
    MinLength,
    /// `invalidPasswordMaxLengthMessage`.
    MaxLength,
    /// `invalidPasswordNotEmailMessage`.
    NotEmail,
    /// `invalidPasswordBlacklistedMessage` (kebijakan daftar tolak; belum aktif di realm, TD-16).
    Blacklisted,
    /// Kunci kebijakan lain (tidak dikenal backend).
    Other,
}

impl PasswordRule {
    fn from_key(key: &str) -> Self {
        match key {
            "invalidPasswordMinLengthMessage" => Self::MinLength,
            "invalidPasswordMaxLengthMessage" => Self::MaxLength,
            "invalidPasswordNotEmailMessage" => Self::NotEmail,
            "invalidPasswordBlacklistedMessage" => Self::Blacklisted,
            _ => Self::Other,
        }
    }
}

/// Hasil pembuatan user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateOutcome {
    /// User dibuat dengan ID ini.
    Created(Uuid),
    /// Email (= username) sudah dipakai user lain di realm (409).
    Exists,
    /// Password ditolak kebijakan realm (400).
    PasswordRejected(PasswordRule),
    /// Isian ditolak validasi profil Keycloak (400 lain).
    Rejected,
}

/// User Keycloak hasil pencarian email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KcUser {
    /// ID user.
    pub id: Uuid,
    /// Email sudah terverifikasi.
    pub email_verified: bool,
}

/// Hasil pengiriman email verifikasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// Keycloak menerima dan mengirim email (204).
    Sent,
    /// User tidak ada lagi (404) atau ditolak permanen (400: user nonaktif, tanpa email, klien tidak sah).
    Rejected,
}

#[derive(Deserialize)]
struct OAuthError {
    error: Option<String>,
}

#[derive(Deserialize)]
struct UserWithAttributes {
    id: String,
    #[serde(default)]
    attributes: std::collections::HashMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct UserBrief {
    id: String,
    email: Option<String>,
    #[serde(rename = "emailVerified")]
    email_verified: Option<bool>,
}

/// Klien Admin REST pendaftaran di realm `pasien`.
pub struct RegistrarClient {
    transport: Transport,
    credential: RealmCredential,
    token: Mutex<Option<CachedToken>>,
}

impl fmt::Debug for RegistrarClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegistrarClient")
            .field("transport", &self.transport)
            .field("client_id", &self.credential.client_id)
            .finish_non_exhaustive()
    }
}

const REALM: IdpRealm = IdpRealm::Pasien;

impl RegistrarClient {
    /// Klien untuk `addr` dengan kredensial klien layanan pendaftaran.
    pub fn new(
        addr: KeycloakAddress,
        timeout: Duration,
        credential: RealmCredential,
    ) -> Result<Self, super::keycloak::InvalidKeycloakAddress> {
        Ok(Self {
            transport: Transport::new(addr, timeout)?,
            credential,
            token: Mutex::new(None),
        })
    }

    async fn bearer(&self, clock: &dyn Clock) -> Result<Sensitive<String>, KeycloakError> {
        let now = clock.now();
        let mut slot = self.token.lock().await;
        if let Some(t) = slot.as_ref()
            && t.valid_until > now
        {
            return Ok(t.value.clone());
        }
        let fresh = self
            .transport
            .client_token(REALM, &self.credential, now)
            .await?;
        let value = fresh.value.clone();
        *slot = Some(fresh);
        Ok(value)
    }

    /// Satu panggilan Admin REST dengan token; token dicoba ulang sekali bila ditolak (401).
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Sensitive<Vec<u8>>>,
        clock: &dyn Clock,
    ) -> Result<super::keycloak::Reply, KeycloakError> {
        for attempt in 0..2 {
            let token = self.bearer(clock).await?;
            let reply = self
                .transport
                .send(
                    method.clone(),
                    path,
                    Some(&token),
                    body.clone().map(Body::Json),
                    MAX_USER_BYTES,
                )
                .await?;
            if reply.status == StatusCode::UNAUTHORIZED && attempt == 0 {
                *self.token.lock().await = None;
                continue;
            }
            return Ok(reply);
        }
        Err(KeycloakError::Status(StatusCode::UNAUTHORIZED.as_u16()))
    }

    /// Membuat user pasien: username = email (realm email-sebagai-username), `enabled`, `emailVerified` false,
    /// required action `VERIFY_EMAIL`, password tidak sementara, atribut [`REGISTRATION_ID_ATTRIBUTE`] =
    /// `registration_id`. `email` sudah dinormalisasi pemanggil.
    pub async fn create_user(
        &self,
        email: &str,
        password: &Sensitive<String>,
        registration_id: Uuid,
        clock: &dyn Clock,
    ) -> Result<CreateOutcome, KeycloakError> {
        let body = json!({
            "username": email,
            "email": email,
            "enabled": true,
            "emailVerified": false,
            "requiredActions": ["VERIFY_EMAIL"],
            "attributes": {REGISTRATION_ID_ATTRIBUTE: [registration_id.hyphenated().to_string()]},
            "credentials": [{"type": "password", "value": password.expose(), "temporary": false}],
        });
        let bytes = serde_json::to_vec(&body).map_err(|_| KeycloakError::Json)?;
        let path = format!("/admin/realms/{}/users", REALM.as_str());
        let reply = self
            .call(Method::POST, &path, Some(Sensitive::new(bytes)), clock)
            .await?;
        match reply.status {
            StatusCode::CREATED => {
                let id = reply
                    .location
                    .as_deref()
                    .and_then(|l| l.rsplit('/').next())
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or(KeycloakError::Json)?;
                Ok(CreateOutcome::Created(id))
            }
            StatusCode::CONFLICT => Ok(CreateOutcome::Exists),
            StatusCode::BAD_REQUEST => {
                let key = serde_json::from_slice::<OAuthError>(&reply.body)
                    .ok()
                    .and_then(|e| e.error);
                Ok(match key.as_deref() {
                    Some(k) if k.starts_with("invalidPassword") => {
                        CreateOutcome::PasswordRejected(PasswordRule::from_key(k))
                    }
                    _ => CreateOutcome::Rejected,
                })
            }
            s => Err(KeycloakError::Status(s.as_u16())),
        }
    }

    /// Mencari user dengan email persis `email` (sudah dinormalisasi). `None` bila tidak ada.
    pub async fn find_user_by_email(
        &self,
        email: &str,
        clock: &dyn Clock,
    ) -> Result<Option<KcUser>, KeycloakError> {
        let path = format!(
            "/admin/realms/{}/users?email={}&exact=true&briefRepresentation=true&first=0&max=2",
            REALM.as_str(),
            form_encode(email)
        );
        let reply = self.call(Method::GET, &path, None, clock).await?;
        if reply.status != StatusCode::OK {
            return Err(KeycloakError::Status(reply.status.as_u16()));
        }
        let users: Vec<UserBrief> =
            serde_json::from_slice(&reply.body).map_err(|_| KeycloakError::Json)?;
        // Email unik di realm (`duplicateEmailsAllowed` false); hasil lain dari pencocokan persis diabaikan.
        let found = users.into_iter().find(|u| {
            u.email
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(email))
        });
        match found {
            None => Ok(None),
            Some(u) => Ok(Some(KcUser {
                id: Uuid::parse_str(&u.id).map_err(|_| KeycloakError::Json)?,
                email_verified: u.email_verified.unwrap_or(false),
            })),
        }
    }

    /// Mencari user yang dibuat permintaan pendaftaran `registration_id` (atribut
    /// [`REGISTRATION_ID_ATTRIBUTE`]). `None` bila tidak ada. Hasil diperiksa ulang terhadap nilai atribut di
    /// representasi lengkap, sehingga hanya user dengan ID permintaan itu persis yang dikembalikan.
    pub async fn find_user_by_registration_id(
        &self,
        registration_id: Uuid,
        clock: &dyn Clock,
    ) -> Result<Option<Uuid>, KeycloakError> {
        let wanted = registration_id.hyphenated().to_string();
        let query = format!("{REGISTRATION_ID_ATTRIBUTE}:{wanted}");
        let path = format!(
            "/admin/realms/{}/users?q={}&exact=true&briefRepresentation=false&first=0&max=2",
            REALM.as_str(),
            form_encode(&query)
        );
        let reply = self.call(Method::GET, &path, None, clock).await?;
        if reply.status != StatusCode::OK {
            return Err(KeycloakError::Status(reply.status.as_u16()));
        }
        let users: Vec<UserWithAttributes> =
            serde_json::from_slice(&reply.body).map_err(|_| KeycloakError::Json)?;
        let found = users.into_iter().find(|u| {
            u.attributes
                .get(REGISTRATION_ID_ATTRIBUTE)
                .is_some_and(|v| v.len() == 1 && v.iter().all(|x| *x == wanted))
        });
        match found {
            None => Ok(None),
            Some(u) => Uuid::parse_str(&u.id)
                .map(Some)
                .map_err(|_| KeycloakError::Json),
        }
    }

    /// Meminta Keycloak mengirim email verifikasi ke user `user_id` dengan tautan berumur `lifespan` dan
    /// klien `client_id` (SRC-641). Kegagalan pengiriman email di Keycloak (relay/SES) = galat sementara.
    pub async fn send_verify_email(
        &self,
        user_id: Uuid,
        client_id: &str,
        lifespan: Duration,
        clock: &dyn Clock,
    ) -> Result<SendOutcome, KeycloakError> {
        let path = format!(
            "/admin/realms/{}/users/{}/send-verify-email?client_id={}&lifespan={}",
            REALM.as_str(),
            user_id,
            form_encode(client_id),
            lifespan.as_secs()
        );
        let reply = self.call(Method::PUT, &path, None, clock).await?;
        match reply.status {
            StatusCode::NO_CONTENT => Ok(SendOutcome::Sent),
            StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST => Ok(SendOutcome::Rejected),
            s => Err(KeycloakError::Status(s.as_u16())),
        }
    }

    /// Menghapus user `user_id` (kompensasi). 204 atau 404 = tidak ada lagi.
    pub async fn delete_user(&self, user_id: Uuid, clock: &dyn Clock) -> Result<(), KeycloakError> {
        let path = format!("/admin/realms/{}/users/{}", REALM.as_str(), user_id);
        let reply = self.call(Method::DELETE, &path, None, clock).await?;
        match reply.status {
            StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => Ok(()),
            s => Err(KeycloakError::Status(s.as_u16())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_rule_keys_follow_keycloak_policy_providers() {
        assert_eq!(
            PasswordRule::from_key("invalidPasswordMinLengthMessage"),
            PasswordRule::MinLength
        );
        assert_eq!(
            PasswordRule::from_key("invalidPasswordMaxLengthMessage"),
            PasswordRule::MaxLength
        );
        assert_eq!(
            PasswordRule::from_key("invalidPasswordNotEmailMessage"),
            PasswordRule::NotEmail
        );
        assert_eq!(
            PasswordRule::from_key("invalidPasswordHistoryMessage"),
            PasswordRule::Other
        );
    }

    #[test]
    fn debug_hides_secret() {
        let c = RegistrarClient::new(
            "http://127.0.0.1:18081".parse().unwrap(),
            Duration::from_secs(1),
            RealmCredential {
                client_id: DEFAULT_REGISTRAR_CLIENT_ID.into(),
                secret: Sensitive::new("rahasia-registrar-uji".into()),
            },
        )
        .unwrap();
        assert!(!format!("{c:?}").contains("rahasia"));
    }
}
