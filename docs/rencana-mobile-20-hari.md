# Rencana Kerja Mobile Developer: 20 Hari Kerja (1–30 Desember 2026)

Tanggal: 2026-11-30
Versi: 0.1 (draf untuk user)
Penyusun: Claude (persona Project Manager, dengan tinjauan Tech Lead mobile atas urutan dan dependensi teknis)
Pemicu: permintaan user lewat Telegram 2026-11-30 13:24: "per tgl 1 Des kita mengerjakan mobile Apps dengan bantuan Mobile developer. apa yg bisa mulai dia kerjakan perbesok? buatkan task harian untuk 20 hari kerja" `[USER]`
Tingkat ketelitian: T2 (dokumen perencanaan). Task mobile modul kritis T1 (`rs_auth`, login/keluar) ditandai.

**Label sumber.** `[USER]` pernyataan user. `[DOK: berkas]` dokumen atau berkas proyek di repositori ini. `[SRC-xx]` fakta eksternal di `docs/sources.md`. `[KEPUTUSAN-xx]` tercatat di `docs/decision-log.md`. `[TIDAK DIKETAHUI]` masuk §6. **U-xx** adalah usulan perencanaan penyusun yang **belum** tercatat di `docs/decision-log.md`; orkestrator mencatatnya sebagai KEPUTUSAN bila disetujui. Angka jam-task adalah estimasi phase plan, bukan janji. Jam-task tidak dikonversi ke jam kerja orang `[KEPUTUSAN-221]`.

---

## 1. Ringkasan

### 1.1 Sasaran 20 hari

- **Menyelesaikan seluruh 10 task mobile Fase 1** (37 jam-task), yaitu MVP "pasien terverifikasi" di aplikasi pasien: daftar → cek email → masuk lewat browser sistem dengan TOTP → konfirmasi data diri → profil dan alamat → unggah NIK dan KTP → lihat status verifikasi `[DOK: 07-phase-plan.md]` §7.3 (F1-T44–F1-T48, F1-T52–F1-T54, F1-T58, F1-T63); `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §8.2 (0 dari 37 selesai, jalur mobile belum mulai).
- Ditambah layar **konfirmasi data diri saat login pertama** (US-101 AC1d). AC ini ditambahkan 2026-11-28, setelah phase plan disusun, sehingga belum punya nomor task. Tanpa layar ini, pengajuan KTP ditolak server dengan `4090206` `[DOK: 03-prd.md]` US-101 AC1d; `[DOK: openapi/pasien.json]` `profile_confirm`.
- Hari 20 memulai **kerangka aplikasi tenaga kesehatan** (porsi mobile EN-17, Fase 2), karena tidak butuh backend baru `[DOK: 07-phase-plan.md]` §8.1; `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §3.4 (EN-17: 8 jam-task mobile).
- **Di luar 20 hari ini**, mengikuti phase plan:
  - ubah email (bagian F1-T58), karena endpoint F1-T57 baru dibuat di Fase 2;
  - F1-T77/F1-T78 (layar Keamanan akun, ubah password), di Fase 2;
  - layar konsultasi, pembayaran, dan notifikasi, di Fase 2;
  - keluhan (US-1103) dan konten (US-1102), di Fase 3.

  Rujukan: `[DOK: 07-phase-plan.md]` §7.3 tabel v0.3, §8.1, §8.2; `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §11.
- Mobile berada **di luar gerbang Fase 1**, yang kini 2027-01-15. Meski begitu, laju jalur mobile ikut menentukan go-live. Total jalur mobile ≥ 383 jam-task `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §4, §10.2. Hari 19 mengukur kecepatan mobile (`v_mobile`) untuk perencanaan berikutnya `[DOK: 07-phase-plan.md]` §6.5.

### 1.2 Yang bisa mulai besok (Hari 1) tanpa menunggu backend

| Pekerjaan | Kenapa tidak menunggu | Sumber |
| --- | --- | --- |
| Repositori mobile baru, pub workspace (`apps/pasien`, `packages/rs_*`), CI hijau (format, analyze, test, osv-scanner) | Repositori mobile terpisah; standar hijau setara wajib ada di sana | `[DOK: backlog.md]` CR-019; `[DOK: coding-standards.md]` §1.6; `[DOK: 05-stack.md]` §6 langkah 6 |
| Token desain dan komponen dasar `rs_design` | Nama dan nilai token sama dengan `web/packages/ui/src/tokens.css` yang sudah ada | `[DOK: 06-design-guideline.md]` §1 P7, §3, §4; `[DOK: web/packages/ui/src/tokens.css]` |
| Klien API dari kontrak | `openapi/pasien.json` sudah memuat 18 operasi di 14 path yang ter-merge (§2.1) | `[DOK: openapi/pasien.json]` |
| Login PKCE ke realm `pasien` | Realm, klien publik `rs-pasien-mobile` (PKCE S256), MFA TOTP wajib, kode pemulihan, dan tema login sudah ada | `[DOK: infra/keycloak/README.md]`; `[DOK: infra/keycloak/realms/pasien.json]` |

Catatan lingkungan: `docker compose -f infra/local/compose.yaml up` menjalankan PostgreSQL, Valkey, Keycloak, OpenBao dev, Swagger UI, dan emulator S3. Compose ini **tidak** menjalankan `rs-backend` (API dan worker) maupun relay email. Semua port juga hanya dibuka di 127.0.0.1 `[DOK: infra/local/compose.yaml]` baris 1–16; `[DOK: .env.example]` bagian realm Keycloak. Karena itu lingkungan dev untuk aplikasi mobile adalah dependensi pertama (§4, D-01).

### 1.3 Kalender

- Hari kerja dihitung Senin–Jumat sesuai permintaan "20 hari kerja" `[USER]`. **Catatan:** ini menyimpang dari phase plan v0.4 §6.2a, yang menyatakan libur tidak mengurangi hari kerja dan menghitung mobile developer 75 hari kalender (`[USER]` 2026-11-19); berlaku sampai Q-01 dijawab. Mobile developer bekerja penuh waktu ±40 jam/minggu `[USER] C2-Q3`.
- **Libur di Desember 2026:**
  - 24 Desember (Kamis): cuti bersama;
  - 25 Desember (Jumat): libur nasional.

  Tidak ada libur lain di Desember 2026 `[SRC-280]` (halaman SKB dibuka ulang 2026-11-30, isinya sama).
- Hari 1 = Selasa 1 Desember, Hari 20 = Rabu 30 Desember.
- **Perlu konfirmasi (Q-01):**
  - User pernah menyatakan kerja 7 hari per minggu, termasuk libur, "untuk sesi Claude, dan mobile developer sesuai pertanyaan yang diajukan" `[DOK: fase-1-catatan.md]` arahan 2026-11-19.
  - Phase plan mencatat bahwa ±40 jam/minggu mobile developer tidak berubah oleh jawaban itu, kecuali user menyatakan lain `[DOK: 07-phase-plan.md]` §6.2a.
  - Bila mobile developer juga bekerja 24–25 Desember, Hari 18–20 maju menjadi 24, 25, dan 28 Desember.

---

## 2. Kontrak API yang sudah ada

### 2.1 Endpoint di `openapi/pasien.json` (versi 0.1.0, sudah ter-merge)

Semua respons memakai envelope ADR-023. Logika klien membaca `response_code`, bukan teks deskripsi `[DOK: coding-standards.md]` §3.1, §3.5.

| Method dan path | operationId | Login | Story | Dipakai hari |
| --- | --- | --- | --- | --- |
| `GET /patient/v1/consent-texts/current` | `consent_text_current` | Tidak | US-104 AC1, AC3 | 10 |
| `POST /patient/v1/registrations` | `registration_create` | Tidak | US-101 AC1–AC4, US-104 | 10–11 |
| `POST /patient/v1/email-verifications` | `email_verification_resend` | Tidak | US-101 AC2b | 11 |
| `GET /patient/v1/profile` | `profile_get` | Ya | US-105 AC1, `confirmation_status`, `care_recipient_id` | 13–14 |
| `POST /patient/v1/profile/confirmation` | `profile_confirm` | Ya | US-101 AC1d | 13 |
| `PUT /patient/v1/profile` | `profile_update` | Ya | US-105 AC1, AC1a, AC1b, AC3 | 14 |
| `GET`, `POST /patient/v1/addresses` | `address_list`, `address_create` | Ya | US-105 AC1a, AC2 | 15 |
| `PUT`, `DELETE /patient/v1/addresses/{address_id}` | `address_update`, `address_delete` | Ya | US-105 AC2 | 15 |
| `GET /patient/v1/care-recipients/{care_recipient_id}/identity` | `identity_status_get` | Ya | US-106 AC1, AC5 (AB-05) | 16 |
| `POST /patient/v1/ktp-photos/upload-slots` | `identity_ktp_upload_slot_create` | Ya | US-106 AC3 | 17 |
| `POST .../identity-submissions` | `identity_submission_create` | Ya | US-106 AC1, AC2, AC4, AC5 | 17 |
| `POST .../identity-submissions/cancel` | `identity_submission_cancel` | Ya | US-106 AC5 | 17 |
| `GET`, `POST /patient/v1/complaints`; `GET /{ticket_id}`; `POST /{ticket_id}/replies` | `complaint_*` | Ya | US-1103 (tanpa lampiran dan pesanan terkait, masih AC bertahap) | Cadangan (Fase 3) |

Sumber: `[DOK: openapi/pasien.json]`. AsyncAPI belum ada (`openapi/asyncapi/` hanya `.gitkeep`) `[DOK: openapi/asyncapi/]`.

### 2.2 Bukan endpoint backend (lewat Keycloak di browser sistem)

Fungsi berikut berjalan di halaman Keycloak bertema Ruang Sehat, bukan lewat API backend:
- atur password lewat tautan aktivasi;
- pendaftaran TOTP, 12 kode pemulihan, dan masuk dengan OTP atau kode pemulihan;
- lupa password, yang tetap meminta OTP;
- pesan login gagal yang seragam.

**Dipengaruhi CR-048:** faktor kedua (pendaftaran, kode pemulihan, masuk dengan OTP) di daftar ini akan berganti dari TOTP ke kode WhatsApp, tetap di halaman Keycloak dan tetap bukan endpoint backend `[KEPUTUSAN-650]` `[KEPUTUSAN-651]`; kode pemulihan menunggu Q48-2 `[DOK: backlog.md CR-048]`. Selama realm `pasien` di dev masih TOTP (sampai B48-T3), daftar di atas berlaku apa adanya `[KEPUTUSAN-657]`.

Rujukan: `[DOK: infra/keycloak/README.md]` "Isi kedua realm", "MFA pasien"; `[DOK: 03-prd.md]` US-101 AC5, US-103 AC1–AC4e.

Saat keluar, aplikasi memanggil logout Keycloak. Worker backend lalu mencatat pencabutan sesi dari event `LOGOUT`. Karena itu tidak perlu endpoint backend baru untuk keluar `[DOK: adr/ADR-011-target-asvs-autentikasi-sesi-mfa.md]` butir 8; `[DOK: infra/keycloak/README.md]` "Atur ulang password: sesi dan pemberitahuan" butir 2. Agar browser sistem kembali ke aplikasi sesudah keluar, panggilan logout memakai `post_logout_redirect_uri` = redirect login yang sama (`RS_KC_PASIEN_MOBILE_REDIRECT_URI`, di demo `id.ruangsehat.patient://callback`) beserta `id_token_hint` dan `state`; nilai lain ditolak Keycloak `[DOK: infra/keycloak/README.md]` "Redirect sesudah keluar aplikasi pasien".

### 2.3 Perbedaan wireframe dan PRD

Wireframe A01 layar 2 masih memuat isian password `[DOK: wireframes/a01-registrasi-masuk.html]`. PRD terbaru dan kontrak **tidak** meminta password di formulir daftar, karena password diatur lewat tautan aktivasi `[DOK: 03-prd.md]` US-101 AC1, AC1a `[KEPUTUSAN-303]`; `[DOK: openapi/pasien.json]` `registration_create`. Ikuti PRD dan kontrak. Wireframe A01 juga belum memuat langkah TOTP, yang dilengkapi oleh deskripsi D-A15 `[DOK: 06-design-guideline.md]` §10.1 catatan ringkasan.

---

## 3. Task harian

Kolom "Status backend":
- **ADA**: endpoint atau konfigurasi sudah ada di repositori.
- **MOCK**: belum ada, dikerjakan dengan data palsu yang mengikuti contoh kontrak lalu diganti saat backend siap.
- **ENV**: butuh lingkungan dev (D-01).

DoD umum setiap hari:
- CI repositori mobile hijau: `dart format --set-exit-if-changed`, `flutter analyze`, `flutter test` `[DOK: 05-stack.md]` §6 langkah 6;
- tidak ada commit merah `[DOK: CLAUDE.md]` aturan nomor dua, berlaku setara di repositori mobile `[DOK: backlog.md]` CR-019;
- satu PR per task.

| Hari | Tanggal | Task (selesai dalam sehari) | Rujukan | Output / DoD | Status backend |
| --- | --- | --- | --- | --- | --- |
| 1 | Sel 1 Des | **Onboarding dan kerangka.** Baca dokumen di §5.2. Pasang Flutter 3.50.0 / Dart 3.14.0 (cek ulang versi stable di situs resmi; bila berbeda, laporkan dan jangan memasang versi lain tanpa persetujuan). Buat repositori mobile dengan akar pub workspace, `apps/pasien`, dan paket kosong `rs_core`, `rs_design`, `rs_auth`, `rs_api_client` | F1-T44 (bagian 1); `[SRC-134]` `[SRC-144]`; coding standards §1.6 | Repositori terbentuk, `flutter analyze` dan `flutter test` hijau lokal, README cara menjalankan | Tidak perlu |
| 2 | Rab 2 Des | **Navigasi, state, flavor, CI.** go_router 18.1.4, flutter_riverpod 3.5.0, flavor `local`/`staging`/`production` (base URL API dan issuer Keycloak dari konfigurasi, bukan hardcode). CI GitHub Actions (format, analyze, test, osv-scanner untuk lockfile pub) dengan versi action dipin. Hook lokal yang menolak commit merah | F1-T44 (selesai); `[SRC-140]` `[SRC-141]` `[SRC-152]`; CR-019 | PR pertama lewat CI hijau; `pubspec.lock` di-commit | Tidak perlu |
| 3 | Kam 3 Des | **Token desain.** Salin nama dan nilai token dari `web/packages/ui/src/tokens.css` ke konstanta Dart `rs_design` (warna, tipografi, spacing, radius, elevation). Test kontras pasangan K1–K13 dan N1–N4 dengan rumus §3.2 | F1-T45 (bagian 1); DG §1 P7, §3, §7.4; KEPUTUSAN-163, KEPUTUSAN-176 | Test kontras gagal bila di bawah syarat | Tidak perlu |
| 4 | Jum 4 Des | **Komponen dasar (1).** Tombol (utama, sekunder, teks, destruktif, memuat), Isian teks (galat dari `errors[].message`), Checkbox persetujuan (tidak pernah tercentang otomatis), Alert, Badge status (ikon + teks) | F1-T45 (bagian 2); DG §4; KEPUTUSAN-168, KEPUTUSAN-177 | Test widget per komponen memakai `androidTapTargetGuideline`, `iOSTapTargetGuideline`, `labeledTapTargetGuideline`, `textContrastGuideline` | Tidak perlu |
| 5 | Sen 7 Des | **Komponen dasar (2).** Kartu, Item daftar, Pilihan / lembar bawah, Radio, Dialog, App bar, Navigasi bawah, Kerangka (skeleton), Unggah berkas (JPG/PNG ≤ 5 MB). Layar galeri state khusus build debug. Uji skala teks 200% | F1-T45 (selesai); DG §4, §5, §7.2 A4, A10; `[SRC-257]` `[SRC-258]` | Semua komponen Fase 1 dan state-nya ada beserta test | Tidak perlu |
| 6 | Sel 8 Des | **`rs_core` + `rs_api_client`.** Pembaca envelope ADR-023 (`response_code`, `errors`, `correlation_id` sebagai kode referensi), pemetaan kode umum (`4010001`, `4040001`, `4090001`, `4220001`, `4290001`, `5000001`), `Clock`. Generator klien Dart: kandidat diperiksa di registry pub.dev, termasuk dukungan OpenAPI **3.1** (kontrak memakai `"openapi": "3.1.0"`). Bila tidak ada yang layak, DTO ditulis tangan sesuai kontrak | F1-T46; `[DOK: openapi/pasien.json]`; coding standards §2.4, §3.3, §3.5; KEPUTUSAN-172; `[DOK: 05-stack.md]` §1.3 (generator `[TIDAK DIKETAHUI]`) | Test unit mengurai contoh respons dari kontrak. Nama generator dan versinya dilaporkan ke orkestrator untuk dicatat di `docs/sources.md` (D-05) | ADA (kontrak) |
| 7 | Rab 9 Des | **`rs_auth` (1), T1.** flutter_appauth 13.0.0: Authorization Code + PKCE lewat browser sistem (bukan webview) ke realm `pasien`, klien `rs-pasien-mobile`. Token hanya di flutter_secure_storage 11.2.0 | F1-T47; ADR-011 butir 7; `[SRC-135]` `[SRC-136]` `[SRC-77]`; `[DOK: infra/keycloak/README.md]` | Login ke Keycloak dev berhasil sampai halaman pendaftaran TOTP. Redirect URI sesuai keputusan D-02. **Dipengaruhi CR-048:** kode Flutter tidak berubah, karena langkah faktor kedua ada di halaman Keycloak di browser sistem; setelah realm `pasien` dev beralih (B48-T3) yang tampil adalah verifikasi nomor WhatsApp, bukan pendaftaran TOTP. Sampai itu, uji tetap TOTP `[KEPUTUSAN-657]` `[DOK: backlog.md CR-048]` | ENV (D-01), D-02 |
| 8 | Kam 10 Des | **`rs_auth` (2), T1.** Penyegaran token. Realm memakai Revoke Refresh Token dengan `refreshTokenMaxReuse` 0, jadi penyegaran wajib satu jalur (tidak paralel). Interceptor dio: header bearer dan penanganan `4010001` (hapus token, kembali ke layar masuk). Keluar memanggil logout Keycloak (API paket diverifikasi ke dokumentasinya) | F1-T47 (selesai); `[DOK: infra/keycloak/README.md]` "Token"; US-103 AC5; `[SRC-139]` | Test negatif: token penyegar bekas ditolak berujung ke layar masuk, `4010001` menghapus token, keluar menghapus penyimpanan. Diajukan ke review keamanan (Q-07) | ENV |
| 9 | Jum 11 Des | **Data di perangkat.** Pengecualian data aplikasi dari cadangan perangkat, layar disamarkan saat aplikasi di latar belakang (mekanisme Android dan iOS diverifikasi ke dokumentasi resmi), daftar izin host tujuan, inventaris dependensi | F1-T48; ADR-021 butir 1–2; coding standards §1.6 "Aturan data di perangkat"; `[DOK: 05-stack.md]` §1.3 (mekanisme `[TIDAK DIKETAHUI]`) | Inventaris dependensi dan sumber mekanisme platform dilaporkan ke orkestrator (D-05). Host object storage untuk unggah KTP dibawa ke D-07 | Tidak perlu |
| 10 | Sen 14 Des | **Registrasi (1).** Layar pembuka, formulir daftar (email, nama lengkap, tanggal lahir, jenis kelamin, **tanpa password**), validasi per isian tanpa menghapus isian lain | F1-T52; US-101 AC1, AC1a, AC4; DG §9; `[DOK: wireframes/a01-registrasi-masuk.html]` layar 1–2 (abaikan isian password, §2.3) | Galat `4220001` tampil per isian (KU-01) | ADA |
| 11 | Sel 15 Des | **Registrasi (2) + cek email.** Layar persetujuan dari `consent_text_current` (tujuh bagian sebagai bagian yang dapat dibuka, versi teks, kotak tidak tercentang). Kirim `registration_create`. Layar "Cek email Anda untuk melanjutkan" yang sama untuk email baru maupun terdaftar. Tombol kirim ulang (`email_verification_resend`) dengan penanganan `4290001` | F1-T52 (selesai), F1-T53; US-101 AC2b, AC3; US-104 AC1, AC2, AC5; DG §9 "Persetujuan data" | Teks persetujuan bertanda draf (menunggu L-08/PT-24) tampil apa adanya dari server. Test: kirim tanpa centang ditolak di klien dan server | ADA; email aktivasi butuh D-03 |
| 12 | Rab 16 Des | **Masuk, keluar, lupa password, T1.** Tombol Masuk membuka browser sistem. TOTP dan kode pemulihan didaftarkan di halaman Keycloak. Kembali atau batal dari browser membuat pasien tetap di layar pembuka (layar pengantar F1-T77 baru dikerjakan di Fase 2). "Lupa password" membuka halaman Keycloak. Keluar | F1-T54; US-103 AC1, AC1a, AC4, AC5; US-101 AC5 | Uji manual dengan akun uji: daftar TOTP, masuk dengan OTP, masuk dengan kode pemulihan, keluar (permintaan API berikutnya dengan token lama ditolak `4010001`). Diajukan ke review keamanan. **Dipengaruhi CR-048:** setelah B48-T3, "daftar TOTP" dan "OTP" berganti menjadi verifikasi nomor WhatsApp dan kode WhatsApp; kode pemulihan menunggu Q48-2. Kode Flutter tidak berubah, hanya skenario uji `[KEPUTUSAN-650]` `[KEPUTUSAN-657]` `[DOK: backlog.md CR-048]` | ENV, D-03 |
| 13 | Kam 17 Des | **Konfirmasi data diri + kerangka beranda.** Setelah login pertama, bila `confirmation_status = unconfirmed`, tampilkan satu layar konfirmasi atau koreksi nama, tanggal lahir, dan jenis kelamin (`profile_confirm`; kedua kalinya `409`). Kerangka navigasi bawah A02 tanpa konten US-1102 dan US-1001 | US-101 AC1d (KEPUTUSAN-524); DG §4 "Navigasi bawah" (`[UP-62]`); `[DOK: wireframes/a02-beranda-notifikasi.html]` | Test: akun belum terkonfirmasi diarahkan ke layar konfirmasi; `4090206` ditangani di layar KTP | ADA |
| 14 | Jum 18 Des | **Profil.** Lihat dan ubah profil. Validasi sesuai tabel AC1a. Dialog bila mengubah nama atau tanggal lahir saat identitas "Disetujui", karena status kembali "Menunggu verifikasi" | F1-T58 (bagian 1); US-105 AC1, AC1a, AC1b, AC3; `[DOK: wireframes/a03-profil-identitas.html]` | Test per aturan isian | ADA |
| 15 | Sen 21 Des | **Alamat.** Daftar, tambah, ubah, dan hapus alamat. Alamat utama tepat satu. Hapus alamat utama memindahkan status utama ke alamat lain (urusan server). **Ubah email tidak dibangun**: endpoint F1-T57 baru ada di Fase 2 | F1-T58 (selesai kecuali ubah email); US-105 AC2; D-A03a (D-06) | Test CRUD; `404` tampil sebagai "Data tidak ditemukan" (KU-03) | ADA (alamat); MOCK tidak dipakai untuk ubah email |
| 16 | Sel 22 Des | **Identitas (1).** Kartu status AB-05 di profil ("Belum diunggah", "Menunggu verifikasi", "Ditolak" + alasan, "Disetujui"), selalu berupa teks. Formulir NIK (16 digit angka). Pengambil foto kamera/galeri, dengan paket baru yang sudah lolos D-05 | F1-T63 (bagian 1); US-106 AC1, AC2; DG §9 "Identitas" | NIK termasking saat tampil (DG §7.3) | ADA; paket kamera butuh D-05 |
| 17 | Rab 23 Des | **Identitas (2).** Minta slot unggah, unggah ke URL slot, kirim NIK + foto, batalkan pengiriman, unggah ulang setelah ditolak, dialog bila status sebelumnya "Disetujui". Tangani `4130001`, `4150001`, `4090206`, dan pesan NIK tidak dapat dipakai (AC4) | F1-T63 (selesai); US-106 AC1–AC5; ADR-018 | TC-US-106-1/-3 berjalan di emulator. Pratinjau tidak disimpan ke galeri (DG §4) | ADA; ENV (object storage dapat dijangkau) |
| — | Kam 24 Des | Cuti bersama `[SRC-280]` | | | |
| — | Jum 25 Des | Libur nasional `[SRC-280]` | | | |
| 18 | Sen 28 Des | **Uji ujung ke ujung (alur F1-T70) di Android dan iOS.** Daftar → aktivasi → TOTP → masuk → konfirmasi → profil → KTP → Verifikator menyetujui di backoffice dev → status "Disetujui". Uji manual TalkBack dan VoiceOver pada A01 | F1-T70 (bagian mobile; versi API dikerjakan backend, KEPUTUSAN-535, menunggu persetujuan user); DG §7.4 | Daftar bug dengan langkah reproduksi. **Dipengaruhi CR-048:** langkah "TOTP" pada alur menjadi "verifikasi/kode WhatsApp" bila realm `pasien` dev sudah beralih; selain itu tidak berubah `[KEPUTUSAN-657]` | ENV, D-03, D-04; iOS butuh Q-04 |
| 19 | Sel 29 Des | **Perbaikan + laporan jalur mobile.** Perbaiki bug Hari 18 dan catatan review. Laporan: task selesai beserta PR/commit, jam-task selesai per hari (`v_mobile`), hambatan | F1-T71 (masukan jalur mobile); phase plan §6.5 | Laporan ke PM dan orkestrator (cukup pesan, tidak perlu berkas di repositori ini) | — |
| 20 | Rab 30 Des | **Kerangka aplikasi tenaga kesehatan (Fase 2).** `apps/nakes` memakai paket bersama. Kunci aplikasi setelah 15 menit tidak aktif dengan local_auth 3.0.2. Layar privasi dipakai ulang. Belum ada login, karena realm `nakes` belum ada di repositori | EN-17 (porsi mobile); CR-009; `[SRC-137]`; `[DOK: wireframes/b01-nakes-akun-kunci.html]`; coding standards §1.6 (aplikasi pasien dan nakes tidak saling bergantung) | Kunci 15 menit teruji dengan jam palsu | Tidak perlu (login nakes menunggu D-09) |

**Cadangan** bila ada hari tersisa. Urutannya usulan penyusun **U-01** dan perlu persetujuan (Q-08):
- F1-T77, layar Keamanan akun (Fase 2): butuh F1-T75 di backend (CR-047 gelombang 1).
- Layar keluhan US-1103 (porsi mobile ada di Fase 3): endpoint sudah ada, tanpa lampiran.

**Usulan penyusun** (belum tercatat di decision-log):
- **U-02:** selama D-01 belum siap, layar memakai repository palsu di lapis `data` dengan contoh respons dari `openapi/pasien.json`. Tidak menambah dependensi baru: dio dan riverpod sudah ada di stack. Pola lapis ini sesuai `[DOK: coding-standards.md]` §1.6.
- **U-03:** skrip pemeriksa di repositori mobile diberi nama `scripts/verify.sh`, supaya aturan "hanya commit hijau" sama dengan repositori ini.

---

## 4. Kebutuhan backend dan dokumen (untuk penjadwalan agent backend)

| # | Kebutuhan | Kondisi sekarang | Dibutuhkan paling lambat | Pemilik | Sumber |
| --- | --- | --- | --- | --- | --- |
| D-01 | **Lingkungan dev yang dapat dijangkau aplikasi mobile**: `rs-backend api` dan `worker`, Keycloak realm `pasien`, object storage, dan cara menerima email aktivasi. Pilihan: (a) mobile developer menjalankan seluruh stack di laptopnya (butuh Docker dan toolchain Rust), (b) server dev bersama yang dibuka dengan aman, (c) staging EN-15 (gerbang PT-39) | Compose tidak memuat `rs-backend` maupun relay email, dan port hanya di 127.0.0.1. Tanpa relay, email Keycloak gagal terkirim di lokal | Hari 7 (9 Des) | Orkestrator + user (Q-06) | `[DOK: infra/local/compose.yaml]`; `[DOK: .env.example]`; `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §6 (PT-39) |
| D-02 | **Redirect URI final klien `rs-pasien-mobile`**, yang mengikuti application ID / bundle ID | **Selesai 2026-12-06** `[KEPUTUSAN-1391]` `[KEPUTUSAN-1400]`. Tetap tepat satu redirect per lingkungan dari `RS_KC_PASIEN_MOBILE_REDIRECT_URI` (ADR-011 butir 7), skema private-use RFC 8252 §7.1 `[SRC-77]`. Lokal/dev/demo/test: `id.ruangsehat.pasien.dev:/oauth2redirect` (flavor dev, application ID `id.ruangsehat.pasien.dev`). Staging/production: `id.ruangsehat.pasien:/oauth2redirect`, diberikan skrip deploy (TD-481). Domain asal ID belum dimiliki (TD-480) | Hari 7 (9 Des) | User (Q-03), lalu orkestrator mengubah konfigurasi realm | `[DOK: .env.example]`; `[DOK: infra/keycloak/realms/pasien.json]`; `[DOK: infra/keycloak/README.md]` "Redirect aplikasi pasien" |
| D-03 | **Akun uji pasien sintetis** dalam beberapa keadaan (email terverifikasi tanpa TOTP; TOTP terdaftar; belum terkonfirmasi; identitas menunggu atau ditolak), **atau** penangkap email di D-01. Kredensial dikirim lewat kanal privat, tidak ditulis di dokumen | Belum ada | Hari 11 (15 Des) | Orkestrator | `[DOK: test-plan.md]` §2.3 (data sintetis); ADR-022 butir 4 |
| D-04 | **Akun Verifikator di backoffice dev** untuk menyetujui atau menolak KTP saat uji | Panel Verifikator backoffice (F1-T64) disimpulkan selesai dari review TD-35 (`[ASUMSI-03]`, CR-047 §8.2) | Hari 17 (23 Des) | Orkestrator / PM | `[DOK: 07-phase-plan.md]` §7.3 F1-T64; `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §8.2 |
| D-05 | **Verifikasi registry dan catatan `docs/sources.md`** untuk paket mobile yang belum ada di stack: generator klien Dart, pengambil foto kamera/galeri, serta sumber mekanisme cadangan dan layar privasi | Belum dipilih (`[TIDAK DIKETAHUI]` di stack) | Generator: Hari 6 (8 Des). Mekanisme platform: Hari 9 (11 Des). Kamera: Hari 16 (22 Des) | Mobile developer mengusulkan, orkestrator memverifikasi dan mencatat | `[DOK: 05-stack.md]` §1.3, §13.2 butir 14–15; anti-halu §5 |
| D-06 | **Deskripsi D-A03a** (formulir alamat dan ubah email) di design guideline (catatan QA N3) | Belum ada | Hari 15 (21 Des) | Orkestrator (dokumen ada di repositori ini) | `[DOK: 07-phase-plan.md]` F1-T58 |
| D-07 | **Klarifikasi daftar izin host**: unggah langsung ke object storage (ADR-018) belum tercantum di daftar izin ADR-021 butir 2 (backend, Keycloak, server media video, layanan crash) | Kedua ADR tidak saling menyebut | Hari 16 (22 Des) | Orkestrator (Tech Lead) | `[DOK: adr/ADR-018-berkas-unggahan.md]`; `[DOK: adr/ADR-021-keamanan-klien-akses-admin-pipeline.md]` butir 2 |
| D-08 | Endpoint ubah email (F1-T57) untuk sisa F1-T58 | Fase 2, belum ada di kontrak | Sesuai Fase 2 | Orkestrator | `[DOK: 07-phase-plan.md]` §7.3 |
| D-09 | **Untuk Januari** (setelah Hari 20), supaya mobile tidak menganggur: realm `nakes` (EN-17 bagian backend, CR-047 gelombang 1); kontrak `nakes.json` untuk US-202; kontrak OpenAPI konsultasi (US-303–US-311) dan AsyncAPI realtime (EN-19) diterbitkan lebih dulu (contract-first); F1-T75 dan F1-T76 untuk F1-T77 dan F1-T78 | Belum ada di `openapi/` | Kontrak konsultasi sebelum 2027-01-04 (usulan **U-04**) | Orkestrator | `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §5.1, §10.2 (mitigasi contract-first) |

---

## 5. Kebutuhan mobile developer di Hari 1

### 5.1 Akses

| Butir | Status |
| --- | --- |
| Repositori GitHub mobile baru (privat) | Dibuat terpisah `[USER]` Telegram 2026-11-30 14:06; nama dan organisasi `[TIDAK DIKETAHUI]` `[DOK: backlog.md]` CR-019 |
| Akses ke kontrak dan dokumen | Developer **hanya diberi akses ke Swagger** (kontrak API), tidak ke repositori ini `[USER]` Telegram 2026-11-30 14:06 (KEPUTUSAN-586). Konsekuensi: rujukan PRD, design guideline, wireframe, dan token desain di rencana ini harus diberikan sebagai paket terpisah (cara penyerahan `[TIDAK DIKETAHUI]`, ditanyakan ke user); Swagger kontrak pasien tersedia di subdomain demo `docs-mobile` dengan akun khusus developer (KEPUTUSAN-587; kredensial diserahkan user) |
| Laptop dengan Docker; Android Studio; macOS + Xcode untuk build iOS | Ketersediaan Mac `[TIDAK DIKETAHUI]` (Q-04). Tempat build iOS `[TIDAK DIKETAHUI]` `[DOK: 05-stack.md]` §13.2 butir 20 |
| HP uji Android dan iOS, plus aplikasi authenticator TOTP (SHA1, 6 digit, 30 detik) | `[DOK: infra/keycloak/README.md]` (kebijakan OTP). **Dipengaruhi CR-048:** aplikasi authenticator hanya dibutuhkan selama realm `pasien` di dev masih TOTP; setelah beralih (B48-T3), HP uji perlu WhatsApp aktif, bukan authenticator `[KEPUTUSAN-650]` `[KEPUTUSAN-657]`. Nomor WhatsApp uji `[TIDAK DIKETAHUI]` (sintetis, diberikan PM) |

### 5.2 Dokumen wajib baca (urut)

1. `CLAUDE.md`: aturan inti, termasuk "hanya commit hijau" dan anti-halusinasi (dilarang memakai endpoint atau paket yang belum dipastikan ada).
2. `docs/coding-standards.md` §1.6 (struktur Flutter, data di perangkat), §2.4, §3.5, §7.
3. `docs/03-prd.md` US-101, US-103, US-104, US-105, US-106 (acceptance criteria adalah definisi selesai).
4. `docs/06-design-guideline.md` §3, §4, §5, §7, §9, §10 (D-A15), serta wireframe `a01`, `a02`, `a03`, `b01`.
5. `docs/adr/ADR-011-target-asvs-autentikasi-sesi-mfa.md` butir 5, 7, 8; `ADR-021` butir 1–2; `ADR-023`; `ADR-018`.
6. `openapi/pasien.json` (buka berkasnya langsung; Swagger UI di compose baru memuat `ops.json`, entri `URLS` untuk pasien.json perlu ditambahkan) dan `docs/05-response-codes.md`.
7. `infra/keycloak/README.md` (perilaku realm `pasien`).
8. `docs/test-plan.md` bagian US-101–US-106 (TC-US-1xx-n).

### 5.3 Versi yang ditetapkan

Versi berikut diverifikasi di Tahap 5 (2026-11-18). Cek ulang di registry saat dipasang `[DOK: 05-stack.md]` §1.3:
- Flutter 3.50.0 / Dart 3.14.0 `[SRC-134]`;
- flutter_appauth 13.0.0, butuh Flutter ≥ 3.44.0 `[SRC-135]`;
- flutter_secure_storage 11.2.0 `[SRC-136]`;
- local_auth 3.0.2 `[SRC-137]`;
- dio 5.11.1 `[SRC-139]`;
- go_router 18.1.4 `[SRC-140]`;
- flutter_riverpod 3.5.0 `[SRC-141]`.

sentry_flutter (GlitchTip) menunggu EN-16 di Fase 2 `[DOK: 07-phase-plan.md]` §8.1. Paket di luar daftar ini mengikuti D-05.

### 5.4 Data dan rahasia

- Hanya data sintetis. Tidak ada rahasia, password, atau token di dokumen, kode, maupun log `[DOK: CLAUDE.md]` ADR-005; `[DOK: test-plan.md]` §2.3.
- Kredensial akun uji (D-03) dikirim lewat kanal privat.

### 5.5 Siapa menjawab

| Jenis pertanyaan | Penjawab |
| --- | --- |
| Bisnis, prioritas, akses, perangkat | User (project manager) `[DOK: 00-project-brief.md]` |
| Kontrak API, perilaku backend, Keycloak, desain | Orkestrator (sesi Claude yang dijalankan PM). Perubahan kontrak diajukan sebagai change request di `docs/backlog.md`, bukan ditebak `[DOK: CLAUDE.md]` |
| Kanal komunikasi dan jam tanggap | `[TIDAK DIKETAHUI]` (Q-02) |

---

## 6. Pertanyaan terbuka untuk user

| # | Pertanyaan | Dampak bila belum dijawab | Dibutuhkan |
| --- | --- | --- | --- |
| Q-01 | Mobile developer bekerja Senin–Jumat (dasar rencana ini) atau 7 hari per minggu? Apakah 24–25 Desember libur? | Tanggal Hari 18–20 bergeser | 1 Des |
| Q-02 | Nama dan organisasi GitHub repositori mobile, siapa yang membuatnya, cakupan akses ke repositori ini, serta kanal tanya-jawab | Hari 1 tertahan | 1 Des |
| Q-03 | Application ID (Android) dan bundle ID (iOS) final, misalnya berbasis domain perusahaan. Sekarang masih contoh `com.example...` | Login (Hari 7) memakai ID sementara, dan perlu diganti sebelum rilis | 8 Des **Dijawab 2026-12-06 `[KEPUTUSAN-1391]`** |
| Q-04 | Apakah mobile developer punya Mac + Xcode dan iPhone uji? Bila tidak, pengembangan Android dulu, sedangkan rilis tetap wajib Android **dan** iOS `[DOK: 00-project-brief.md]` P6.1 | iOS baru teruji terlambat | 1 Des |
| Q-05 | Siapa yang mendaftarkan akun Apple Developer Program dan Google Play Console atas nama perusahaan, dan kapan? (PT-51) | Distribusi uji internal tertunda. Pengajuan ke toko paling lambat 2027-02-12 `[DOK: 07-phase-plan.md]` §5 | Sebelum Januari |
| Q-06 | Lingkungan dev untuk mobile (D-01): laptop sendiri, server dev bersama, atau menunggu staging (PT-39)? | Hari 7 dan seterusnya memakai mock | 4 Des **Dijawab 2026-12-06 `[KEPUTUSAN-1390]`** |
| Q-07 | Siapa yang me-review kode repositori mobile? Task T1 (F1-T47, F1-T54) wajib review keamanan. Cara review lintas repositori `[TIDAK DIKETAHUI]` `[DOK: backlog.md]` CR-019 | Task T1 tidak dapat dinyatakan selesai | 10 Des |
| Q-08 | Bila ada sisa waktu, boleh mengerjakan F1-T77 (Fase 2) atau layar keluhan US-1103 (Fase 3) lebih awal? (U-01) | Cadangan tidak dipakai | 21 Des |
| Q-09 | **Dipengaruhi CR-048 (Q48-1):** di mana pasien mengisi nomor WhatsApp: (A) saat login pertama di halaman Keycloak, atau (B) di formulir daftar aplikasi. Usulan penyusun CR-048: B untuk pasien dan tenaga kesehatan, belum diputuskan `[DOK: backlog.md CR-048]` | Bila B: kontrak `registration_create` mendapat field baru dan formulir daftar Hari 10 mendapat isian nomor (±0,5 hari); bila A: tidak ada perubahan di aplikasi | 9 Des (sebelum Hari 10, 14 Des) |

Bukan pertanyaan, karena sudah diputuskan: tidak ada notifikasi push, login Google/Apple, dan WhatsApp di rilis 1 (CR-007, karena semua penyedia wajib memproses data di Indonesia). **Dipengaruhi CR-048:** pengecualian WhatsApp diperluas untuk kode masuk di semua realm, termasuk pasien `[USER]` KEPUTUSAN-651; notifikasi lewat WhatsApp tetap tidak dipakai. Kode Flutter tidak berubah `[KEPUTUSAN-657]` `[DOK: STATUS.md]` Tahap 4; `[DOK: 06-design-guideline.md]` §1 P1; `[DOK: 03-prd.md]` US-102.

---

## 7. Risiko

| # | Risiko | Mitigasi | Sumber |
| --- | --- | --- | --- |
| RM-01 | Lingkungan dev belum dapat dijangkau aplikasi, sehingga integrasi nyata tertunda | Mock dari kontrak (U-02). D-01 diputuskan paling lambat 4 Des | `[DOK: infra/local/compose.yaml]` |
| RM-02 | Generator Dart tidak mendukung OpenAPI 3.1 | DTO ditulis tangan di `rs_api_client` sesuai kontrak | `[DOK: openapi/pasien.json]` baris 2; `[DOK: 05-stack.md]` §1.3 |
| RM-03 | Kontrak `pasien.json` (v0.1.0) berubah saat layar dibangun | Repositori mobile mencatat commit kontrak yang dipakai. Perubahan kontrak diumumkan orkestrator | `[DOK: backlog.md]` CR-019 |
| RM-04 | Tanpa Mac, iOS baru teruji di akhir | Q-04 dijawab Hari 1. Uji iOS paling lambat Hari 18 | `[DOK: 05-stack.md]` §13.2 butir 20 |
| RM-05 | Penyegaran token paralel memutus sesi, karena token penyegar hanya sekali pakai | Penyegaran satu jalur dan test negatif di Hari 8 | `[DOK: infra/keycloak/README.md]` "Token" |
| RM-06 | Laju mobile belum diketahui; estimasi 20 hari bisa meleset. Jalur mobile (≥ 383 jam-task) dapat menjadi pembatas go-live | Hari 18–19 menjadi penyangga. `v_mobile` diukur Hari 19 | `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §10.2 |
| RM-07 | Wireframe A01 berbeda dari PRD (isian password) | Ikuti PRD dan kontrak (§2.3) | `[DOK: 03-prd.md]` US-101; `[KEPUTUSAN-303]` |
| RM-08 | Periode akhir tahun (24–25 Des): jawaban dan review lambat | Pertanyaan Q-01–Q-07 diajukan minggu pertama | `[SRC-280]` |
| RM-09 | Setelah Hari 20, mobile kehabisan pekerjaan yang tidak terblokir, karena backend konsultasi baru dibangun setelah gerbang 2027-01-15 | Kontrak konsultasi diterbitkan lebih dulu (D-09, U-04) | `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §10.2 |
| RM-10 | **Dipengaruhi CR-048:** Q48-1 (tempat pasien mengisi nomor WhatsApp) belum diputuskan. Bila B (formulir daftar), kontrak `registration_create` mendapat field baru dan Hari 10 (14 Des) menambah isian nomor (±0,5 hari); kontrak berubah setelah layar dibangun bila terlambat | Q-09 dijawab paling lambat 9 Des. Sebelum itu formulir Hari 10 dibangun sesuai kontrak 0.1.0 (RM-03); bila B, field baru diumumkan orkestrator lewat Swagger | `[DOK: backlog.md CR-048]` Q48-1; `[KEPUTUSAN-657]` `[KEPUTUSAN-659]` |
