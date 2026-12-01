//! Modul `payment` (kode modul 08 "Pembayaran", docs/04-arsitektur.md §3; coding-standards §1.3). T1
//! (ADR-015; verifikasi notifikasi penyedia ADR-014/NFR-INT-04).
//!
//! US-802 slice 1 (CR-047 gelombang 1): port adaptor payment gateway, aturan status percobaan pembayaran dan
//! penilaian dana masuk, verifikasi notifikasi HTTP DOKU non-SNAP, dan penyimpanan notifikasi terverifikasi
//! yang idempoten (`payment_gateway_notification`, DD A12.4). Endpoint notifikasi, pembuatan pembayaran,
//! dan job pemrosesan menyusul (TD-126, TD-127). Submodul privat; hanya `api` yang terlihat dari luar.

pub mod api;
mod doku;
mod domain;
mod error;
mod gateway;
mod json_text;
mod repo;
mod service;
