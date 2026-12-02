//! Envelope respons API ADR-034 dan registry `rc` (docs/05-response-codes.md).
//!
//! Isi: [`ResponseCode`] dan [`codes`] (semua kode respons), [`Success`], [`ItemList`], [`ItemPage`], [`Meta`],
//! [`ErrorBody`], [`FieldError`], trait [`ApiError`] (pemetaan galat ke HTTP dan kode), enum
//! [`CommonError`], dan [`registry`] (pembaca tabel registry untuk pemeriksaan otomatis).
//!
//! Crate ini tidak bergantung pada framework HTTP; adaptor axum ada di lapisan aplikasi.

mod body;
mod code;
mod error;
pub mod registry;

pub use body::{
    CONTENT_TYPE_JSON, ErrorBody, FALLBACK_CONTENT_TYPE, FALLBACK_INTERNAL_BODY,
    FALLBACK_NOT_FOUND_BODY, FieldError, ItemList, ItemPage, Meta, Success,
};
pub use code::{ResponseCode, codes};
pub use error::{ApiError, CommonError};
pub use http::StatusCode;
