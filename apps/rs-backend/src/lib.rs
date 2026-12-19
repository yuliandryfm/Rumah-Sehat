//! Backend Ruang Sehat (F1-T11): satu biner dengan subcommand `api`, `worker`, `audit-relay`,
//! `audit-verify`, dan `email-relay` (docs/coding-standards.md §1.1, KEPUTUSAN-89): `api`, `worker` (F1-T34,
//! pengambil event Keycloak di modul `identity`), `audit-relay` (F1-T24, relay audit di crate `audit`),
//! `audit-verify` (F1-T25, crate `audit-store`), dan `email-relay` (F1-T36, ADR-026: crate `email-relay` +
//! adaptor `ses`).
//!
//! F1-T65: `bootstrap-super-admin` ([`admin_bootstrap`], US-208 AC4).
//!
//! Lapisan: [`cli`] (pemilihan subcommand dan siklus hidup proses), [`config`] (konfigurasi bertipe),
//! [`access_audit`] (event E-05 hasil gagal untuk penolakan akses ke data sensitif, F1-T38),
//! [`app`] (perakitan router, middleware, fallback), [`http_support`] (adaptor envelope ADR-034 ke
//! axum), [`modules`] (modul bisnis dan platform), [`openapi`] (pembangkitan spesifikasi, ADR-022),
//! [`rate_limit`] (batas laju endpoint publik, F1-T94), [`response_guard`] (penangan galat global, ADR-034).

pub mod access_audit;
pub mod admin_bootstrap;
pub mod app;
mod backoffice_apps;
pub mod cli;
pub mod config;
pub mod http_support;
pub mod modules;
pub mod openapi;
pub mod rate_limit;
pub mod response_guard;
