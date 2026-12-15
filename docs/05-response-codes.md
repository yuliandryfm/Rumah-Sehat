# Registry `rc`: Ruang Sehat dan RME minimalis

> Diubah 2026-12-01 (CR-050, ADR-034, KEPUTUSAN-739): format 7 digit `response_code` (ADR-023) diganti `metadata.rc` 4 digit. Arti dan status HTTP setiap kode tidak berubah.

Tanggal: 2026-11-18
Versi: 1.0, disetujui di gate Tahap 5, 2026-11-18 `[USER] T5-G4`
Penyusun: Claude (persona Principal Engineer)
Dasar: ADR-034 `[DOK: adr/ADR-034-format-respons-api.md]` (format envelope dan `rc`, menggantikan ADR-023), `[DOK: API-STANDARD.md]`, ADR-012 (404 untuk objek terlarang), ADR-014 (idempotensi, batas waktu 5 detik), ADR-010 (isi galat tanpa data terlarang), PRD v1.1 KU-01, KU-03, KU-08, AB-36 `[DOK: 03-prd.md]`, KEPUTUSAN-84 (`docs/decision-log.md`)
Tingkat ketelitian: T2 Standar (`aturan-kerja.md` §1)

**Label sumber.** `[DOK: ...]` adalah dokumen yang lulus gate. `[KEPUTUSAN-xx]` tercatat di `docs/decision-log.md`. `[SRC-xx]` tercatat di `docs/sources.md`. `[USER] T4-G5` adalah keputusan user di gate Tahap 4.

Dokumen ini adalah sumber kebenaran daftar kode, sesuai ADR-034 butir 8: kode dimuat di spesifikasi OpenAPI (ADR-022) dan diperiksa contract test `[DOK: adr/ADR-034-format-respons-api.md]`.

---

## 1. Aturan format

| Aturan | Isi | Sumber |
| --- | --- | --- |
| Bentuk | `metadata.rc`: string tepat 4 digit angka (`^[0-9]{4}$`), bukan bilangan | `[DOK: API-STANDARD.md]` §2 aturan 1 |
| Sukses | `0000` satu-satunya kode sukses, untuk status 200, 201, dan 202; bedanya hanya di status HTTP | `[DOK: API-STANDARD.md]` §2, ADR-034 |
| Status HTTP | Melekat pada kode (kolom HTTP); setiap kode galat punya tepat satu status. Status tidak dimuat di isi respons; test memeriksanya | ADR-034 |
| Identitas kode | Satu kode tidak pernah dipakai untuk arti berbeda | ADR-034 butir 8 |
| Pesan | `metadata.message` singkat dalam Bahasa Indonesia, sama untuk setiap kemunculan kode itu | ADR-034 butir 6 |
| Prioritas pemakaian | Pakai kode umum (§3) bila artinya sama persis. Kode modul hanya untuk kasus bisnis spesifik | `[KEPUTUSAN-84]` |
| Objek terlarang | Data yang tidak boleh diakses dijawab 404 dengan `3001`, tidak membedakan "tidak ada" dari "tidak boleh" | ADR-023 butir 5, ADR-012, KU-03 |

Padanan kode lama (7 digit, ADR-023) ke `rc` ada di tabel ADR-034 `[DOK: adr/ADR-034-format-respons-api.md]`; test memeriksa tabel itu, registry ini, dan kode Rust sama (dua arah).

---

## 2. Rentang kode

| Rentang | Arti |
| --- | --- |
| 0000 | Sukses |
| 1xxx | Permintaan dan validasi |
| 2xxx | Autentikasi dan izin |
| 3xxx | Aturan bisnis. 30xx umum; 31xx identitas, akun, dan korporat; 32xx profil dan verifikasi; 35xx katalog; 37xx konten dan layanan pelanggan |
| 4xxx | Pihak ketiga |
| 9xxx | Sistem |

Sumber: `[DOK: API-STANDARD.md]` §3 dan tabel ADR-034. Kode katalog API-STANDARD yang belum dipakai kode Rust (misalnya 1002, 2002, 3002, 9999) tidak didaftarkan di sini sampai ada kasus yang memakainya.

---

## 3. Kode kasus umum

`[KEPUTUSAN-84]` `[DOK: adr/ADR-034-format-respons-api.md]`

| `rc` | HTTP | `message` | Kapan dipakai | Isi tambahan |
| --- | --- | --- | --- | --- |
| `0000` | 200/201/202 | Berhasil | 200: baca atau ubah berhasil. 201: sumber daya baru dibuat. 202: diterima dan diproses asinkron lewat job (misalnya refund lewat job, ADR-015) | `data` |
| `1003` | 400 | Permintaan tidak dapat dibaca | Badan permintaan bukan JSON yang sah, header wajib tidak ada, atau parameter tidak dapat diurai. Bukan untuk aturan isian (pakai `1001`) | — |
| `2001` | 401 | Belum login atau sesi berakhir | Token tidak ada, tidak sah, kedaluwarsa, issuer atau audience salah (ADR-011 butir 8), sesi dicabut (US-103 AC5), akun tidak dikenal, atau akun belum aktif di realm selain `korporat`. Akun nonaktif memakai `2004`; akun realm `korporat` yang belum aktif memakai `2007` | — |
| `2004` | 401 | Akun nonaktif | Token sah, tetapi akun pemiliknya berstatus nonaktif: permintaan berikutnya ditolak dan aplikasi menampilkan layar "Akun nonaktif" dengan kontak Layanan Pelanggan (KU-10 bagian sesi). Hanya untuk pemegang sesi yang sah; jalur masuk memakai pesan seragam login gagal (US-103 AC2). Ditambahkan F1-T33 (klarifikasi AC Fase 1 §5 S-05) | — |
| `2007` | 401 | Aktivasi akun belum selesai | Token realm `korporat` sah, sesi tidak dicabut, dan keanggotaan HR aktif di perusahaan yang tidak nonaktif, tetapi akun HR pemiliknya masih `pending_activation`: login pertama belum terbaca pengambil event Keycloak (TD-196), atau login ditolak syarat masa berlaku tautan (KEPUTUSAN-832; akun itu tidak pulih sendiri dan harus dihapus lalu diundang ulang, TD-198, sampai A32-T6 menyelesaikannya lewat TD-198 O5). Sesi dicabut tetap `2001`, perusahaan nonaktif tetap `2004`, tanpa keanggotaan aktif `2001` (KEPUTUSAN-857). Web korporat menampilkan layar "Aktivasi akun belum selesai" dengan tombol coba lagi tanpa janji waktu dan tanpa pengalihan otomatis ke login; hanya BFF korporat (opsi `keepSessionOnPendingActivation`) yang tidak mengakhiri sesi untuk kode ini (TD-211, KEPUTUSAN-858). Realm lain tetap `2001` (kontrak mobile `pasien` tidak berubah). Ditambahkan TD-211 (KEPUTUSAN-855, pesan KEPUTUSAN-859) | — |
| `2003` | 403 | Tidak diizinkan | Peran pengguna tidak boleh menjalankan fungsi atau endpoint itu, dan keberadaan fungsinya tidak rahasia. Untuk objek data tertentu yang tidak boleh diakses, pakai `3001` | — |
| `3001` | 404 | Data tidak ditemukan | Data tidak ada, **atau** ada tetapi tidak boleh diakses pengguna (KU-03, ADR-012). Percobaan akses ke data sensitif dicatat di audit trail dengan hasil "gagal" | — |
| `3005` | 409 | Konflik status | Transisi status kalah dari transisi yang tersimpan lebih dulu, atau tidak sah dari status saat ini (AB-36) | — |
| `3006` | 409 | Kunci idempotensi sudah dipakai dengan isi berbeda | Kunci idempotensi yang sama dikirim ulang dengan badan permintaan berbeda (ADR-014) | — |
| `1005` | 413 | Permintaan atau berkas terlalu besar | Ukuran berkas atau badan permintaan (termasuk JSON) melebihi batas (ADR-018, KEPUTUSAN-779) | — |
| `1004` | 415 | Jenis berkas tidak didukung | Jenis berkas dari isi berkas tidak ada di daftar izin, termasuk PDF berkonten aktif yang ditolak (ADR-018 butir 6) | — |
| `1001` | 422 | Data tidak valid | Satu atau lebih isian gagal validasi (KU-01) | `errors` per isian |
| `1006` | 429 | Terlalu banyak permintaan | Batas laju per pengguna, per klien rekanan, atau per IP terlampaui | — |
| `9001` | 500 | Terjadi kesalahan pada sistem | Galat tak terduga di server. Isi tidak memuat stack trace, query, data pribadi, atau rahasia (ADR-023 butir 5) | — |
| `4002` | 502 | Layanan pihak ketiga tidak merespons dengan benar | Layanan di belakang Ruang Sehat (rekanan, penyedia, atau perantara seperti proxy) mengembalikan respons tidak sah atau galat. Juga dipakai untuk 502 tanpa isi dari perantara, jadi kode ini tidak membuktikan bahwa pihak ketiga yang gagal | — |
| `9003` | 503 | Layanan sedang tidak tersedia | Layanan Ruang Sehat/RME atau dependensinya sedang tidak tersedia atau dalam pemeliharaan | — |
| `4001` | 504 | Layanan pihak ketiga melewati batas waktu | Panggilan sinkron ke layanan di belakang Ruang Sehat habis waktu (rekanan, penyedia, atau perantara seperti proxy). Juga dipakai untuk 504 tanpa isi dari perantara: hasil permintaan yang mengubah data tidak diketahui, jadi klien tidak boleh menyimpulkan bahwa tidak ada yang dibuat. "Pembayaran tidak dibuat" hanya berlaku bila modul pembayaran sendiri yang menjawab, misalnya cek ketersediaan sebelum bayar dengan batas 5 detik (ADR-014 butir 5, KU-08) | — |

Sumber kolom "Kapan dipakai": `[DOK: 03-prd.md]` (KU-01, KU-03, KU-08, AB-36), `[DOK: adr/ADR-012-otorisasi-dan-isolasi-data.md]`, `[DOK: adr/ADR-014-kontrak-integrasi-rekanan.md]`, `[DOK: adr/ADR-018-berkas-unggahan.md]`, `[DOK: adr/ADR-023-format-respons-api.md]`.

**Kasus yang belum punya kode** (ditambahkan lewat aturan §5 saat story pertama membutuhkannya): tanda tangan webhook atau kredensial rekanan tidak valid, dan kasus bisnis spesifik per modul. Metode HTTP yang tidak didukung (405) dan rute tidak dikenal dijawab 404 dengan kode "Data tidak ditemukan" (ADR-034).

---

## 4. Contoh respons

Nama field dan kode berbahasa Inggris `snake_case`; waktu ISO 8601 dengan offset; uang bilangan bulat Rupiah berakhiran `_idr`; ID berupa UUID (ADR-023 butir 4). Semua nilai di contoh adalah data sintetis (ADR-022 butir 4).

### 4.1 Media type

`application/json` untuk semua respons, sukses dan galat. Pengecualian: berkas sukses (CSV, gambar, unduhan). ID korelasi hanya di header `X-Correlation-Id` (ADR-034 butir 4).

### 4.2 Sukses: satu objek

`HTTP 200`

```json
{
  "metadata": { "rc": "0000", "message": "Berhasil" },
  "data": {
    "order_id": "01936f8e-7a2b-7c3d-9e4f-5a6b7c8d9e0f",
    "status": "paid",
    "total_idr": 150000,
    "created_at": "2027-03-05T09:15:00+07:00"
  }
}
```

### 4.3 Sukses: daftar dengan pagination cursor

`HTTP 200`. Daftar tanpa paginasi hanya memuat `data.items`.

```json
{
  "metadata": { "rc": "0000", "message": "Berhasil" },
  "data": {
    "items": [
      { "clinic_id": "01936f8e-8b10-7a20-9b30-4c405d506e70", "name": "Klinik Contoh Satu" },
      { "clinic_id": "01936f8e-8b11-7a21-9b31-4c415d516e71", "name": "Klinik Contoh Dua" }
    ],
    "next_cursor": "eyJpZCI6IjAxOTM2ZjhlIn0",
    "has_more": true
  }
}
```

### 4.4 Galat validasi

`HTTP 422`

```json
{
  "metadata": {
    "rc": "1001",
    "message": "Data tidak valid",
    "errors": [
      { "field": "email", "message": "Format email tidak valid", "code": "invalid_format" },
      { "field": "address.postal_code", "message": "Kode pos wajib diisi", "code": "required" }
    ]
  },
  "data": {}
}
```

### 4.5 Galat akses ke objek terlarang (KU-03)

`HTTP 404`

```json
{
  "metadata": { "rc": "3001", "message": "Data tidak ditemukan" },
  "data": {}
}
```

Isi respons sama untuk data yang tidak ada dan data yang tidak boleh diakses (ADR-023 butir 5).

### 4.6 Galat pihak ketiga habis waktu (KU-08)

`HTTP 504`

```json
{
  "metadata": { "rc": "4001", "message": "Layanan pihak ketiga melewati batas waktu" },
  "data": {}
}
```

### 4.7 Ketentuan field galat

| Field | Ketentuan | Sumber |
| --- | --- | --- |
| `metadata.rc`, `metadata.message` | Wajib di setiap respons | `[DOK: API-STANDARD.md]` §2 |
| `data` | Wajib, selalu objek; pada galat selalu `{}` | `[DOK: API-STANDARD.md]` §2 aturan 3 |
| Header `X-Correlation-Id` | Ada di setiap respons; nilainya sama dengan application log dan audit trail. Tidak dimuat di isi | ADR-034 butir 4 |
| `metadata.errors[]` | Hanya pada galat validasi; tidak dimuat bila kosong. `{ field, message, code }` per isian. `code` berbahasa Inggris `snake_case`; `message` Bahasa Indonesia untuk pengguna. Nilai `code` dan format path `field` di contoh adalah ilustrasi; daftar baku ditetapkan di `docs/coding-standards.md` | ADR-023 butir 1, butir 4; KU-01 |
| `type`, `instance`, `title`, `status`, `detail`, `correlation_id` | Tidak dipakai di isi respons | ADR-034 butir 4 |
| Larangan isi | Tanpa stack trace, query, data pribadi, atau rahasia | ADR-023 butir 5, ADR-010 |

---

## 5. Aturan penambahan kode (Definition of Done)

`[KEPUTUSAN-84]` `[DOK: adr/ADR-023-format-respons-api.md]`

1. Kode spesifik modul ditambahkan per story di Tahap 8, sebagai bagian dari Definition of Done story yang menambah atau mengubah endpoint.
2. Sebelum menambah kode, periksa §3. Bila arti yang dibutuhkan sudah ada di kode umum, pakai kode umum itu.
3. Kode baru ditulis di tabel modulnya (§6) dalam commit yang sama dengan endpoint yang memakainya. Isinya: kode, HTTP, deskripsi Bahasa Indonesia, kapan dipakai, dan story asal (US-xxx).
4. Kolom HTTP sama dengan status yang dikirim. Kode memakai nomor berikutnya yang belum pernah dipakai di rentang (§2) yang sesuai, ditambahkan sebagai konstanta di `crates/envelope/src/code.rs` (satu-satunya tempat) dan di tabel ADR-034.
5. Kode tidak pernah dihapus atau dipakai ulang untuk arti lain. Kode yang tidak lagi dipakai ditandai "usang" beserta tanggal dan alasannya.
6. Kode dimuat di spesifikasi OpenAPI endpoint yang memakainya (ADR-022). `scripts/verify.sh` memeriksa setiap `rc` di spesifikasi terdaftar di registry ini dengan pesan yang sama, status HTTP responsnya ada di kolom HTTP, dan setiap respons didokumentasikan dengan envelope `[KEPUTUSAN-82]`. Dokumen ini sendiri yang diurai mesin.
7. Perubahan kode atau deskripsi yang sudah dipakai rekanan (Partner Integration API) adalah perubahan kontrak: perlu review, dan perubahan yang merusak kompatibilitas diterbitkan sebagai versi baru dengan masa transisi (ADR-014 butir 1 dan konsekuensi).

---

## 6. Kode spesifik modul

Diisi per story di Tahap 8 mengikuti §5.

Format tabel per modul:

| `rc` | HTTP | `message` | Kapan dipakai | Story | Status |
| --- | --- | --- | --- | --- | --- |
| — | — | — | — | — | — |

### Modul `01` Identitas dan akses

| `rc` | HTTP | `message` | Kapan dipakai | Story | Status |
| --- | --- | --- | --- | --- | --- |
| `2005` | 403 | Permintaan tidak dapat diverifikasi | BFF web (server Next.js) menolak permintaan ke Route Handler `bff/`, "Tetap masuk", atau keluar: token CSRF tidak ada atau tidak cocok dengan sesi, atau header `Origin`/`Sec-Fetch-Site` bukan asal aplikasi (ADR-011 butir 7, threat model WEB-04). Dipancarkan BFF, bukan API Rust | EN-11 (F1-T42) | Aktif |
| `3101` | 409 | Aksi atas akun sendiri tidak diizinkan | Admin mengubah sub-peran akunnya sendiri (US-208 AC3) atau menonaktifkan akunnya sendiri (US-208 AC5); HR perusahaan menonaktifkan dirinya sendiri lewat `POST /v1/corporate/members/{corporate_member_id}/deactivate` (US-1904 AC2, `[ASUMSI]` pola US-208 AC5, F1-T107) | US-208 (F1-T65), US-1904 (F1-T107) | Aktif |
| `3102` | 409 | Super Admin aktif terakhir tidak dapat dicabut | Sub-peran Super Admin akan dicabut atau akunnya dinonaktifkan padahal tidak ada Super Admin aktif lain (US-208 AC2) | US-208 (F1-T65) | Aktif |
| `3103` | 409 | Auditor aktif terakhir tidak dapat dicabut | Sub-peran Auditor akan dicabut atau akunnya dinonaktifkan padahal tidak ada Auditor aktif lain (US-208 AC7). Pemisahan tugas Auditor (AC6) memakai `1001` dengan galat isian `sub_roles`/`auditor_exclusive` | US-208 (F1-T65) | Aktif |
| `3104` | 409 | Versi teks persetujuan sudah berganti | Pendaftaran pasien (`POST /patient/v1/registrations`) mengirim versi teks persetujuan yang bukan versi berlaku, atau butir yang bukan milik versi berlaku; aplikasi memuat ulang teks (`GET /patient/v1/consent-texts/current`) dan meminta persetujuan lagi. Tidak bergantung pada terdaftar-tidaknya email (UP-73). Juga persetujuan ulang pasien atas versi yang berlaku (`POST /patient/v1/consents`, US-104 AC4, TD-689) dengan versi atau butir yang sama-sama bukan versi berlaku; tanpa efek. Juga tambah anggota keluarga (`POST /patient/v1/family-members`, US-108) dengan versi teks pernyataan dewasa atau persetujuan orang tua/wali yang bukan versi berlaku untuk kelompok usianya; aplikasi memuat ulang `GET /patient/v1/family-member-requirements` | US-101, US-104 AC3, AC4 (F1-T50, TD-689), US-108 | Aktif |
| `3105` | 409 | HR aktif terakhir perusahaan tidak dapat dinonaktifkan | Penonaktifan HR akan menyisakan nol HR aktif (akun `active` dengan keanggotaan belum dicabut) di perusahaan itu; diperiksa di transaksi berkunci (KEPUTUSAN-290) (US-1904 AC2) | US-1904 (F1-T107) | Aktif |
| `3106` | 409 | Teks persetujuan telah berubah. Muat ulang teks persetujuan lalu setujui kembali | Pendaftaran perusahaan mandiri (`POST /v1/public/corporate-registrations`) mengirim `consent_text_version_id` yang bukan versi teks persetujuan HR yang berlaku, atau `consent_item_ids` berisi butir yang bukan milik versi berlaku (US-104 AC3, US-1901 AC1). Tidak ada efek; klien memuat ulang `GET /v1/public/corporate-registrations/consent-text`. Kode ini tidak membedakan NIB atau email terdaftar. `3107`–`3109` dicadangkan F1-T101, belum dipakai | US-1901 (F1-T101) | Aktif |
| `3110` | 409 | NIB sudah terdaftar. Hubungi Layanan Pelanggan bila perusahaan ini belum pernah didaftarkan | **Diubah CR-035** (KEPUTUSAN-365; teks pesan tetap, cakupan penerapan untuk US-1903 menunggu pertanyaan user Q21). Verifikator membuat perusahaan (`POST /backoffice/v1/corporate-clients`) dengan NIB yang sudah dipakai perusahaan **Aktif** lain yang belum terhapus (sejak CR-035; sebelumnya status apa pun; NIB dibandingkan setelah dipangkas), termasuk dua pembuatan bersamaan; pesan umum tanpa nama atau data perusahaan lain, seperti US-1901 AC7. Tidak ada efek; tercatat E-10 hasil gagal `nib_already_registered` (US-1903 AC4) | US-1903 (F1-T105) | Aktif |
| `3111` | 409 | Email HR sudah dipakai akun lain di realm korporat | Verifikator membuat perusahaan dengan email HR pertama yang sudah dipakai akun belum terhapus di realm `korporat` (pembandingan tanpa membedakan huruf besar/kecil, setelah dipangkas), termasuk dua pembuatan bersamaan. Hanya untuk Verifikator (staf berwenang); undangan HR oleh HR memakai jawaban `202` seragam (ADR-030 butir 7, P30-2). Tidak ada efek; tercatat E-10 hasil gagal `hr_email_in_use` (US-1903 AC1) | US-1903 (F1-T105) | Aktif |
| `3112` | 409 | Dokumen perusahaan hanya dapat dikelola saat perusahaan menunggu verifikasi atau ditolak | HR perusahaan **Aktif** memanggil endpoint dokumen (`GET /v1/corporate/documents`, `POST /v1/corporate/document-upload-slots`, `POST /v1/corporate/documents`, `POST /v1/corporate/document-download-urls`, serta pengajuan ulang `POST /v1/corporate/verification-resubmissions` sejak F1-T102b); dokumen yang sudah diverifikasi tidak diubah HR. Perusahaan Nonaktif dijawab `401` `2004` oleh middleware, bukan kode ini. Dicek dua kali: dari cakupan sesi dan ulang di transaksi yang mengunci baris perusahaan (keputusan Verifikator yang bersamaan) | US-1901 AC2, AC6 (F1-T102, KEPUTUSAN-344) | Aktif |
| `3113` | 409 | Dokumen perusahaan belum lengkap. NIB, NPWP, dan bukti kewenangan wajib ada sebelum disetujui | Verifikator menyetujui (`POST /backoffice/v1/corporate-verifications/{corporate_client_id}/approve`) pengajuan yang belum memiliki ketiga jenis dokumen aktif; dibaca di transaksi keputusan setelah kunci baris perusahaan, tanpa efek (status tetap Menunggu verifikasi, tanpa catatan keputusan). Penolakan (`reject`) tetap boleh | US-1901 AC2, US-1902 AC2 (F1-T102, KEPUTUSAN-345) | Aktif |
| `3114` | 409 | Pengajuan perusahaan berubah sejak Anda membukanya. Muat ulang detail lalu putuskan kembali | **Teks dan cakupan diubah review DBA CR-036 B1 (KEPUTUSAN-415).** Verifikator menyetujui atau menolak (`POST /backoffice/v1/corporate-verifications/{corporate_client_id}/approve` atau `reject`) dengan `documents_version` yang berbeda dari token saat ini (token = putaran pengajuan + dokumen aktif: HR mengunggah atau mengganti dokumen, atau pengajuan diajukan ulang termasuk koreksi data perusahaan, sejak detail dilihat), kosong, atau tidak dikenal; dibandingkan di transaksi keputusan setelah kunci baris perusahaan, tanpa efek dan tanpa catatan keputusan | US-1902 AC2, AC3 (F1-T102, KEPUTUSAN-345) | Aktif |
| `3115` | 409 | Lengkapi dokumen NIB, NPWP, dan bukti kewenangan sebelum mengajukan ulang | HR perusahaan **Ditolak** mengajukan ulang (`POST /v1/corporate/verification-resubmissions`, juga koreksi data perusahaan bersama pengajuan ulang `POST /v1/corporate/company-corrections` sejak CR-036, KEPUTUSAN-410; batas laju dihitung bersama, KEPUTUSAN-412) padahal ketiga jenis dokumen aktif belum ada; dibaca di transaksi setelah kunci baris perusahaan, tanpa efek (tetap Ditolak, putaran tidak naik); sejak F1-T109 tercatat E-10 hasil gagal `documents_incomplete` di transaksi tersendiri (KEPUTUSAN-383). Percobaan berulang dibatasi 10 per akun per menit (`1006`, KEPUTUSAN-389). Pengajuan ulang atas perusahaan Menunggu verifikasi (termasuk klik ganda) memakai `3005`, perusahaan Aktif `3112` | US-1902 AC3 (F1-T102b, KEPUTUSAN-360) | Aktif |
| `3116` | 409 | NIB sudah dipakai perusahaan Aktif lain. Pengajuan ini tidak dapat disetujui | Verifikator menyetujui (`POST /backoffice/v1/corporate-verifications/{corporate_client_id}/approve`) pengajuan yang NIB-nya sudah dipakai perusahaan **Aktif** lain yang belum terhapus (NIB unik hanya di antara perusahaan Aktif, CR-035), termasuk dua persetujuan bersamaan atas dua pengajuan ber-NIB sama (`uqp_corporate_client_nib_active`). Diperiksa di transaksi keputusan setelah kunci baris, tanpa efek (tetap Menunggu verifikasi, tanpa catatan keputusan); tercatat E-10 hasil gagal `nib_in_use_by_active_company`. Pesan umum tanpa nama atau data perusahaan lain. Penolakan tetap boleh. **Juga (US-1916 AC2/TD-51, `[USER]` Q22 = A):** Verifikator mengaktifkan kembali perusahaan Nonaktif (`POST /backoffice/v1/corporate-clients/{corporate_client_id}/reactivate`) yang NIB-nya sudah dipakai perusahaan Aktif lain, termasuk dua reaktivasi bersamaan ber-NIB sama (23505 `uqp_corporate_client_nib_active` dipetakan ke kode ini, bukan 500); tanpa efek (tetap Nonaktif, tanpa baris riwayat), E-10 hasil gagal `corporate_client_reactivated` alasan `nib_in_use_by_active_company`; web Back Office menampilkan teks sendiri tentang pengaktifan kembali | US-1902 AC2 (CR-035, KEPUTUSAN-364); US-1916 AC2 (TD-51) | Aktif |
| `3117` | 409 | Permintaan ini tidak dapat Anda proses (pemisahan tugas) | Pemulihan akses HR di backoffice: petugas yang mencatat verifikasi adalah pencatat permintaan, Verifikator yang menyetujui adalah pemverifikasi, pencatat permintaan, atau pemohon, atau email akun petugas sama dengan email akun HR target setelah dinormalisasi (cakupan terbatas US-1904 AC9, KEPUTUSAN-940). Tanpa efek; tercatat E-04 hasil gagal `separation_of_duties`. Lapis DB: `ck_car_verification_not_intake`, `ck_car_approval_two_person`. Member area HR (A32-T13b, KEPUTUSAN-948, -951): rekan yang tidak memenuhi syarat saksi MENGONFIRMASI permintaan (`POST /v1/corporate/access-recovery-requests/{request_id}/peer-responses`, `response = confirm`): keanggotaannya tidak dibuat sebelum permintaan (`[USER]` Q-06, lapis DB `ck_car_peer_response_witness_tenure`), punya permintaan pemulihan terbuka, atau dipulihkan < 7 hari; atau tidak punya keanggotaan aktif di perusahaan itu. Penolakan rekan tidak dikenai syarat saksi. E-04 gagal `peer_not_eligible`. CR-054 P2 Bagian B (adendum ADR-028 2026-12-09): Verifikator yang email akunnya sama (setelah dinormalisasi) dengan HR pengaju memutuskan pengajuan perubahan data legal (`POST /backoffice/v1/corporate-legal-change-requests/{id}/approve` atau `/reject`), atau dengan HR yang akan ditetapkan Super Admin (`POST /backoffice/v1/corporate-clients/{id}/super-admin-assignments`; lapis DB `ck_corp_sa_assign_not_self`). Tanpa efek | ADR-032 butir 7.3 (A32-T13b); adendum ADR-028 2026-12-09 | Aktif |
| `3118` | 409 | Telepon balik tidak dapat dipakai karena nomor kantor baru diubah. Eskalasikan ke Verifikator | Layanan Pelanggan mencatat verifikasi J3 (`POST /backoffice/v1/corporate-access-recovery-requests/{request_id}/verifications`, `route = j3`) atau Verifikator menyetujui J3, padahal perusahaan punya baris `corporate_client_correction` dengan `previous_office_phone` dalam 30 hari terakhir (nilai konfigurasi, batas bawah 30 hari). Tanpa efek; E-04 hasil gagal `office_phone_recently_changed` (KEPUTUSAN-918) | ADR-032 butir 7.3 (A32-T13b) | Aktif |
| `3119` | 409 | Pemulihan tanpa konfirmasi rekan hanya untuk pendaftar perusahaan | J3 dicatat atau disetujui untuk pemohon yang bukan pendaftar berkas perusahaan (`corporate_client.origin = self_registered` dan `created_by` = akun pemohon). Perusahaan dibuat Verifikator tidak punya jalur J3 (P32-14, `[USER]` Q-07 A, KEPUTUSAN-920); Verifikator hanya dapat menolak | ADR-032 butir 7.3 (A32-T13b) | Aktif |
| `3120` | 409 | Konfirmasi rekan HR masih ditunggu | Layanan Pelanggan mencatat verifikasi J3 sebelum jendela konfirmasi rekan (48 jam sejak permintaan dibuat, nilai konfigurasi) berakhir, padahal perusahaan masih punya HR aktif lain (akun `active`, keanggotaan belum dicabut, dihitung apa adanya, KEPUTUSAN-905) | ADR-032 butir 7.3 (A32-T13b) | Aktif |
| `3121` | 409 | Jumlah peserta melebihi maksimal paket. Hubungi kami untuk pesanan dengan peserta lebih banyak | HR meminta ringkasan (`POST /v1/corporate/order-quotes`) atau mengonfirmasi pesanan (`POST /v1/corporate/orders`) dengan jumlah peserta di atas maksimal paket yang berlaku (`partner_service_price.max_participants`, KEPUTUSAN-576). Ditolak tanpa efek (`[USER]` Q2 = A, KEPUTUSAN-1143; aturan dapat dilonggarkan kelak atas keputusan user). Jumlah di luar 1 sampai 100.000 memakai `1001` per isian `participant_count` | US-1906 AC1 (CR-047 Paket 3, TD-342) | Aktif |
| `3122` | 409 | Pesanan belum dapat dibuat karena pengaturan pajak belum lengkap. Hubungi kami | Ringkasan atau konfirmasi pesanan korporat saat pengaturan pajak yang berlaku belum lengkap: tarif PPN (`tax_rate`), profil pajak klinik pelaksana (`partner_tax_profile`), profil pajak Ruang Sehat (`platform_tax_profile`), atau perlakuan PPN biaya platform (`corporate_fee_tax_treatment`), semuanya diisi Keuangan; berlaku juga untuk layanan bebas PPN (KEPUTUSAN-673 butir 5, KEPUTUSAN-682, KEPUTUSAN-1142; CR-057 US-1906 AC1f, US-1926 AC3, KEPUTUSAN-1628). Tanpa efek; tidak pernah dihitung 0%. Paket yang jenis layanannya belum ditandai kena/bebas PPN tidak tampil di katalog HR dan dijawab `3001` (KEPUTUSAN-1149) | US-1906 AC1, AC1f (CR-047 Paket 3, TD-342; CR-057 Paket 1) | Aktif |
| `3123` | 409 | Harga atau ketersediaan paket berubah. Tinjau ringkasan terbaru lalu konfirmasi ulang | Konfirmasi pesanan (`POST /v1/corporate/orders`) dengan `quote_version` yang berbeda dari sidik ringkasan yang dihitung ulang di transaksi konfirmasi: harga per peserta, jumlah ditagih, tanda atau tarif PPN, PPN, atau total berubah sejak ringkasan (KEPUTUSAN-1221). Tanpa efek; klien meminta ringkasan baru lalu HR menyetujui ulang (pola AB-15). Paket yang tidak lagi tersedia memakai `3001` | US-1906 AC4 (CR-047 Paket 3) | Aktif |
| `3124` | 409 | Penagihan korporat belum aktif sehingga pesanan belum dapat dikonfirmasi. Hubungi kami | HR mengonfirmasi pesanan (`POST /v1/corporate/orders`) atau Keuangan membatalkan invoice dan menerbitkan pengganti (`POST /backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement`) saat rekening tujuan invoice belum dikonfigurasi (`CORPORATE_BILLING_*` kosong; penagihan tidak aktif sampai PT-59/L-21). Tanpa efek: setiap pesanan terkonfirmasi wajib punya invoice (US-1906 AC2), jadi pesanan tidak dibuat tanpa invoice (keputusan orkestrator KEPUTUSAN-1321). Kiriman ulang konfirmasi yang sudah berhasil tetap dijawab pesanan yang sama | US-1906 AC2, US-1909 AC2 (CR-047 Paket 5a) | Aktif |
| `3125` | 409 | Perusahaan sudah dihapus sehingga invoice tidak dapat diganti. Invoice lama tetap berlaku | Keuangan membatalkan invoice dan menerbitkan pengganti (`POST /backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement`) untuk invoice milik perusahaan yang sudah dihapus lunak (`corporate_client.deleted_at` terisi). Diperiksa di transaksi pembatalan sesudah kunci invoice, dengan kunci baris perusahaan (`FOR SHARE`). Tanpa efek: invoice lama tidak dibatalkan dan tetap berlaku, tanpa invoice pengganti, tanpa job email, tanpa event audit (keputusan orkestrator Q3 = A 2026-12-06, KEPUTUSAN-1373, TD-443) | US-1909 AC2 (CR-047 Paket 5b) | Aktif |
| `3126` | 409 | Data peserta sama dengan peserta lain di perusahaan Anda | HR menambah (`POST /v1/corporate/participants`) atau mengubah (`PUT /v1/corporate/participants/{corporate_participant_id}`) peserta dengan email, nomor HP, atau nomor induk karyawan (tanpa beda huruf besar/kecil) yang sama dengan peserta lain yang belum dihapus di perusahaan yang sama. `errors` per field (`email`, `phone`, `employee_number`; kode `duplicate`) tanpa isi atau ID peserta lain; perusahaan lain tidak diperiksa. Dua penulisan bersamaan diputuskan indeks unik parsial dan dijawab sama. Tanpa efek dan tanpa event audit | US-1918 AC5 (CR-051 P1, KEPUTUSAN-1420) | Aktif |
| `3127` | 409 | Data peserta sudah diubah. Muat ulang lalu ulangi | HR mengubah peserta (`PUT /v1/corporate/participants/{corporate_participant_id}`) dengan `version` yang berbeda dari versi tersimpan (peserta sudah diubah orang lain sejak dibuka). Tanpa efek dan tanpa event audit | US-1918 AC9 (CR-051 P1, KEPUTUSAN-1426, KEPUTUSAN-1450) | Aktif |
| `3128` | 409 | Nama grup sudah dipakai grup lain di perusahaan Anda | HR membuat (`POST /v1/corporate/participant-groups`) atau mengganti nama (`PUT /v1/corporate/participant-groups/{corporate_participant_group_id}`) grup dengan nama (setelah dipangkas, tanpa beda huruf besar/kecil) yang sama dengan grup lain yang belum dihapus di perusahaan yang sama. `metadata.errors` memuat `name` berkode `duplicate`; grup lain tidak disebut. Nama grup perusahaan lain dan grup terhapus tidak dihitung. Tanpa efek dan tanpa event audit | US-1919 AC3 (CR-051 P3) | Aktif |
| `3129` | 409 | Grup sudah diubah. Muat ulang lalu ulangi | HR mengganti nama grup (`PUT /v1/corporate/participant-groups/{corporate_participant_group_id}`) dengan `version` yang berbeda dari versi tersimpan (grup sudah diubah orang lain sejak dibuka). Tanpa efek dan tanpa event audit | US-1919 AC4 (CR-051 P3, KEPUTUSAN-1504) | Aktif |
| `3130` | 409 | Tautan ubah email tidak berlaku. Ajukan ulang perubahan email | Pasien menukar token tautan ubah email (`POST /patient/v1/email-change-confirmations`) yang kedaluwarsa (24 jam sejak pengajuan, jam server), sudah dipakai, digantikan pengajuan yang lebih baru, milik akun lain, atau berbentuk salah. Satu kode untuk semua sebab (tidak membuka sebabnya); email tidak berubah, tanpa efek; penolakan dicatat E-04 hasil gagal | US-105 AC4c (F1-T57, KEPUTUSAN-187; ADR-030 amandemen 2026-12-07) | Aktif |
| `3131` | 409 | Daftar peserta berubah sejak pratinjau. Tinjau daftar peserta terbaru lalu lanjutkan | HR meminta ringkasan (`POST /v1/corporate/order-quotes`) atau mengonfirmasi pesanan (`POST /v1/corporate/orders`) dengan `participant_set_version` yang berbeda dari sidik daftar peserta yang dihitung ulang server: anggota grup terpilih (atau semua peserta aktif perusahaan) bertambah, berkurang, atau datanya diubah sejak pratinjau (`POST /v1/corporate/order-participant-previews`). Saat konfirmasi dihitung di transaksi konfirmasi. Tanpa efek; klien memuat pratinjau baru lalu HR menyetujui ulang. Grup yang sudah dihapus atau milik perusahaan lain memakai `3001` | US-1906 AC4 (CR-051 P4, KEPUTUSAN-1423) | Aktif |
| `3132` | 409 | Data peserta berubah sejak pratinjau impor. Tinjau pratinjau terbaru lalu konfirmasi lagi | HR mengonfirmasi impor peserta (`POST /v1/corporate/participant-imports`) dengan `preview_version` yang berbeda dari sidik yang dihitung ulang server di transaksi konfirmasi: berkas atau grup tujuan berbeda dari pratinjau, atau peserta tersimpan yang cocok / anggota grup tujuan berubah sejak pratinjau (`POST /v1/corporate/participant-import-previews`), termasuk peserta baru dengan pengenal yang sama tersimpan bersamaan. Tanpa efek; klien memuat pratinjau baru lalu HR mengonfirmasi ulang. Kiriman bersamaan dengan `participant_import_id` yang sama dijawab sebagai kiriman ulang (`200`), bukan `3132`. Grup yang sudah dihapus atau milik perusahaan lain memakai `3001` | US-1907 (CR-051 P5; usulan KEPUTUSAN) | Aktif |
| `3133` | 409 | Pesanan sudah menerima pembayaran sehingga tidak dapat dibatalkan. Hubungi Layanan Pelanggan | HR membatalkan pesanan (`POST /v1/corporate/orders/{corporate_order_id}/cancel`) yang masih Menunggu pembayaran, tetapi invoice berlakunya sudah punya alokasi pembayaran hidup (menunggu persetujuan, Berlaku, atau pembalik menunggu), termasuk pembayaran sebagian (US-1910 AC3). Diperiksa di transaksi pembatalan sesudah kunci invoice; alokasi baru mengunci invoice yang sama sehingga tidak berlomba (lapis DB `ck_b2b_inv_state_cancel_allocations`). Tanpa efek: pesanan dan invoice tetap, tanpa event audit. Refund tidak ada di rilis ini (PT-63); layar mengarahkan ke Layanan Pelanggan. Pesanan yang tidak lagi Menunggu pembayaran (Lunas, Terjadwal, Selesai) atau invoicenya baru saja diubah Keuangan memakai `3005`; pesanan perusahaan lain `3001` | US-1920 AC4 (CR-051 P6, KEPUTUSAN-1434; usulan KEPUTUSAN) | Aktif |
| `3134` | 409 | Super Admin HR aktif terakhir perusahaan tidak dapat diturunkan atau dinonaktifkan | Super Admin HR menonaktifkan HR lain (`POST /v1/corporate/members/{corporate_member_id}/deactivate`) atau mengubah peran (`PUT /v1/corporate/members/{corporate_member_id}/role`, termasuk menurunkan dirinya sendiri) sehingga perusahaan tidak lagi punya Super Admin aktif (peran `super_admin` dengan akun `active` dan keanggotaan belum dicabut; undangan yang belum aktivasi tidak dihitung). Diperiksa di transaksi berkunci (KEPUTUSAN-290), termasuk dua permintaan bersamaan. Tanpa efek; tercatat E-11/E-10 hasil gagal `last_super_admin` | CR-054 P2 (adendum ADR-028 2026-12-08, KEPUTUSAN-1587) | Aktif |
| `3135` | 409 | Masih ada pengajuan perubahan data perusahaan yang menunggu pemeriksaan | Super Admin HR mengajukan perubahan nama badan usaha, NIB, dan/atau NPWP (`POST /v1/corporate/company-profile/legal-change-requests`) padahal perusahaannya masih punya pengajuan yang belum diputuskan Verifikator (satu pengajuan terbuka per perusahaan). Diperiksa di transaksi yang mengunci baris perusahaan, termasuk dua pengajuan bersamaan. Tanpa efek: berkas yang sudah diunggah dibuang, tanpa baris pengajuan; tercatat E-10 hasil gagal `legal_change_open` | CR-054 P2 Bagian B (Q4 KEPUTUSAN-1600; usulan KEPUTUSAN) | Aktif |
| `3136` | 409 | Undangan tidak berlaku. Minta HR perusahaan Anda mengirim ulang undangan | Pasien yang sudah masuk di realm `pasien` meminta pratinjau, menerima, atau menolak undangan peserta korporat (`POST /patient/v1/corporate-invitation-previews`, `/corporate-invitation-acceptances`, `/corporate-invitation-declines`) dengan token yang tidak dikenal, berbentuk salah, kedaluwarsa (PB-24, jam server), sudah dijawab (diterima atau ditolak), dibatalkan (digantikan kirim ulang HR), atau pesanannya tidak lagi memenuhi syarat pengiriman undangan (mis. Dibatalkan). Satu kode untuk semua sebab; respons tidak memuat nama perusahaan atau pesanan. Tanpa efek; dicatat di security log | US-1908 AC5 (ADR-028 butir 2, KEPUTUSAN-267) | Aktif |
| `3137` | 409 | Undangan ini dikirim ke email lain. Minta HR perusahaan Anda mengirim ulang undangan ke email akun Anda | Token undangan berlaku, tetapi email terverifikasi akun pasien pemanggil (salinan `account.email`, diperbarui hanya sesudah email baru terverifikasi, KEPUTUSAN-46) berbeda dari email peserta di snapshot pesanan (UP-83, syarat keamanan KEPUTUSAN-267). Alamat undangan tidak ikut dijawab. Tanpa penautan; tercatat E-13 hasil gagal `email_mismatch` dan security log | US-1908 AC4 | Aktif |
| `3138` | 429 | Batas kirim ulang undangan tercapai. Coba lagi besok | HR mengirim ulang undangan peserta (`POST /v1/corporate/orders/{corporate_order_id}/participants/{corporate_participant_id}/invitation-resends`) melebihi batas per peserta pesanan atau per perusahaan dalam 24 jam terakhir (`CORPORATE_INVITATION_RESEND_PER_PARTICIPANT_PER_DAY`, `CORPORATE_INVITATION_RESEND_PER_COMPANY_PER_DAY`; nilainya belum diputuskan pemilik). Dihitung di transaksi berkunci per perusahaan. Tanpa efek | US-1908 AC1b | Aktif |
| `3139` | 409 | Undangan peserta ini tidak dapat dikirim ulang saat ini | Kirim ulang undangan untuk peserta yang undangannya sudah diterima, masih menunggu dikirim, tanpa email di snapshot, atau pesanannya belum/tidak lagi memenuhi syarat pengiriman undangan (`CORPORATE_INVITATION_SEND_AFTER`, bawaan sesudah lunas, PT-63). Tanpa efek | US-1908 AC1b | Aktif |
| `3140` | 409 | Mutasi dengan rekening tujuan, tanggal valuta, dan referensi ini sudah tercatat | Keuangan mencatat mutasi bank (`POST /backoffice/v1/bank-statement-entries`) dengan kunci (rekening tujuan, tanggal valuta, referensi bank setelah dinormalkan huruf besar) yang sama dengan mutasi lain yang belum Ditolak atau Dibalik; nominal tidak termasuk kunci (KEPUTUSAN-1542). Diputuskan indeks unik parsial `uqp_bank_stmt_state_key_live`, termasuk dua pencatatan bersamaan. Kiriman ulang dengan isi persis sama oleh pencatat yang sama dijawab mutasi yang sama (idempoten). Tanpa efek dan tanpa event audit | US-1910 AC5 | Aktif |
| `3141` | 409 | Total alokasi melebihi sisa mutasi yang belum dialokasikan | Keuangan mengalokasikan mutasi (`POST /backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/allocations`) dengan total nominal di atas nominal mutasi dikurangi alokasi hidup (menunggu, Berlaku, menunggu pembalik). Lapis DB: `ck_b2b_pay_alloc_entry_amount`. Tanpa efek | US-1910 AC1a | Aktif |
| `3142` | 409 | Nominal alokasi melebihi sisa tagihan invoice. Kelebihan tetap di mutasi | Alokasi ke satu invoice melebihi total invoice dikurangi alokasi hidupnya (jawaban user Q2 = b, KEPUTUSAN-1547): kelebihan bayar tidak dialokasikan, tetap di mutasi dan ditandai perlu tindak lanjut. Lapis DB: trigger alokasi menolak dengan nama constraint ck_b2b_pay_alloc_invoice_amount (check_violation). Tanpa efek | US-1910 AC3 (diubah Q2 = b) | Aktif |
| `3143` | 409 | Invoice ini tidak dapat menerima pembayaran karena sudah Lunas atau Dibatalkan | Alokasi ke invoice yang tidak berstatus Terbit (Lunas atau Dibatalkan). Lapis DB: `ck_b2b_pay_alloc_invoice_open`. Tanpa efek | US-1910 AC2 | Aktif |
| `3144` | 409 | Alokasi tidak dapat dibalik karena pesanan sudah terjadwal atau dilayani | Keuangan meminta atau menyetujui pembalik alokasi (`POST /backoffice/v1/payment-allocations/{b2b_payment_allocation_id}/reversal`, `.../decision`) atas invoice Lunas yang pesanannya tidak lagi “Lunas, menunggu jadwal” (jawaban user Q3 = A 2026-12-07, KEPUTUSAN-1549). Tanpa efek | US-1910 (Q3 = A) | Aktif |
| `3145` | 409 | Masih ada alokasi pembayaran yang belum dibalik | Keuangan meminta pembalik mutasi (`POST /backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/reversal`) yang masih memiliki alokasi hidup (balik alokasinya dulu), atau membatalkan invoice yang masih memiliki alokasi hidup (`POST /backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement`, KEPUTUSAN-1327). Lapis DB: `ck_bank_stmt_state_no_live_allocations`, `ck_b2b_inv_state_cancel_allocations`. Tanpa efek | US-1910, US-1909 AC2 | Aktif |
| `3146` | 409 | Pengirim tampak dari perusahaan lain. Centang konfirmasi lintas perusahaan lalu ulangi | Alokasi dengan tanda lintas perusahaan (nama pengirim tidak cocok dengan nama perusahaan invoice, atau mutasi dipakai untuk lebih dari satu perusahaan) tanpa `cross_company_acknowledged = true` (jawaban user Q5 = A 2026-12-07, KEPUTUSAN-1550). Konfirmasi dicatat di baris alokasi dan event audit E-08. Tanpa efek | US-1910 (Q5 = A) | Aktif |
| `3147` | 409 | Catatan ini tidak dapat Anda putuskan karena Anda yang mengajukannya. Minta Keuangan lain memutuskan | Penyetuju mutasi, alokasi, atau pembalik (`POST .../decision`) sama dengan akun yang mengajukan langkah yang menunggu itu (pencatat mutasi, pengalokasi, atau peminta pembalik; KEPUTUSAN-1540). Lapis DB: `ck_bank_stmt_status_event_four_eyes`, `ck_b2b_pay_alloc_status_event_four_eyes`. Tanpa efek; tercatat di security log | US-1910 AC7 | Aktif |
| `3148` | 409 | Tautan atur ulang verifikasi tidak berlaku. Hubungi Layanan Pelanggan Ruang Sehat | Pemegang tautan konfirmasi atur ulang faktor kedua pasien (`POST /patient/v1/factor-reset-confirmations`, tanpa login) mengirim token yang kedaluwarsa (60 menit sejak pengajuan Layanan Pelanggan, jam server), sudah dipakai, digantikan pengajuan yang lebih baru, milik akun yang tidak aktif, akun yang email-nya berganti kurang dari 72 jam lalu (US-105 AC4g), atau berbentuk salah. Satu kode untuk semua sebab (tidak membuka sebabnya); faktor kedua dan sesi tidak berubah, tanpa efek; penolakan atas token yang dikenal dicatat E-04 hasil gagal | US-207 AC5 (KEPUTUSAN-204 butir 2; usulan amandemen ADR-030 2026-12-14b) | Aktif |
| `3149` | 409 | Email akun ini berganti kurang dari 72 jam lalu. Atur ulang lewat email belum dapat dimulai | Layanan Pelanggan memulai atur ulang faktor kedua pasien (`POST /backoffice/v1/patient-accounts/{account_id}/factor-resets`) untuk akun yang email-nya diganti kurang dari 72 jam lalu (masa tenang US-105 AC4g, jam server database): tautan ke email akun tidak dikirim. Tanpa efek; petugas mengikuti prosedur verifikasi identitas H-05 | US-207 AC5, US-105 AC4g (ADR-030 amandemen 2026-12-07 "Kanal pemulihan WhatsApp") | Aktif |
| `3154` | 409 | Rekening ini tidak dapat Anda putuskan karena Anda yang memasukkannya. Minta Verifikator lain memutuskan | `POST /backoffice/v1/settlement-accounts/{account_id}/decision` oleh akun yang memasukkan rekening itu (US-1923 AC3). Lapis DB: `ck_pba_decision_four_eyes` dan FK komposit `fk_pba_decision_account_entered_by`. Tanpa efek; tercatat di security log | US-1923 AC3 (CR-057 Paket 1) | Aktif |
| `3158` | 409 | ID settlement ini sudah dipakai rekanan lain. Periksa kembali ID dari dashboard DOKU | `POST /backoffice/v1/partners/{partner_id}/settlement-accounts` atau keputusan persetujuan rekening dengan ID settlement yang sedang dipakai rekening Aktif klinik lain (DD A5.4 CR-057, `uqp_partner_bank_account_gateway_recipient_ref_active`). Tanpa efek. Usulan pemakaian kode cadangan CR-057 Paket 1 | US-1923 AC1 (CR-057 Paket 1) | Aktif |
| `3160` | 409 | Klinik tidak ditemukan atau tidak aktif. Pilih klinik dari daftar | `POST /practitioner/v1/registrations` dengan `partner_id` klinik yang tidak ada, tidak aktif, belum diverifikasi, terhapus lunak, atau bukan klinik; jawaban identik untuk semua kasus dan diperiksa sebelum email (anti-enumerasi, US-202 AC4, KEPUTUSAN-1755). Bergantung data sehingga 409, bukan 422 (pola TD-84); tanpa efek |
| `3161` | 409 | Dokumen izin ini sudah disetujui dan tidak dapat diganti | `POST /practitioner/v1/license-documents` untuk jenis dokumen (STR/SIP) yang berkasnya sudah disetujui Verifikator, atau oleh tenaga kesehatan yang sudah terverifikasi (US-202 AC2: dokumen hanya dilengkapi saat Menunggu verifikasi atau Ditolak; perpanjangan SIP mengikuti US-204). Bergantung data sehingga 409, bukan 422 (pola TD-84); tanpa efek, slot unggah tidak terpakai | US-202 AC2 (B2) | Aktif |
| `3170` | 409 | Catat konfirmasi afiliasi dari klinik sebelum menyetujui | Verifikator menyetujui pengajuan tenaga kesehatan (`POST /backoffice/v1/health-worker-verifications/{health_worker_id}/approve`) tanpa konfirmasi afiliasi klinik (tanggal, cara, nama petugas) yang dicatat setelah keputusan terakhir atas tenaga kesehatan itu. Lapis DB: `ck_hw_verif_decision_affiliation`. Tanpa efek; tercatat E-10 hasil gagal `affiliation_not_recorded` | US-203 AC2 | Aktif |
| `3171` | 409 | STR atau SIP sudah berakhir. Pengajuan tidak dapat disetujui | Persetujuan tenaga kesehatan yang punya dokumen izin terbuka dengan tanggal berakhir sebelum hari ini menurut tanggal WIB (berakhir hari ini masih berlaku). Bergantung data dan waktu sehingga 409, bukan 422 (pola TD-84). Tanpa efek; tercatat E-10 hasil gagal `license_expired` | US-203 AC1, BR-102 | Aktif |
| `3172` | 409 | Berkas STR dan SIP belum lengkap. Pengajuan tidak dapat disetujui | Persetujuan tenaga kesehatan yang belum punya STR dan SIP berberkas, atau masih punya dokumen terbuka tanpa berkas (berkas diunggah setelah login pertama, US-202 B2, KEPUTUSAN-1742). Lapis DB: `ck_health_worker_license_file_review`. Tanpa efek; tercatat E-10 hasil gagal `documents_incomplete` | US-203 AC1 | Aktif |
| `3173` | 409 | Pengajuan tenaga kesehatan ini sudah diputuskan | Persetujuan, penolakan, atau pencatatan konfirmasi afiliasi atas pengajuan yang tidak lagi Menunggu verifikasi, termasuk keputusan kedua dari dua Verifikator yang memutuskan bersamaan (keputusan pertama menang: kunci baris `health_worker` `FOR UPDATE`). Tanpa efek; keputusan kalah tercatat E-10 hasil gagal `already_decided` | US-203 (TC-US-203-5) | Aktif |
| `3174` | 409 | Dokumen pengajuan berubah sejak Anda membukanya. Muat ulang lalu periksa kembali | Persetujuan atau penolakan dengan `documents_version` yang berbeda dari dokumen terbuka saat ini (unggahan baru atau berkas yang menyusul sejak detail dibuka; pola `3114` KEPUTUSAN-415). Tanpa efek; tercatat E-10 hasil gagal `application_changed` | US-203 AC1 | Aktif |

### Modul `02` Profil dan verifikasi

| `rc` | HTTP | `message` | Kapan dipakai | Story | Status |
| --- | --- | --- | --- | --- | --- |
| `3201` | 409 | Foto KTP tidak dapat diganti sampai pengajuan diputuskan atau dibatalkan | Pengajuan NIK dan foto KTP baru dikirim saat pengajuan sebelumnya masih "Menunggu verifikasi" (US-106 AC5). Pasien dapat membatalkan pengiriman lebih dulu | US-106 (F1-T61) | Aktif |
| `3202` | 409 | NIK ini tidak dapat dipakai untuk akun Anda. Hubungi Layanan Pelanggan bila ini NIK Anda. | NIK yang dikirim sebagai pemilik akun sudah disetujui sebagai pemilik akun lain (UP-40), **atau** pengajuan NIK sedang ditahan batas berlapis per akun, per NIK, atau per IP (US-106 AC4, KEPUTUSAN-291). Isi respons sama untuk semua sebab supaya keberadaan NIK tidak terbuka | US-106 (F1-T61) | Aktif |
| `3203` | 409 | NIK sudah disetujui sebagai pemilik akun lain. Tolak pengajuan dengan alasan nik_unavailable. | Verifikator menyetujui pengajuan pemilik akun yang NIK-nya sudah disetujui sebagai pemilik akun lain (registri NIK pemilik akun, semua versi kunci blind index), termasuk dua persetujuan NIK yang sama bersamaan. Status tetap "Menunggu verifikasi"; Verifikator lalu menolak dengan `nik_unavailable` (US-201 AC7, UP-40). Hanya untuk Verifikator (backoffice); pasien hanya menerima teks umum `3202`/alasan `nik_unavailable` | US-201 (F1-T62) | Aktif |
| `3204` | 409 | Pengajuan sudah diputuskan | Keputusan Verifikator (setujui/tolak) atas pengajuan yang sudah diputuskan Verifikator lain atau dibatalkan pasien; keputusan pertama yang tersimpan berlaku (US-201 AC5, AB-36). Pihak yang kalah tercatat E-07 hasil gagal | US-201 (F1-T62) | Aktif |
| `3205` | 409 | Pengajuan ini tidak dapat Anda putuskan (pemisahan tugas). Pengajuan diputuskan Verifikator lain. | Verifikator memutuskan pengajuan identitas milik akun pasiennya sendiri (NIK staf = NIK pemilik akun, termasuk anggota keluarga di akun itu), **atau** Verifikator belum punya NIK staf terdaftar (gagal-tertutup). Isi respons sama untuk kedua sebab. Tercatat E-07 hasil gagal (US-201 AC8, KEPUTUSAN-294) | US-201 (F1-T62) | Aktif |
| `3206` | 409 | Konfirmasi data diri Anda terlebih dahulu sebelum melanjutkan | Pasien yang data diri pendaftarannya belum dikonfirmasi (`patient.profile_confirmed_at` kosong, US-101 AC1d, `[USER]` S1) memanggil aksi yang bergantung pada data itu: pengajuan identitas (`POST /patient/v1/care-recipients/{care_recipient_id}/identity-submissions`, US-106) atau slot unggah foto KTP (`POST /patient/v1/ktp-photos/upload-slots`). Ditolak di sisi server tanpa efek, tanpa kuota terpakai; pasien menyelesaikannya lewat `POST /patient/v1/profile/confirmation`. Modul yang bergantung pada data diri dan belum dibangun (transaksi) wajib memakai pagar yang sama (TD-86) | US-101 AC1d, US-106 (F1-T50, KEPUTUSAN-536) | Aktif |
| `3207` | 409 | Identitas penerima layanan belum disetujui | Gerbang layanan berverifikasi (US-107 AC1, AB-01; TD-720): pemesanan layanan berverifikasi untuk penerima layanan milik pemanggil yang identitasnya belum "Disetujui" (`profile::api::service_eligibility` sebelum pemeriksaan ke rekanan, lalu `service_eligibility_in_tx` di transaksi pemesanan). Tanpa efek: tidak ada pesanan, penahanan, atau pemeriksaan ke rekanan. Pertama dipakai `POST /patient/v1/clinic-lab-registrations`; pemesanan konsultasi dan home visit memakai kode yang sama. Penerima layanan milik akun lain tetap `3001` | US-402 (US-107 AC1, TD-720) | Aktif |
| `3208` | 409 | Jadwal yang dipilih sudah tidak tersedia. Pilih jadwal lain | `POST /patient/v1/clinic-lab-registrations`: slot rekanan tidak ada (lagi) di salinan A7.4, sudah lewat, kuota salinan 0, atau sistem rekanan menjawab tidak tersedia pada pemeriksaan sinkron (KU-09, ADR-014 butir 2). Tanpa efek di Ruang Sehat | US-402 AC1 | Aktif |
| `3209` | 409 | Harga layanan berubah. Muat ulang harga terbaru sebelum memesan | `POST /patient/v1/clinic-lab-registrations`: `quoted_price_idr` berbeda dari harga bayar satu orang saat ini (KEPUTUSAN-1766), atau harga rekanan dari pemeriksaan sinkron menghasilkan harga bayar lain (AB-15). Tanpa efek di Ruang Sehat; penahanan rekanan (bila ada) berakhir sendiri pada masa berlakunya | US-402 AC1 (AB-15) | Aktif |
| `3216` | 409 | NIK ini sudah tercatat untuk Anda atau anggota keluarga lain di akun ini | Pasien menambah anggota keluarga (`POST /patient/v1/family-members`) atau mengajukan identitas penerima layanan mana pun di akunnya (`POST /patient/v1/care-recipients/{care_recipient_id}/identity-submissions`) dengan NIK yang sama dengan NIK penerima layanan aktif lain di akun yang sama: NIK pemilik akun (US-108 AC4) atau anggota keluarga lain (US-108 AC5). Dicocokkan dengan semua versi kunci blind index; indeks unik `uqp_care_recipient_patient_id_nik_bidx` lapis kedua. Anggota keluarga yang sudah dihapus tidak dihitung (US-109 AC4). NIK yang sama di akun lain tetap diterima (UP-40, TC-US-108-7). Tanpa efek. Sebelumnya `3005` | US-108 AC4, AC5 (usulan KEPUTUSAN) | Aktif |
| `3217` | 409 | Tanggal lahir baru mengubah dokumen verifikasi (KTP atau Kartu Keluarga). Hapus lalu tambahkan kembali anggota keluarga ini | Pasien mengubah tanggal lahir anggota keluarga (`PUT /patient/v1/family-members/{care_recipient_id}`) sehingga kelompok usianya berpindah antara dewasa (KTP + pernyataan pemilik akun) dan anak (Kartu Keluarga + persetujuan orang tua/wali) (US-108 AC6, AB-04): persetujuan yang tersimpan tidak lagi sesuai. Tanpa efek | US-108 AC6, US-109 AC1 (usulan KEPUTUSAN) | Aktif |
| `3218` | 409 | Jumlah anggota keluarga sudah mencapai batas. Hapus anggota keluarga yang tidak dipakai lebih dulu | Pasien menambah anggota keluarga saat jumlah anggota keluarga aktif di akunnya sudah 20 (`[ASUMSI]` batas teknis pencegah penyalahgunaan, pola batas alamat; PRD tidak membatasi). Dihitung di transaksi sesudah kunci baris pasien. Tanpa efek | US-108 (usulan KEPUTUSAN) | Aktif |

Catatan modul `02`/`06`: `3207` milik gerbang US-107 (modul `02`) dan dipakai bersama semua modul pemesanan. `3208` dan `3209` dipakai modul `06` Pemesanan (`ordering`, US-402) di rentang 32xx karena modul `06` belum punya rentang tercatat di §2 (USULAN; rentang tersendiri untuk modul `06` menunggu keputusan). Kunci `Idempotency-Key` yang sama dengan isian berbeda memakai `3006`; KU-08 (rekanan belum terhubung, habis waktu 5 detik, jawaban salah) memakai `9003`/`4001`/`4002` dari `integration_gateway::api::OutboundError`.

### Modul `11` Konten dan layanan pelanggan

| `rc` | HTTP | `message` | Kapan dipakai | Story | Status |
| --- | --- | --- | --- | --- | --- |
| `3701` | 409 | Tiket sudah selesai lebih dari 7 hari dan tidak dapat dibuka kembali. Ajukan tiket baru | Pasien membalas (`POST /patient/v1/complaints/{ticket_id}/replies`) tiket berstatus Selesai lebih dari 7 hari setelah penutupan; jendela diukur dengan jam server (`Clock`), tepat 7 hari masih termasuk. Tanpa efek: pesan tidak tersimpan dan status tetap Selesai. Dalam 7 hari balasan membuka kembali tiket (`closed → in_progress`, KEPUTUSAN-54). Konflik status lain (perubahan status tidak sah, tiket Selesai menerima balasan staf, penerusan ganda) memakai kode umum `3005`; tiket milik pasien lain atau tidak ada memakai `3001` | US-1104 AC3 (KEPUTUSAN-561, KEPUTUSAN-562) | Aktif |
| `3702` | 403 | Penerusan tiket ke rekanan belum diaktifkan | Layanan Pelanggan memanggil `POST /backoffice/v1/complaints/{ticket_id}/forwards` saat konfigurasi `COMPLAINT_PARTNER_FORWARDING_ENABLED` mati (bawaan; wajib mati di production sampai tabel partner dan FK ada, TD-94). Tanpa efek: tidak ada penanda penerusan dan tidak ada catatan. Peran selain Layanan Pelanggan tetap dijawab `403` umum oleh middleware kebijakan | US-1104 AC2 (KEPUTUSAN-567) | Aktif |

### Modul `05` Katalog

| `rc` | HTTP | `message` | Kapan dipakai | Story | Status |
| --- | --- | --- | --- | --- | --- |
| `2006` | 403 | Akun ini belum diizinkan mengelola master jenis layanan | **DIHENTIKAN, tidak dipakai (`[KEPUTUSAN-577]`).** Kode ini dicadangkan saat sub-peran pengelola master belum diputuskan (penolakan di use case lewat konfigurasi `SERVICE_MASTER_SUB_ROLES`). Setelah user memutuskan hanya Super Admin, penulisan master dijaga kebijakan statis dan sub-peran lain dijawab `2003` oleh middleware (tercatat di security log); konfigurasi dihapus. Nomor tidak dipakai ulang | CR-047 C8 (CR-023) | Dihentikan |
| `2008` | 401 | Autentikasi ulang diperlukan | Aksi berisiko HR korporat menuntut autentikasi ulang: klaim `auth_time` token tidak ada, lebih tua dari 5 menit, atau lebih dari 60 detik di masa depan (toleransi jam). Pemakaian pertama: jawaban rekan HR atas permintaan pemulihan akses (`POST /v1/corporate/access-recovery-requests/{request_id}/peer-responses`), diperiksa sesudah objek terbukti milik perusahaan pemanggil (objek perusahaan lain tetap `3001`); tanpa efek dan tanpa penulisan. BFF korporat memicu login ulang dengan `max_age=0` (A32-T15) dan tidak mengakhiri sesi. Ditambahkan A32-T13b (KEPUTUSAN-910, ADR-011 butir 9). Dipakai juga untuk pengajuan ubah email pasien (`POST /patient/v1/email-change-requests`, US-105 AC4a, KEPUTUSAN-195; F1-T57): aplikasi pasien memicu login ulang `max_age=0` lalu mengirim ulang. Dipakai juga untuk mengakhiri satu sesi dan semua sesi lain pasien (`DELETE /patient/v1/sessions/{session_id}`, `POST /patient/v1/sessions/end-others`; US-110 AC2, AC3, KEPUTUSAN-195), diperiksa sebelum kepemilikan sesi, tanpa efek | ADR-032 butir 7.3 (A32-T13b) | Aktif |
| `3501` | 409 | Kode jenis layanan sudah dipakai | `POST /backoffice/v1/service-types` dengan `code` yang sama dengan jenis layanan lain yang belum dihapus (`uqp_service_type_code`). Kode jenis layanan yang sudah dihapus dapat dipakai lagi | CR-047 C8 (CR-023) | Aktif |
| `3502` | 409 | Harga rekanan untuk layanan ini baru saja berubah. Muat ulang lalu ulangi | `PUT /backoffice/v1/partners/{partner_id}/services/{service_type_id}` bentrok dengan permintaan lain atas pilihan layanan dan waktu berlaku yang sama (`uqp_partner_service_price_offer_id_effective_from`, `uqp_partner_service_offer_partner_id_service_type_id`) | CR-047 C8 (KEPUTUSAN-547) | Aktif |
| `3503` | 409 | Jenis layanan masih dipilih rekanan. Cabut pilihan layanan di rekanan lebih dulu | `POST /backoffice/v1/service-types/{service_type_id}/delete` atas jenis layanan yang masih dipilih sedikitnya satu rekanan (pilihan layanan belum dicabut). Pemeriksaan di transaksi yang mengunci baris jenis layanan, sehingga tidak berbalapan dengan pemilihan baru (`[KEPUTUSAN-572]`) | CR-047 C8 (CR-023) | Aktif |

Catatan modul `05`: rekanan, jenis layanan, atau pilihan layanan yang tidak ada atau sudah dihapus memakai `3001`; harga di luar 0 sampai 999.999.999.999 dan isian tidak valid memakai `1001`; HR dari perusahaan yang belum Aktif ke `GET /v1/corporate/catalog` memakai `2003` (Menunggu verifikasi atau Ditolak) atau `2004` (Nonaktif) dari middleware cakupan perusahaan (US-1905 AC4). Dicadangkan `[KEPUTUSAN-555]`.

Cadangan CR-057 (pembayaran invoice korporat lewat DOKU, ADR-036; dicadangkan di Paket 0, 2026-12-09, belum Aktif): rentang 3150 sampai 3159 dicadangkan untuk modul `05` pembayaran korporat. Kode masuk tabel di atas (status Aktif) di task yang pertama kali memakainya, bersama pesan final dan test. Rencana pemakaian: 3150 metode pembayaran tidak tersedia untuk invoice ini (penjaga split atau tarif metode, US-1921 AC8; tanpa sebab internal ke HR); 3151 pembayaran belum dapat dibuat, coba lagi nanti (penjaga gagal-tertutup ADR-036 butir 2, US-1921 AC8); 3152 masih ada instruksi pembayaran aktif (pilih metode lain, batal pesanan, atau invoice pengganti selama instruksi aktif; US-1909 AC8, US-1920 AC10, US-1921 AC6); 3153 invoice tidak dapat dibayar karena Lunas, Dibatalkan, lewat jatuh tempo, atau pesanannya Dibatalkan (US-1921 AC4); 3154 rekening settlement tidak dapat Anda putuskan karena Anda yang memasukkannya (US-1923 AC3; lapis DB `ck_pba_decision_four_eyes`); 3155 biaya metode berubah, setujui ulang (US-1921 AC9); 3156 pesanan tidak dapat ditutup manual pada status sekarang (hanya dari Lunas, menunggu jadwal atau Terjadwal; US-1925 AC8, `[USER]` Q5 = A); 3157 pesanan sudah punya pengajuan penutupan manual yang menunggu (US-1925 AC8); 3158 ID settlement sudah dipakai rekanan lain (Aktif sejak CR-057 Paket 1); 3159 cadangan. Kode yang sudah ada dipakai ulang: `3122` cakupannya diperluas ke pengaturan pajak per pihak yang belum lengkap (US-1906 AC1f, US-1926 AC3); `3147` dipakai juga untuk keputusan catatan penyelesaian manual dan penutupan manual pesanan oleh pengajunya sendiri (US-1925 AC2, AC7); `3005` untuk nomor faktur pajak atas invoice yang belum Lunas (US-1926 AC5). Usulan `[KEPUTUSAN-1636]`, 3156 dan 3157 `[KEPUTUSAN-1639]`.

### Modul `08` Pembayaran

| `rc` | HTTP | `message` | Kapan dipakai | Story | Status |
| --- | --- | --- | --- | --- | --- |
| `2009` | 401 | Notifikasi tidak dapat diverifikasi | Rute notifikasi payment gateway `POST /webhook/doku/payment-notifications` (ADR-033, tanpa token Keycloak) menolak kiriman tanpa rincian: header `Client-Id`, `Request-Id`, `Request-Timestamp`, atau `Signature` tidak ada, kosong, atau ganda; `Client-Id` asing; tanda tangan HMAC salah atau rusak; stempel waktu rusak atau di luar jendela kesegaran (KEPUTUSAN-696); atau ada query string. Jawaban sama untuk semua sebab (ADR-033 butir 6); tidak ada yang disimpan; kegagalan keaslian dicatat di security log | TD-126 (CR-057 Paket 2A) | Aktif |

Catatan modul `13` Gateway integrasi (US-1401, US-1402; Partner Integration API `/partner/v1`, ADR-014): tanpa kode modul baru. Token tidak sah, bukan realm `integrasi`, klien tidak dikenal, dicabut, atau rekanannya tidak boleh memakai API memakai `2001` (401) seragam; header `Idempotency-Key` tidak ada atau tidak sah dan JSON rusak memakai `1003` (400); jenis media salah `1004` (415); badan melebihi 512 KiB `1005` (413); isian tidak valid (seluruh pesan ditolak) `1001` (422) dengan `errors` per isian; kunci idempotensi sama dengan isi berbeda `3006` (409); batas laju per rekanan `1006` (429); slot rekanan lain atau tidak ada `3001` (404); API tidak diaktifkan (realm `integrasi` tidak dikonfigurasi) `3001` (404) seperti rute tidak dikenal.

Catatan modul `13` bagian keluar (US-1403; pemeriksaan sebelum bayar dan webhook ke rekanan, ADR-014 butir 2-5): tanpa kode modul baru dan tanpa endpoint baru. `integration_gateway::api::OutboundError` memetakan KU-08 untuk modul pemanggil (US-402 dkk.): habis waktu 5 detik `4001` (504); rekanan menjawab selain 2xx (termasuk 3xx, redirect tidak diikuti), badan tidak sesuai kontrak, endpoint tidak dapat dihubungi, atau alamatnya ditolak pencegahan SSRF `4002` (502); rekanan belum punya URL endpoint aktif atau klien integrasi aktif `9003` (503); galat pemanggil/internal `9001` (500). Pembayaran tidak dibuat untuk semua kasus itu (ADR-014 butir 5). Log galat keluar (DD A18.4, arah `outbound_webhook`/`outbound_sync_check`) memakai kode yang sama.

Catatan modul `08`: kiriman ulang `Request-Id` yang sama dengan isi berbeda (konflik isi, ADR-033 butir 6) memakai `3006` (409); badan melebihi 64 KiB memakai `1005` (413); batas laju atau batas konkurensi rute notifikasi memakai `1006` (429); database tidak tersedia memakai `9003` (503) supaya penyedia mencoba lagi; rute yang belum dikonfigurasi (tanpa Secret Key) dijawab `3001` (404) seperti rute tidak dikenal. Notifikasi sah, termasuk kiriman ulang dan isi tak terbaca ber-HMAC sah, dijawab `0000` (200).
