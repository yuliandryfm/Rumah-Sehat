//! Middleware penegak kebijakan dan ekstraktor [`Principal`].
//!
//! Urutan per permintaan (ADR-012 butir 1 dan 4, coding-standards §5.4 dan §7.3):
//! 1. Tanpa `MatchedPath` (rute tidak dikenal) atau tanpa kebijakan terdaftar → `404` (default deny;
//!    sama dengan rute yang tidak ada). Bila permintaan itu `POST`/`PUT`/`PATCH`/`DELETE` ke jalur audit
//!    (US-1504 AC2, F1-T68): token diperiksa (gagal → `401`), lalu `404`, dan keduanya mencatat security
//!    log `audit_modification_attempt`.
//! 2. Kebijakan publik → diteruskan.
//! 3. Token divalidasi `authn` (gagal → `401`, JWKS tidak tersedia → `503`).
//! 4. Realm token harus realm salah satu jenis akun kebijakan (realm lain → `401` + security log
//!    `access_denied` (`realm_not_accepted`), TD-37).
//! 5. Akun dicari resolver: tidak ada, belum aktif, atau realm akun berbeda → `401` `2001`; akun
//!    nonaktif → `401` `2004` (KU-10 bagian sesi, layar "Akun nonaktif"); resolver gagal → `503`. Akun realm
//!    `korporat` yang belum aktif diputuskan setelah langkah 6: sesi dicabut `2001`, tanpa keanggotaan aktif
//!    `2001`, perusahaan nonaktif `2004`, selain itu `401` `2007` (KEPUTUSAN-855, KEPUTUSAN-857).
//! 6. Sesi diperiksa penjaga sesi: dicabut (keluar, dicabut admin, penonaktifan, perubahan peran) →
//!    `401` `2001` (US-103 AC5, ADR-011 butir 8); penjaga gagal → `503`. Status akun diperiksa lebih
//!    dulu supaya sesi akun yang dinonaktifkan (sesinya juga dicabut) tetap menampilkan layar "Akun
//!    nonaktif".
//! 7. Jenis akun dan sub-peran admin dievaluasi: tidak diizinkan → `403` + security log
//!    `access_denied` (`role_not_allowed`).
//! 8. HR perusahaan (F1-T100, ADR-028 butir 1): keanggotaan aktif dibaca [`CorporateScopeResolver`] langsung
//!    dari database: tanpa keanggotaan aktif → `401` `2001`; perusahaan nonaktif → `401` `2004`
//!    (US-1904 AC5, US-1916 AC2); perusahaan belum Aktif di endpoint yang mensyaratkan Aktif → `403` +
//!    security log; pembaca gagal → `503`. Lolos → [`crate::CorporateScope`] dipasang di extensions.
//! 9. [`AuthContext`] dan [`Principal`] dipasang di extensions, handler dijalankan.
//!
//! Endpoint klien integrasi rekanan ([`Policy::PartnerClient`], US-1401, ADR-014 butir 3) memakai urutan sendiri
//! setelah langkah 1: pembaca klien tidak dipasang → `404` (API tidak diaktifkan); token tidak sah → `401` (JWKS
//! tidak tersedia `503`); realm bukan `integrasi` → `401` + `access_denied` (`realm_not_accepted`); klien (`azp`)
//! tidak dikenal, dicabut, atau rekanannya tidak boleh memakai API → `401` `2001`; pembaca gagal → `503`. Semua
//! penolakan kredensial dicatat security log `partner_credential_invalid` (US-1402 AC3). Lolos → [`PartnerClient`]
//! dipasang di extensions. Tanpa [`Principal`], resolver akun, atau penjaga sesi: klien integrasi bukan akun
//! manusia.

use crate::audit_guard;
use crate::corporate::{CorporateScopeResolver, decide};
use crate::denial::ClientIp;
use crate::partner_client::{IntegrationClientResolver, PartnerClient};
use crate::policy::Policy;
use crate::principal::Principal;
use crate::registry::PolicyRegistry;
use crate::role::{AccountStatus, AccountType};
use crate::router::Authentication;
use authn::{AuthError, ErrorRenderer, RequestRenderer, missing_context_response};
use axum::extract::{FromRequestParts, MatchedPath, Request, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use envelope::{CommonError, FALLBACK_CONTENT_TYPE, FALLBACK_NOT_FOUND_BODY};
use foundation::CorrelationId;
use observability::security::{self, AccessDenial};
use std::sync::Arc;

/// Keadaan middleware penegak.
pub(crate) struct EnforcerState {
    registry: PolicyRegistry,
    authentication: Option<Authentication>,
    corporate: Option<Arc<dyn CorporateScopeResolver>>,
    partner_clients: Option<Arc<dyn IntegrationClientResolver>>,
    renderer: Arc<dyn ErrorRenderer>,
}

impl EnforcerState {
    pub(crate) fn new(
        registry: PolicyRegistry,
        authentication: Option<Authentication>,
        corporate: Option<Arc<dyn CorporateScopeResolver>>,
        partner_clients: Option<Arc<dyn IntegrationClientResolver>>,
        renderer: Arc<dyn ErrorRenderer>,
    ) -> Self {
        Self {
            registry,
            authentication,
            corporate,
            partner_clients,
            renderer,
        }
    }
}

fn correlation(parts_ext: &axum::http::Extensions) -> CorrelationId {
    parts_ext
        .get::<CorrelationId>()
        .copied()
        .unwrap_or_default()
}

/// Fallback router (jaring pengaman): permintaan ke rute tidak dikenal sudah dijawab `404` oleh
/// middleware sebelum mencapai fallback.
pub(crate) async fn deny_fallback() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(CONTENT_TYPE, FALLBACK_CONTENT_TYPE)],
        FALLBACK_NOT_FOUND_BODY,
    )
        .into_response()
}

/// Percobaan ubah/hapus audit log ke jalur tanpa kebijakan (US-1504 AC2, [`audit_guard`]): selalu ditolak
/// dan dicatat security log `audit_modification_attempt`. Tanpa token atau token tidak sah → `401` (sama
/// dengan endpoint terautentikasi lain); token sah, peran apa pun → `404` seragam dengan rute tidak ada.
/// Handler tidak pernah dijalankan. Resolver akun hanya dipakai untuk mengisi `account_id` log; galatnya
/// tidak mengubah jawaban.
async fn reject_audit_modification(
    state: &EnforcerState,
    req: Request,
    method: &'static str,
    route: &str,
) -> Response {
    let cid = correlation(req.extensions());
    let Some((auth, resolver, _, _)) = &state.authentication else {
        security::audit_modification_attempt(None, method, route, false);
        return state.renderer.render(CommonError::NotFound, cid);
    };
    let (parts, _body) = req.into_parts();
    match auth.authenticate_parts(&parts).await {
        Err(e) => {
            security::audit_modification_attempt(None, method, route, false);
            auth.reject(&parts, e)
        }
        Ok(ctx) => {
            let account_id = match resolver.resolve(&ctx).await {
                Ok(Some(record)) if record.account_type.realm() == ctx.realm() => {
                    Some(record.account_id)
                }
                _ => None,
            };
            security::audit_modification_attempt(account_id, method, route, true);
            state.renderer.render(CommonError::NotFound, cid)
        }
    }
}

/// Middleware penegak; dipasang [`crate::PolicyRouter::finish`].
pub(crate) async fn enforce(
    State(state): State<Arc<EnforcerState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let cid = correlation(req.extensions());
    let audit_attempt = audit_guard::modification_attempt(req.method(), req.uri().path());
    let Some(route) = req
        .extensions()
        .get::<MatchedPath>()
        .map(|m| m.as_str().to_string())
    else {
        if let Some(method) = audit_attempt {
            return reject_audit_modification(&state, req, method, "unmatched").await;
        }
        return state.renderer.render(CommonError::NotFound, cid);
    };
    let Some(policy) = state.registry.get(req.method(), &route).cloned() else {
        if let Some(method) = audit_attempt {
            return reject_audit_modification(&state, req, method, &route).await;
        }
        tracing::warn!(route = route.as_str(), "route_without_policy_denied");
        return state.renderer.render(CommonError::NotFound, cid);
    };
    req.extensions_mut()
        .insert(RequestRenderer::new(Arc::clone(&state.renderer)));

    let requirement = match policy {
        Policy::Public(_) => return next.run(req).await,
        Policy::PartnerClient => return enforce_partner_client(&state, req, next, &route).await,
        Policy::Require(r) => r,
    };
    let Some((auth, resolver, sessions, denials)) = &state.authentication else {
        // Dicegah pemeriksaan saat start; bila tetap terjadi, tolak.
        tracing::error!(route = route.as_str(), "authentication_not_configured");
        return state.renderer.render(CommonError::Internal, cid);
    };

    let (mut parts, body) = req.into_parts();
    let ctx = match auth.authenticate_parts(&parts).await {
        Ok(ctx) => ctx,
        Err(e) => return auth.reject(&parts, e),
    };
    if !requirement.accepts_realm(ctx.realm()) {
        // Token sah dari realm lain = akses ditolak (ADR-010: security log), jawaban tetap 401 seragam.
        security::access_denied(None, &route, AccessDenial::RealmNotAccepted);
        return auth.reject(&parts, AuthError::RealmNotAccepted);
    }
    let record = match resolver.resolve(&ctx).await {
        Ok(Some(record)) => record,
        Ok(None) => {
            tracing::info!(
                route = route.as_str(),
                reason = "account_not_found",
                "account_rejected"
            );
            return state.renderer.render(CommonError::Unauthenticated, cid);
        }
        Err(_) => {
            tracing::warn!(route = route.as_str(), "account_resolver_unavailable");
            return state.renderer.render(CommonError::Unavailable, cid);
        }
    };
    // KEPUTUSAN-855/857: akun HR realm `korporat` yang belum aktif dijawab `2007` (BFF mempertahankan sesi),
    // tetapi baru SETELAH sesi terbukti tidak dicabut (ADR-011 butir 8: sesi dicabut = `2001` dan sesi BFF
    // berakhir) dan status perusahaan dibaca (nonaktif tetap `2004`). Realm lain tetap `2001` (kontrak mobile
    // `pasien`, backoffice).
    let pending_corporate = record.account_type.realm() == ctx.realm()
        && record.status == AccountStatus::PendingActivation
        && ctx.realm() == authn::Realm::Korporat;
    let rejection = if record.account_type.realm() != ctx.realm() {
        Some(("account_realm_mismatch", CommonError::Unauthenticated))
    } else {
        match record.status {
            AccountStatus::Active => None,
            AccountStatus::Inactive => Some(("account_inactive", CommonError::AccountInactive)),
            AccountStatus::PendingActivation if pending_corporate => None,
            AccountStatus::PendingActivation => {
                Some(("account_pending_activation", CommonError::Unauthenticated))
            }
        }
    };
    if let Some((reason, error)) = rejection {
        tracing::info!(route = route.as_str(), reason = reason, "account_rejected");
        return state.renderer.render(error, cid);
    }
    match sessions.is_revoked(&ctx).await {
        Ok(false) => {}
        Ok(true) => {
            tracing::info!(
                route = route.as_str(),
                reason = "session_revoked",
                "account_rejected"
            );
            return state.renderer.render(CommonError::Unauthenticated, cid);
        }
        Err(_) => {
            tracing::warn!(route = route.as_str(), "session_guard_unavailable");
            return state.renderer.render(CommonError::Unavailable, cid);
        }
    }
    if pending_corporate {
        let (reason, error) = pending_corporate_rejection(&state, record.account_id).await;
        tracing::info!(route = route.as_str(), reason = reason, "account_rejected");
        return state.renderer.render(error, cid);
    }
    let client_ip = parts.extensions.get::<ClientIp>().map(|c| c.0);
    let principal = Principal::new(record, ctx.clone(), cid, client_ip, denials.clone());
    if !requirement.allows(&principal) {
        security::access_denied(
            Some(principal.account_id()),
            &route,
            AccessDenial::RoleNotAllowed,
        );
        return state.renderer.render(CommonError::Forbidden, cid);
    }
    if principal.account_type() == AccountType::CorporateAdmin {
        let Some(scopes) = &state.corporate else {
            // Dicegah pemeriksaan saat start; bila tetap terjadi, tolak.
            tracing::error!(route = route.as_str(), "corporate_scope_not_configured");
            return state.renderer.render(CommonError::Internal, cid);
        };
        let membership = match scopes.active_membership(principal.account_id()).await {
            Ok(m) => m,
            Err(_) => {
                tracing::warn!(route = route.as_str(), "corporate_scope_unavailable");
                return state.renderer.render(CommonError::Unavailable, cid);
            }
        };
        match decide(
            principal.clone(),
            membership,
            requirement.corporate_access(),
            requirement.corporate_super_admin(),
        ) {
            Ok(scope) => {
                parts.extensions.insert(scope);
            }
            Err(rejection) => {
                tracing::info!(
                    route = route.as_str(),
                    reason = rejection.reason,
                    "account_rejected"
                );
                if rejection.error == CommonError::Forbidden {
                    security::access_denied(
                        Some(principal.account_id()),
                        &route,
                        AccessDenial::RoleNotAllowed,
                    );
                }
                return state.renderer.render(rejection.error, cid);
            }
        }
    }
    parts.extensions.insert(ctx);
    parts.extensions.insert(principal);
    next.run(Request::from_parts(parts, body)).await
}

/// Penegakan endpoint klien integrasi rekanan (urutan di dokumentasi modul). Tidak pernah membaca isi permintaan.
async fn enforce_partner_client(
    state: &EnforcerState,
    req: Request,
    next: Next,
    route: &str,
) -> Response {
    let cid = correlation(req.extensions());
    let Some(clients) = &state.partner_clients else {
        // Partner Integration API tidak diaktifkan di lingkungan ini: sama dengan rute yang tidak ada.
        return state.renderer.render(CommonError::NotFound, cid);
    };
    let Some((auth, _, _, _)) = &state.authentication else {
        // Dicegah pemeriksaan saat start; bila tetap terjadi, tolak.
        tracing::error!(route = route, "authentication_not_configured");
        return state.renderer.render(CommonError::Internal, cid);
    };
    let (mut parts, body) = req.into_parts();
    let ctx = match auth.authenticate_parts(&parts).await {
        Ok(ctx) => ctx,
        Err(AuthError::KeysUnavailable) => return auth.reject(&parts, AuthError::KeysUnavailable),
        Err(e) => {
            security::partner_credential_invalid(None, route);
            return auth.reject(&parts, e);
        }
    };
    if ctx.realm() != authn::Realm::Integrasi {
        // Token sah dari realm akun manusia = akses ditolak (ADR-010), jawaban tetap 401 seragam.
        security::access_denied(None, route, AccessDenial::RealmNotAccepted);
        security::partner_credential_invalid(None, route);
        return auth.reject(&parts, AuthError::RealmNotAccepted);
    }
    let Some(client_id) = ctx.client_id() else {
        tracing::info!(
            route = route,
            reason = "client_id_missing",
            "partner_client_rejected"
        );
        security::partner_credential_invalid(None, route);
        return state.renderer.render(CommonError::Unauthenticated, cid);
    };
    let record = match clients.active_client(client_id).await {
        Ok(Some(record)) => record,
        Ok(None) => {
            tracing::info!(
                route = route,
                reason = "client_not_active",
                "partner_client_rejected"
            );
            security::partner_credential_invalid(None, route);
            return state.renderer.render(CommonError::Unauthenticated, cid);
        }
        Err(_) => {
            tracing::warn!(route = route, "partner_client_resolver_unavailable");
            return state.renderer.render(CommonError::Unavailable, cid);
        }
    };
    let client_ip = parts.extensions.get::<ClientIp>().map(|c| c.0);
    parts
        .extensions
        .insert(PartnerClient::new(record, cid, client_ip));
    parts.extensions.insert(ctx);
    next.run(Request::from_parts(parts, body)).await
}

/// Penolakan akun HR realm `korporat` yang belum aktif, dipanggil setelah sesi terbukti tidak dicabut
/// (KEPUTUSAN-857). Keanggotaan dibaca langsung seperti langkah 8: tanpa keanggotaan aktif `2001`, perusahaan
/// nonaktif `2004`; selain itu `2007`. Pembaca gagal `503`, tidak pernah dilewatkan.
async fn pending_corporate_rejection(
    state: &EnforcerState,
    account_id: foundation::Uuid,
) -> (&'static str, CommonError) {
    let Some(scopes) = &state.corporate else {
        return ("corporate_scope_not_configured", CommonError::Internal);
    };
    match scopes.active_membership(account_id).await {
        Err(_) => ("corporate_scope_unavailable", CommonError::Unavailable),
        Ok(None) => ("corporate_membership_missing", CommonError::Unauthenticated),
        Ok(Some(m)) if m.client_status == crate::corporate::CorporateClientStatus::Inactive => {
            ("corporate_client_inactive", CommonError::AccountInactive)
        }
        Ok(Some(_)) => (
            "account_pending_activation",
            CommonError::AccountPendingActivation,
        ),
    }
}

/// Mengambil [`Principal`] yang dipasang middleware penegak. Tidak ada (endpoint publik atau middleware
/// tidak terpasang) = kesalahan pemrograman → `500`, tidak pernah dilewatkan.
impl<S> FromRequestParts<S> for Principal
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        if let Some(p) = parts.extensions.get::<Principal>() {
            return Ok(p.clone());
        }
        tracing::error!("principal_missing");
        Err(missing_context_response(parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn router_fallback_answers_the_fixed_404_body() {
        let r = deny_fallback().await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(r.headers()[CONTENT_TYPE], FALLBACK_CONTENT_TYPE);
        let body = axum::body::to_bytes(r.into_body(), 4096).await.unwrap();
        assert_eq!(&body[..], FALLBACK_NOT_FOUND_BODY.as_bytes());
    }
}
