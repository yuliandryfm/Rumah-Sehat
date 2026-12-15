//! Klien integrasi rekanan di Partner Integration API v1 (US-1401, US-1402; modul kritis T1 ADR-014 butir 3,
//! ADR-012 butir 5, KEPUTUSAN-128, threat model INT-01, INT-02, KC-03).
//!
//! - Endpoint [`crate::Policy::PartnerClient`] hanya di namespace [`PARTNER_API_PATH_PREFIX`] (`/partner/v1`,
//!   KEPUTUSAN-120), dan endpoint terautentikasi di namespace itu hanya untuk klien integrasi. Ditegakkan saat start
//!   oleh [`crate::PolicyRouter::finish`].
//! - Token wajib dari realm `integrasi` (OAuth 2.0 client credentials, ADR-014 butir 3). Klien (`azp`) dipetakan ke
//!   rekanan lewat [`IntegrationClientResolver`] (DD A18.1 `integration_client`) di setiap permintaan, tanpa cache,
//!   sehingga pencabutan klien berlaku pada permintaan berikutnya. ID rekanan **selalu** dari klien terautentikasi,
//!   tidak pernah dari isi pesan (ADR-014 butir 3, ADR-012 butir 5).
//! - Kredensial salah (token tidak sah, realm lain, klien tidak dikenal atau dicabut) dijawab `401` `2001` seragam dan
//!   dicatat sebagai kejadian keamanan `partner_credential_invalid` (US-1402 AC3, ADR-010).
//! - [`PartnerScope`] hanya dibangun crate ini (field privat); repository data per rekanan menerimanya sebagai parameter
//!   wajib (KEPUTUSAN-128), sehingga query tanpa batas rekanan menjadi galat compile.
//! - Tanpa pembaca klien yang dipasang ([`crate::Enforcement::with_partner_clients`]), endpoint klien integrasi dijawab
//!   `404` `3001` seperti rute tidak dikenal (API belum diaktifkan di lingkungan itu).

use crate::principal::ResolveError;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::Response;
use foundation::{CorrelationId, Uuid};
use std::fmt;
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;

/// Awalan path Partner Integration API v1 (ADR-014 butir 1, KEPUTUSAN-120).
pub const PARTNER_API_PATH_PREFIX: &str = "/partner/v1/";

/// Apakah pola path `path` berada di namespace Partner Integration API.
pub fn is_partner_api_path(path: &str) -> bool {
    path.starts_with(PARTNER_API_PATH_PREFIX) || path == "/partner/v1"
}

/// Klien integrasi aktif yang dipetakan dari `client_id` Keycloak (DD A18.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntegrationClientRecord {
    /// `integration_client.id`.
    pub integration_client_id: Uuid,
    /// `integration_client.partner_id`.
    pub partner_id: Uuid,
}

/// Future hasil [`IntegrationClientResolver::active_client`].
pub type IntegrationClientFuture<'a> = Pin<
    Box<dyn Future<Output = Result<Option<IntegrationClientRecord>, ResolveError>> + Send + 'a>,
>;

/// Pembaca klien integrasi. Implementasi database ada di modul `integration_gateway` backend.
///
/// Wajib membaca PostgreSQL langsung di setiap permintaan (tanpa cache). `Ok(None)` = klien tidak dikenal, dicabut,
/// terhapus lunak, atau rekanannya tidak lagi boleh memakai API; galat → `503`, tidak pernah dilewatkan.
pub trait IntegrationClientResolver: Send + Sync {
    /// Klien aktif dengan `client_id` Keycloak `idp_client_id`.
    fn active_client<'a>(&'a self, idp_client_id: &'a str) -> IntegrationClientFuture<'a>;
}

/// Cakupan tenant rekanan (KEPUTUSAN-128): `partner_id` dari kredensial, bukan dari permintaan. Hanya dibangun crate ini.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PartnerScope {
    partner_id: Uuid,
}

impl PartnerScope {
    /// `partner.id` pemanggil.
    pub fn partner_id(&self) -> Uuid {
        self.partner_id
    }
}

impl fmt::Debug for PartnerScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartnerScope")
            .field("partner_id", &self.partner_id)
            .finish()
    }
}

/// Klien integrasi rekanan yang lolos autentikasi (realm `integrasi`) dan pemetaan klien. Dipasang middleware penegak;
/// handler mengambilnya dengan ekstraktor [`PartnerClient`].
#[derive(Clone)]
pub struct PartnerClient {
    scope: PartnerScope,
    integration_client_id: Uuid,
    correlation_id: CorrelationId,
    client_ip: Option<IpAddr>,
}

impl PartnerClient {
    pub(crate) fn new(
        record: IntegrationClientRecord,
        correlation_id: CorrelationId,
        client_ip: Option<IpAddr>,
    ) -> Self {
        Self {
            scope: PartnerScope {
                partner_id: record.partner_id,
            },
            integration_client_id: record.integration_client_id,
            correlation_id,
            client_ip,
        }
    }

    /// Cakupan rekanan untuk repository data per rekanan.
    pub fn scope(&self) -> &PartnerScope {
        &self.scope
    }

    /// `partner.id` pemanggil (dari kredensial).
    pub fn partner_id(&self) -> Uuid {
        self.scope.partner_id
    }

    /// `integration_client.id` pemanggil (kunci idempotensi per klien, DD A18.3).
    pub fn integration_client_id(&self) -> Uuid {
        self.integration_client_id
    }

    /// ID korelasi permintaan.
    pub fn correlation_id(&self) -> CorrelationId {
        self.correlation_id
    }

    /// Alamat IP klien bila middleware IP klien terpasang.
    pub fn client_ip(&self) -> Option<IpAddr> {
        self.client_ip
    }
}

impl fmt::Debug for PartnerClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartnerClient")
            .field("partner_id", &self.scope.partner_id)
            .field("integration_client_id", &self.integration_client_id)
            .field("correlation_id", &self.correlation_id)
            .finish_non_exhaustive()
    }
}

/// Mengambil [`PartnerClient`] yang dipasang middleware penegak. Tidak ada (endpoint bukan klien integrasi atau middleware
/// tidak terpasang) = kesalahan pemrograman → `500`, tidak pernah dilewatkan.
impl<S> FromRequestParts<S> for PartnerClient
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        if let Some(c) = parts.extensions.get::<PartnerClient>() {
            return Ok(c.clone());
        }
        tracing::error!("partner_client_missing");
        Err(authn::missing_context_response(parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partner_api_namespace_is_exactly_partner_v1() {
        assert!(is_partner_api_path("/partner/v1/slot-changes"));
        assert!(is_partner_api_path("/partner/v1"));
        assert!(!is_partner_api_path("/partner/v2/slot-changes"));
        assert!(!is_partner_api_path("/partner/v1x/slots"));
        assert!(!is_partner_api_path("/portal/v1/partner/v1"));
        assert!(!is_partner_api_path("/backoffice/v1/partners"));
    }

    #[test]
    fn scope_comes_only_from_the_resolved_client_record() {
        let record = IntegrationClientRecord {
            integration_client_id: Uuid::from_u128(1),
            partner_id: Uuid::from_u128(2),
        };
        let c = PartnerClient::new(record, CorrelationId::default(), None);
        assert_eq!(c.partner_id(), Uuid::from_u128(2));
        assert_eq!(c.scope().partner_id(), Uuid::from_u128(2));
        assert_eq!(c.integration_client_id(), Uuid::from_u128(1));
        let s = format!("{c:?}");
        assert!(s.contains("partner_id"));
    }
}
