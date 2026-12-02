//! Bentuk isi respons `{"metadata":{"rc","message","errors"?},"data":{...}}` (docs/API-STANDARD.md, ADR-034).
//! Satu-satunya tempat bentuk itu dibuat. ID korelasi hanya di header `X-Correlation-Id` (ADR-034 butir 4).

use crate::code::{ResponseCode, codes};
use foundation::CorrelationId;
use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

/// Media type semua isi respons, sukses dan galat (ADR-034 butir 4). Berkas sukses (CSV, gambar) dikecualikan.
pub const CONTENT_TYPE_JSON: &str = "application/json";

/// Isi galat internal tetap untuk jalur yang tidak punya pembentuk respons (serialisasi gagal, middleware tidak
/// terpasang); test memeriksa kesamaannya dengan kode [`codes::INTERNAL`].
pub const FALLBACK_INTERNAL_BODY: &str =
    r#"{"metadata":{"rc":"9001","message":"Terjadi kesalahan pada sistem"},"data":{}}"#;
/// Isi `404` tetap untuk fallback router (sama alasannya; KU-03).
pub const FALLBACK_NOT_FOUND_BODY: &str =
    r#"{"metadata":{"rc":"3001","message":"Data tidak ditemukan"},"data":{}}"#;
/// Media type isi tetap di atas.
pub const FALLBACK_CONTENT_TYPE: &str = CONTENT_TYPE_JSON;

/// Pagination berbasis cursor (ADR-034 butir 3). `next_cursor` bernilai `null` bila tidak ada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

/// `data` untuk daftar tanpa paginasi: `{"items": [...]}`.
#[derive(Debug, Clone, Serialize)]
pub struct ItemList<I> {
    items: Vec<I>,
}

/// `data` untuk daftar berpaginasi kursor: `{"items": [...], "next_cursor", "has_more"}`.
#[derive(Debug, Clone, Serialize)]
pub struct ItemPage<I> {
    items: Vec<I>,
    next_cursor: Option<String>,
    has_more: bool,
}

#[derive(Serialize)]
struct Metadata<'a> {
    rc: ResponseCode,
    message: &'static str,
    #[serde(skip_serializing_if = "<[FieldError]>::is_empty")]
    errors: &'a [FieldError],
}

/// Objek kosong untuk `data` galat.
#[derive(Serialize)]
struct Empty {}

fn serialize_body<T: Serialize, S: Serializer>(
    code: ResponseCode,
    errors: &[FieldError],
    data: &T,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut s = serializer.serialize_struct("Body", 2)?;
    s.serialize_field(
        "metadata",
        &Metadata {
            rc: code,
            message: code.message(),
            errors,
        },
    )?;
    s.serialize_field("data", data)?;
    s.end()
}

/// Respons sukses. `data` harus berupa objek; daftar dibangun dengan [`Success::list`] atau [`Success::page`].
/// Aturan itu dijaga `debug_assert!` di `ApiSuccess` (rs-backend), `common::assert_envelope` di test backend
/// (setiap respons), dan skema OpenAPI.
#[derive(Debug, Clone)]
pub struct Success<T> {
    code: ResponseCode,
    data: T,
}

impl<T> Success<T> {
    /// Sukses dengan kode `code` (harus kode HTTP 2xx). Kode non-2xx adalah kesalahan pemrograman:
    /// build debug dan test gagal lewat `debug_assert!` supaya cepat ketahuan; build release jatuh ke
    /// [`codes::OK`] supaya envelope sukses tidak pernah membawa kode galat di production.
    pub fn with_code(code: ResponseCode, data: T) -> Self {
        debug_assert!(
            code.is_success(),
            "Success::with_code menerima kode non-2xx (kesalahan pemrograman)"
        );
        let code = if code.is_success() { code } else { codes::OK };
        Self { code, data }
    }

    /// HTTP 200.
    pub fn ok(data: T) -> Self {
        Self::with_code(codes::OK, data)
    }

    /// HTTP 201.
    pub fn created(data: T) -> Self {
        Self::with_code(codes::CREATED, data)
    }

    /// HTTP 202.
    pub fn accepted(data: T) -> Self {
        Self::with_code(codes::ACCEPTED, data)
    }

    /// Tidak mengubah isi: ID korelasi hanya dikirim di header (ADR-034 butir 4). Dipertahankan sementara supaya
    /// cabang yang belum digabung tetap terkompilasi (TD-150).
    #[must_use]
    pub fn with_correlation_id(self, _id: CorrelationId) -> Self {
        self
    }

    /// Kode respons.
    pub fn response_code(&self) -> ResponseCode {
        self.code
    }

    /// Kode HTTP untuk header.
    pub fn http_status(&self) -> http::StatusCode {
        self.code.http_status()
    }
}

impl<T: Serialize> Serialize for Success<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_body(self.code, &[], &self.data, serializer)
    }
}

impl Success<()> {
    /// Daftar tanpa paginasi (HTTP 200): `data.items`.
    pub fn list<I>(items: Vec<I>) -> Success<ItemList<I>> {
        Success::ok(ItemList { items })
    }

    /// Daftar berpaginasi kursor (HTTP 200): `data.items`, `data.next_cursor`, `data.has_more`.
    pub fn page<I>(items: Vec<I>, meta: Meta) -> Success<ItemPage<I>> {
        Success::ok(ItemPage {
            items,
            next_cursor: meta.next_cursor,
            has_more: meta.has_more,
        })
    }
}

/// Galat per isian (KU-01): `field` path isian, `message` Bahasa Indonesia untuk pengguna, `code` snake_case Inggris.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    pub field: String,
    pub message: String,
    pub code: String,
}

impl FieldError {
    pub fn new(
        field: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            field: field.into(),
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Respons galat. Pesan diambil dari kode, bukan dari galat sumber, sehingga pesan teknis tidak dapat bocor.
/// `data` selalu objek kosong.
#[derive(Debug, Clone)]
pub struct ErrorBody {
    code: ResponseCode,
    errors: Vec<FieldError>,
}

impl ErrorBody {
    /// Membuat galat dengan `code`. Kode sukses (2xx) adalah kesalahan pemrograman: build debug dan test gagal lewat
    /// `debug_assert!`; build release menggantinya dengan [`codes::INTERNAL`] agar galat tidak tampak sukses.
    /// Parameter ID korelasi dan awalan URI tidak dipakai lagi (TD-150).
    pub fn new(code: ResponseCode, _correlation_id: CorrelationId, _type_base: &str) -> Self {
        debug_assert!(
            !code.is_success(),
            "ErrorBody::new menerima kode 2xx (kesalahan pemrograman)"
        );
        let code = if code.is_success() {
            codes::INTERNAL
        } else {
            code
        };
        Self {
            code,
            errors: Vec::new(),
        }
    }

    /// Menambahkan galat per isian.
    #[must_use]
    pub fn with_errors(mut self, errors: Vec<FieldError>) -> Self {
        self.errors = errors;
        self
    }

    /// Kode respons.
    pub fn response_code(&self) -> ResponseCode {
        self.code
    }

    /// Kode HTTP untuk header.
    pub fn http_status(&self) -> http::StatusCode {
        self.code.http_status()
    }
}

impl Serialize for ErrorBody {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_body(self.code, &self.errors, &Empty {}, serializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn cid() -> CorrelationId {
        CorrelationId::parse("01936f8e-9c01-7e02-8f03-1a2b3c4d5e6f").unwrap()
    }

    fn to_value<T: Serialize>(v: &T) -> Value {
        serde_json::to_value(v).unwrap()
    }

    #[test]
    fn success_has_exactly_metadata_and_data() {
        let data = json!({"order_id": "x", "total_idr": 150000});
        for s in [
            Success::ok(data.clone()),
            Success::created(data.clone()),
            Success::accepted(data.clone()),
        ] {
            assert_eq!(
                to_value(&s.with_correlation_id(cid())),
                json!({"metadata": {"rc": "0000", "message": "Berhasil"}, "data": data})
            );
        }
    }

    #[test]
    fn lists_are_items_inside_the_data_object() {
        assert_eq!(
            to_value(&Success::list(vec![1, 2])),
            json!({"metadata": {"rc": "0000", "message": "Berhasil"}, "data": {"items": [1, 2]}})
        );
        assert_eq!(
            to_value(&Success::list(Vec::<u8>::new()))["data"],
            json!({"items": []})
        );
        assert_eq!(Success::list(vec![1]).http_status(), http::StatusCode::OK);
        let page = |next: Option<&str>, has_more| {
            let meta = Meta {
                next_cursor: next.map(Into::into),
                has_more,
            };
            to_value(&Success::page(vec![1], meta))["data"].clone()
        };
        assert_eq!(
            page(Some("abc"), true),
            json!({"items": [1], "next_cursor": "abc", "has_more": true})
        );
        assert_eq!(
            page(None, false),
            json!({"items": [1], "next_cursor": null, "has_more": false})
        );
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "non-2xx")]
    fn success_with_error_code_panics_in_debug() {
        let _ = Success::with_code(codes::NOT_FOUND, json!({}));
    }

    #[test]
    #[cfg(not(debug_assertions))]
    fn success_never_carries_error_code_in_release() {
        let s = Success::with_code(codes::NOT_FOUND, json!({}));
        assert_eq!(s.response_code(), codes::OK);
        assert_eq!(s.http_status(), http::StatusCode::OK);
    }

    #[test]
    fn success_helpers_use_2xx_statuses() {
        assert_eq!(Success::ok(1).http_status(), http::StatusCode::OK);
        assert_eq!(Success::created(1).http_status(), http::StatusCode::CREATED);
        assert_eq!(
            Success::accepted(1).http_status(),
            http::StatusCode::ACCEPTED
        );
    }

    #[test]
    fn error_body_has_exactly_metadata_and_empty_data() {
        let b = ErrorBody::new(codes::NOT_FOUND, cid(), "https://d.example/problems/");
        assert_eq!(
            to_value(&b),
            json!({"metadata": {"rc": "3001", "message": "Data tidak ditemukan"}, "data": {}})
        );
        assert_eq!(b.http_status(), http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn validation_error_lists_fields_in_metadata() {
        let b = ErrorBody::new(codes::INVALID, cid(), "x").with_errors(vec![FieldError::new(
            "email",
            "invalid_format",
            "Format email tidak valid",
        )]);
        assert_eq!(
            to_value(&b),
            json!({
                "metadata": {
                    "rc": "1001",
                    "message": "Data tidak valid",
                    "errors": [
                        {"field": "email", "message": "Format email tidak valid", "code": "invalid_format"}
                    ]
                },
                "data": {}
            })
        );
        assert_eq!(b.http_status(), http::StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "kode 2xx")]
    fn error_body_with_success_code_panics_in_debug() {
        let _ = ErrorBody::new(codes::OK, cid(), "https://d.example/problems");
    }

    #[test]
    #[cfg(not(debug_assertions))]
    fn error_body_never_reports_success_code_in_release() {
        let b = ErrorBody::new(codes::OK, cid(), "https://d.example/problems");
        assert_eq!(b.response_code(), codes::INTERNAL);
        assert_eq!(b.http_status(), http::StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn fallback_bodies_equal_the_generated_bodies() {
        for (text, code) in [
            (FALLBACK_INTERNAL_BODY, codes::INTERNAL),
            (FALLBACK_NOT_FOUND_BODY, codes::NOT_FOUND),
        ] {
            let v: Value = serde_json::from_str(text).unwrap();
            assert_eq!(v, to_value(&ErrorBody::new(code, cid(), "x")));
        }
        assert_eq!(FALLBACK_CONTENT_TYPE, "application/json");
    }
}
