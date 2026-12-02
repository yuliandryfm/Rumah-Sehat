# Perubahan format respons API (CR-050, ADR-034)

Tanggal: 2026-12-01. Untuk konsumen API: web, mobile developer (repositori terpisah, CR-019), dan Swagger. Dasar: `[DOK: adr/ADR-034-format-respons-api.md]`, `[DOK: API-STANDARD.md]`. Tabel §4 dibuat dari `openapi/*.json` sebelum (commit `94a8178`) dan sesudah peralihan.

## 1. Yang berubah di setiap endpoint

| Hal | Lama (ADR-023) | Baru (ADR-034) |
| --- | --- | --- |
| Sukses | `response_code`, `response_description`, `data`, `meta?`, `correlation_id?` | `metadata: {rc, message}`, `data` |
| Galat | `type`, `response_code`, `response_description`, `instance?`, `errors?`, `correlation_id` | `metadata: {rc, message, errors?}`, `data: {}` |
| Media type galat | `application/problem+json` | `application/json` |
| Kode | 7 digit, 3 digit pertama = status HTTP | 4 digit; status HTTP dibaca dari status HTTP, bukan dari kode |
| Kode sukses | `2000000`, `2010000`, `2020000` | `0000`; beda 200, 201, 202 hanya di status HTTP |
| Galat per isian | `errors[]` di akar | `metadata.errors[]`, isi `field`, `message`, `code` tetap |
| Daftar | `data: [...]` | `data: {items: [...]}` |
| Paginasi | `meta: {next_cursor, has_more}` | `data.next_cursor` (selalu ada, boleh `null`) dan `data.has_more` |
| ID korelasi | isi dan header | hanya header `X-Correlation-Id` |

Tidak berubah: URL, status HTTP, nama field di dalam `data`, aturan bisnis, dan berkas sukses (CSV ekspor Audit Log, gambar konten publik). Teks persetujuan sudah memiliki `data.items` sendiri (butir persetujuan); itu isi objek, bukan daftar, dan tidak disarangkan lagi.

Respons yang sebelumnya dapat tanpa isi kini berisi: galat tak terduga (500, `9001`), jalur tak dikenal dan metode salah (404, `3001`). Galat yang dijawab hyper sebelum router (header rusak atau terlalu besar) tetap tanpa isi (TD-152). Isi JSON melewati batas ukuran (2.097.152 byte) awalnya tetap 400 dengan `1003` (TD-151); sejak 2026-12-02 dijawab 413 dengan `1005`, sama dengan berkas dan BFF (KEPUTUSAN-789). Status 413 ditambahkan ke ke-36 operasi berbadan JSON di `openapi/`; tabel §4 menggambarkan keadaan saat CR-050 dan tidak memuat tambahan ini. JSON yang rusak tetap 400 `1003`.

## 2. Pemetaan kode

| `rc` | Arti | Kode lama |
| --- | --- | --- |
| `0000` | Berhasil | `2000000`, `2010000`, `2020000` |
| `1001` | Data tidak valid | `4220001` |
| `1003` | Permintaan tidak dapat dibaca | `4000001` |
| `1004` | Jenis berkas tidak didukung | `4150001` |
| `1005` | Permintaan atau berkas terlalu besar | `4130001` |
| `1006` | Terlalu banyak permintaan | `4290001` |
| `2001` | Belum login atau sesi berakhir | `4010001` |
| `2003` | Tidak diizinkan | `4030001` |
| `2004` | Akun nonaktif | `4010002` |
| `2005` | Permintaan tidak dapat diverifikasi (CSRF) | `4030101` |
| `2006` | Akun belum diizinkan mengelola master jenis layanan | `4030501` |
| `3001` | Data tidak ditemukan (juga objek terlarang dan 405, KU-03) | `4040001` |
| `3005` | Konflik status | `4090001` |
| `3006` | Kunci idempotensi dipakai dengan isi berbeda | `4090002` |
| `3101`–`3106` | Akun dan HR, urutan sama | `4090101`–`4090106` |
| `3110`–`3116` | Registrasi dan dokumen korporat, urutan sama | `4090110`–`4090116` |
| `3201`–`3206` | Verifikasi identitas, urutan sama | `4090201`–`4090206` |
| `3501`–`3503` | Katalog layanan, urutan sama | `4090501`–`4090503` |
| `3701` | Tiket tidak dapat dibuka kembali | `4091101` |
| `3702` | Penerusan tiket ke rekanan belum diaktifkan | `4031101` |
| `4001` | Layanan di belakang Ruang Sehat (pihak ketiga atau perantara) melewati batas waktu; hasil permintaan tidak diketahui | `5040001` |
| `4002` | Layanan di belakang Ruang Sehat (pihak ketiga atau perantara) tidak merespons dengan benar | `5020001` |
| `9001` | Kesalahan pada sistem | `5000001` |
| `9003` | Layanan sedang tidak tersedia | `5030001` |

## 3. Yang perlu dilakukan konsumen

1. Baca `metadata.rc` dan `metadata.message`; jangan menyimpulkan status dari `rc`.
2. Daftar dibaca dari `data.items`; kursor dari `data.next_cursor` dan `data.has_more`.
3. Galat tidak lagi dikenali dari media type; pakai status HTTP atau `rc` selain `0000`.
4. ID untuk laporan masalah dibaca dari header `X-Correlation-Id`.
5. Klien dibangkitkan ulang dari `openapi/`. Skema `MetaSchema` hilang; skema baru `SuccessMetadata`, `ErrorMetadata`, `EmptyData`, dan satu skema `...Data` per daftar. `next_cursor` ditandai wajib, boleh `null` (KEPUTUSAN-740).
6. Skema antrean, keputusan, dan alasan verifikasi perusahaan di `backoffice.json` masih salah (TD-153, sudah ada sebelum perubahan ini).
7. Pembaca web (`bacaItems`, `bacaHalaman`, `bacaGalat`) memberi nilai kosong bila bentuknya salah, bukan galat (TD-154).

## 4. Per endpoint (82)

Semua baris juga mendapat perubahan §1. Kolom lama dan baru memuat `data`.

| # | API | Endpoint | Sukses | Lama | Baru | Status galat terdokumentasi (tidak berubah) |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | ops | `GET /health/live` | 200 objek | `data: {...}` | `data: {...}` | — |
| 2 | ops | `GET /health/ready` | 200 objek | `data: {...}` | `data: {...}` | 503 |
| 3 | backoffice | `GET /backoffice/v1/admin-accounts` | 200 daftar | `data: [...]` | `data: {items}` | 401 403 503 |
| 4 | backoffice | `PUT /backoffice/v1/admin-accounts/{account_id}/sub-roles` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 500 503 |
| 5 | backoffice | `GET /backoffice/v1/audit-events` | 200 daftar kursor | `data: [...]` + `meta` | `data: {items, next_cursor, has_more}` | 401 403 422 429 503 |
| 6 | backoffice | `GET /backoffice/v1/audit-events/{event_id}` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 429 503 |
| 7 | backoffice | `GET /backoffice/v1/audit-export` | 200 berkas | text/csv (tetap berkas) | text/csv (tetap berkas) | 401 403 422 429 500 503 |
| 8 | backoffice | `GET /backoffice/v1/audit-export/access` | 200 objek | `data: {...}` | `data: {...}` | 401 403 429 503 |
| 9 | backoffice | `GET /backoffice/v1/audit-sync-status` | 200 objek | `data: {...}` | `data: {...}` | 401 403 429 503 |
| 10 | backoffice | `GET /backoffice/v1/complaints` | 200 daftar kursor | `data: [...]` + `meta` | `data: {items, next_cursor, has_more}` | 401 403 422 503 |
| 11 | backoffice | `GET /backoffice/v1/complaints/{ticket_id}` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 503 |
| 12 | backoffice | `POST /backoffice/v1/complaints/{ticket_id}/forwards` | 201 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 429 503 |
| 13 | backoffice | `POST /backoffice/v1/complaints/{ticket_id}/partner-responses` | 201 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 429 503 |
| 14 | backoffice | `POST /backoffice/v1/complaints/{ticket_id}/replies` | 201 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 429 503 |
| 15 | backoffice | `POST /backoffice/v1/complaints/{ticket_id}/status` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 503 |
| 16 | backoffice | `POST /backoffice/v1/content-images/upload-slots` | 201 objek | `data: {...}` | `data: {...}` | 400 401 403 413 415 422 503 |
| 17 | backoffice | `GET /backoffice/v1/contents` | 200 daftar kursor | `data: [...]` + `meta` | `data: {items, next_cursor, has_more}` | 401 403 422 503 |
| 18 | backoffice | `POST /backoffice/v1/contents` | 201 objek | `data: {...}` | `data: {...}` | 400 401 403 415 422 503 |
| 19 | backoffice | `GET /backoffice/v1/contents/{content_id}` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 503 |
| 20 | backoffice | `PUT /backoffice/v1/contents/{content_id}` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 503 |
| 21 | backoffice | `POST /backoffice/v1/contents/{content_id}/archive` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 409 503 |
| 22 | backoffice | `POST /backoffice/v1/contents/{content_id}/delete` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 415 422 503 |
| 23 | backoffice | `PUT /backoffice/v1/contents/{content_id}/image` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 413 415 422 503 |
| 24 | backoffice | `POST /backoffice/v1/contents/{content_id}/restore` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 409 503 |
| 25 | backoffice | `POST /backoffice/v1/contents/{content_id}/schedule` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 503 |
| 26 | backoffice | `POST /backoffice/v1/corporate-clients` | 201 objek | `data: {...}` | `data: {...}` | 400 401 403 409 415 422 500 503 |
| 27 | backoffice | `GET /backoffice/v1/corporate-verification-reasons` | 200 daftar | `data: [...]` | `data: {items}` | 401 403 503 |
| 28 | backoffice | `GET /backoffice/v1/corporate-verifications` | 200 daftar kursor | `data: [...]` + `meta` | `data: {items, next_cursor, has_more}` | 401 403 422 503 |
| 29 | backoffice | `GET /backoffice/v1/corporate-verifications/{corporate_client_id}` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 503 |
| 30 | backoffice | `POST /backoffice/v1/corporate-verifications/{corporate_client_id}/approve` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 503 |
| 31 | backoffice | `POST /backoffice/v1/corporate-verifications/{corporate_client_id}/documents/{document_kind}/download-url` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 503 |
| 32 | backoffice | `POST /backoffice/v1/corporate-verifications/{corporate_client_id}/reject` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 503 |
| 33 | backoffice | `GET /backoffice/v1/identity-verification-reasons` | 200 daftar | `data: [...]` | `data: {items}` | 401 403 503 |
| 34 | backoffice | `GET /backoffice/v1/identity-verifications` | 200 daftar kursor | `data: [...]` + `meta` | `data: {items, next_cursor, has_more}` | 401 403 422 503 |
| 35 | backoffice | `GET /backoffice/v1/identity-verifications/{identity_verification_request_id}` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 503 |
| 36 | backoffice | `POST /backoffice/v1/identity-verifications/{identity_verification_request_id}/approve` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 409 503 |
| 37 | backoffice | `POST /backoffice/v1/identity-verifications/{identity_verification_request_id}/document-photo-url` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 503 |
| 38 | backoffice | `POST /backoffice/v1/identity-verifications/{identity_verification_request_id}/reject` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 503 |
| 39 | backoffice | `GET /backoffice/v1/me` | 200 objek | `data: {...}` | `data: {...}` | 401 403 503 |
| 40 | backoffice | `GET /backoffice/v1/partners` | 200 daftar | `data: [...]` | `data: {items}` | 401 403 503 |
| 41 | backoffice | `GET /backoffice/v1/partners/{partner_id}/services` | 200 daftar | `data: [...]` | `data: {items}` | 401 403 404 503 |
| 42 | backoffice | `PUT /backoffice/v1/partners/{partner_id}/services/{service_type_id}` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 503 |
| 43 | backoffice | `POST /backoffice/v1/partners/{partner_id}/services/{service_type_id}/remove` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 415 422 503 |
| 44 | backoffice | `GET /backoffice/v1/service-types` | 200 daftar | `data: [...]` | `data: {items}` | 401 403 503 |
| 45 | backoffice | `POST /backoffice/v1/service-types` | 201 objek | `data: {...}` | `data: {...}` | 400 401 403 409 415 422 503 |
| 46 | backoffice | `PUT /backoffice/v1/service-types/{service_type_id}` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 415 422 503 |
| 47 | backoffice | `POST /backoffice/v1/service-types/{service_type_id}/delete` | 200 objek | `data: {...}` | `data: {...}` | 400 401 403 404 409 415 422 503 |
| 48 | pasien | `GET /patient/v1/addresses` | 200 objek | `data: {...}` | `data: {...}` | 401 404 503 |
| 49 | pasien | `POST /patient/v1/addresses` | 201 objek | `data: {...}` | `data: {...}` | 400 401 404 415 422 503 |
| 50 | pasien | `PUT /patient/v1/addresses/{address_id}` | 200 objek | `data: {...}` | `data: {...}` | 400 401 404 415 422 503 |
| 51 | pasien | `DELETE /patient/v1/addresses/{address_id}` | 200 objek | `data: {...}` | `data: {...}` | 401 404 503 |
| 52 | pasien | `GET /patient/v1/care-recipients/{care_recipient_id}/identity` | 200 objek | `data: {...}` | `data: {...}` | 401 404 503 |
| 53 | pasien | `POST /patient/v1/care-recipients/{care_recipient_id}/identity-submissions` | 201 objek | `data: {...}` | `data: {...}` | 400 401 404 409 413 415 422 503 |
| 54 | pasien | `POST /patient/v1/care-recipients/{care_recipient_id}/identity-submissions/cancel` | 200 objek | `data: {...}` | `data: {...}` | 401 404 409 503 |
| 55 | pasien | `GET /patient/v1/complaints` | 200 daftar kursor | `data: [...]` + `meta` | `data: {items, next_cursor, has_more}` | 401 422 503 |
| 56 | pasien | `POST /patient/v1/complaints` | 201 objek | `data: {...}` | `data: {...}` | 400 401 404 415 422 429 503 |
| 57 | pasien | `GET /patient/v1/complaints/{ticket_id}` | 200 objek | `data: {...}` | `data: {...}` | 401 404 503 |
| 58 | pasien | `POST /patient/v1/complaints/{ticket_id}/replies` | 201 objek | `data: {...}` | `data: {...}` | 400 401 404 409 415 422 429 503 |
| 59 | pasien | `GET /patient/v1/consent-texts/current` | 200 objek | `data: {...}` | `data: {...}` | 429 500 503 |
| 60 | pasien | `POST /patient/v1/email-verifications` | 202 objek | `data: {...}` | `data: {...}` | 400 415 422 429 500 503 |
| 61 | pasien | `POST /patient/v1/ktp-photos/upload-slots` | 201 objek | `data: {...}` | `data: {...}` | 400 401 409 413 415 422 429 503 |
| 62 | pasien | `GET /patient/v1/profile` | 200 objek | `data: {...}` | `data: {...}` | 401 404 503 |
| 63 | pasien | `PUT /patient/v1/profile` | 200 objek | `data: {...}` | `data: {...}` | 400 401 404 409 415 422 503 |
| 64 | pasien | `POST /patient/v1/profile/confirmation` | 200 objek | `data: {...}` | `data: {...}` | 400 401 404 409 415 422 503 |
| 65 | pasien | `POST /patient/v1/registrations` | 202 objek | `data: {...}` | `data: {...}` | 400 409 415 422 429 500 503 |
| 66 | public | `GET /v1/public/content/images/{image_id}` | 200 berkas | image/png/image/jpeg (tetap berkas) | image/png/image/jpeg (tetap berkas) | 404 429 500 503 |
| 67 | public | `GET /v1/public/content/items` | 200 daftar kursor | `data: [...]` + `meta` | `data: {items, next_cursor, has_more}` | 422 429 500 |
| 68 | public | `GET /v1/public/content/items/{content_id}` | 200 objek | `data: {...}` | `data: {...}` | 404 429 500 |
| 69 | public | `GET /v1/public/content/pages/{site_page}` | 200 objek | `data: {...}` | `data: {...}` | 404 429 500 |
| 70 | public | `GET /v1/public/content/site-texts` | 200 daftar | `data: [...]` | `data: {items}` | 429 500 |
| 71 | public | `POST /v1/public/corporate-registrations` | 202 objek | `data: {...}` | `data: {...}` | 400 409 415 422 429 500 503 |
| 72 | public | `GET /v1/public/corporate-registrations/consent-text` | 200 objek | `data: {...}` | `data: {...}` | 429 500 503 |
| 73 | korporat | `GET /v1/corporate/catalog` | 200 daftar | `data: [...]` | `data: {items}` | 401 403 503 |
| 74 | korporat | `POST /v1/corporate/company-corrections` | 200 objek | `data: {...}` | `data: {...}` | 400 401 409 415 422 429 500 503 |
| 75 | korporat | `POST /v1/corporate/document-download-urls` | 200 objek | `data: {...}` | `data: {...}` | 400 401 404 409 415 422 500 503 |
| 76 | korporat | `POST /v1/corporate/document-upload-slots` | 201 objek | `data: {...}` | `data: {...}` | 400 401 409 413 415 422 429 503 |
| 77 | korporat | `GET /v1/corporate/documents` | 200 objek | `data: {...}` | `data: {...}` | 401 409 503 |
| 78 | korporat | `POST /v1/corporate/documents` | 201 objek | `data: {...}` | `data: {...}` | 400 401 404 409 413 415 422 500 503 |
| 79 | korporat | `POST /v1/corporate/member-invitations` | 202 objek | `data: {...}` | `data: {...}` | 400 401 403 415 422 500 503 |
| 80 | korporat | `GET /v1/corporate/members` | 200 daftar | `data: [...]` | `data: {items}` | 401 403 503 |
| 81 | korporat | `POST /v1/corporate/members/{corporate_member_id}/deactivate` | 200 objek | `data: {...}` | `data: {...}` | 401 403 404 409 500 503 |
| 82 | korporat | `POST /v1/corporate/verification-resubmissions` | 200 objek | `data: {...}` | `data: {...}` | 401 409 429 500 503 |
