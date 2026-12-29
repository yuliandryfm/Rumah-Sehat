# ADR-030: Aksi Keycloak Admin REST yang membutuhkan `manage-users` hanya dijalankan proses `worker`, lewat niat dan job outbox dengan daftar jenis tertutup

Status: **Diterima** (2026-11-22, `[USER]` Telegram "A"; `[KEPUTUSAN-302]`). Satu butir menunggu keputusan user: butir 4, jalur password pada pendaftaran mandiri (pasien US-101, HR US-1901). Lihat bagian "Butir yang menunggu keputusan user". Usulan revisi butir 3 (penghapusan pengguna Keycloak berkredensial untuk pendaftaran pasien kedaluwarsa) berstatus **Diusulkan**, bukan Diterima (bagian "Usulan revisi butir 3", P30-3).
Catatan 2026-12-28: **amandemen KEPUTUSAN-752/TD-460** (bagian "Amandemen 2026-12-28", jenis job `idp_sync_wa_phone` tujuan `wa_phone_sync`, hanya GET; tanpa peran Keycloak baru): **Diterima** 2026-12-29 sesudah code review, review DBA, dan review keamanan T1 LULUS (KEPUTUSAN-3965). Butir 1–11 tidak diubah.
Catatan 2026-12-14: **usulan amandemen US-207** (bagian "Amandemen 2026-12-14", jenis job `idp_enable_user` tujuan `account_reactivation`, dan pencabutan sesi `account_deactivated` di `idp_disable_user`; tanpa peran Keycloak baru): **Diusulkan**, menunggu keputusan orkestrator dan review keamanan T1. Butir 1–11 tidak diubah.
Catatan 2026-12-13: **diamandemen US-110 bagian pasien** (bagian "Amandemen 2026-12-13", jenis job `idp_list_sessions`, `idp_end_session`, dan tujuan `user_request` untuk `idp_end_other_sessions`; tanpa peran Keycloak baru): Diterima sebagai keputusan teknis orkestrator, menunggu review keamanan T1 di gate. Butir 1–11 tidak diubah.
Catatan 2026-12-07: **usulan amandemen F1-T57** (bagian "Amandemen 2026-12-07", jenis job `idp_update_email` dan lanjutannya `idp_end_other_sessions` untuk ubah email pasien US-105 AC4): **Diusulkan, menunggu review keamanan T1**. Butir 1–11 tidak diubah. Revisi sesudah review pertama (keamanan BLOKIR-1, DBA B1) dan keputusan pemilik 2026-12-07 15:49 UTC (pemberitahuan sebelum perubahan, masa tenang 72 jam) ada di bagian yang sama.
Catatan 2026-12-05: **diamandemen A32-T14 bagian B0** (bagian "Amandemen 2026-12-05" sebelum riwayat revisi): dua jenis job pemulihan akses HR (`idp_reset_wa_factor`, `idp_send_wa_reenroll`) yang sudah disetujui sebagai tabel amandemen di ADR-032 butir 7.3 `[USER]` KEPUTUSAN-920, ditambah perincian teknis dan peta izin admin event per jenis job (KEPUTUSAN-1028). Butir 1–11 tidak diubah. Status review amandemen: review keamanan T1 atas B0–B2 (e2953a8) **LULUS DENGAN CATATAN**, dengan butir "amandemen ADR-030 tidak memperluas kuasa" lulus; fact-check B0 (4006238) **TIDAK LULUS** dengan satu blokir pada KEPUTUSAN-994 dan catatan ADR-032, bukan pada isi amandemen ini. Blokir dan catatan non-blokir (lokasi SRC-1721, syarat `disabled == true`, rujukan KEPUTUSAN-1025) diperbaiki di perbaikan review B0–B2 dan menunggu fact-check ulang.
Catatan 2026-11-30: **dipengaruhi CR-048** (`docs/backlog.md`). Amandemen ADR-032 untuk ADR ini (job `idp_reset_wa_factor`, `idp_send_wa_reenroll`, dan nomor belum terverifikasi di `idp_create_user`) akan berlaku juga untuk realm selain `korporat` bila CR-048 disetujui; isi ADR ini belum diubah.
Mengubah: ADR-011 butir 2 (klien Admin REST backend), butir 6 (pendaftaran dan pembuatan akun), dan butir 8 (penonaktifan di Keycloak); ADR-027 butir 3 (klien Admin REST realm `korporat`, pendaftaran mandiri dengan kompensasi). Juga KEPUTUSAN-201 kolom "alternatif ditolak" dan `docs/07-klarifikasi-ac-fase-1.md` §2.7 butir 4 poin 2 (pembuatan akun asinkron ditolak), dengan syarat butir 4 ADR ini.
Tidak mengubah: ADR-019 (topologi proses `api`/`realtime`/`worker` tetap), ADR-007 (antrean job di PostgreSQL dipakai apa adanya), ADR-009 (audit lewat outbox).
Tanggal: 2026-11-22
Tingkat ketelitian: T1 (autentikasi dan konfigurasi Keycloak, `aturan-kerja.md` §1)

## Konteks

**Temuan review yang memicu.**
- TD-26 (review F1-T65, High): klien `rs-backend-admin-manager` di realm `admin` memegang `manage-users`, sehingga dapat mereset password dan menghapus OTP semua admin, termasuk Super Admin. Gerbangnya: klien itu belum boleh dipakai proses `api` `[DOK: backlog.md]`.
- TD-30 (review F1-T50, High): klien `rs-backend-registrar` di realm `pasien` memegang `manage-users` di proses `api`. Bila `api` diretas, penyerang dapat mereset password, menghapus OTP, mengubah email, dan menghapus akun semua pasien. Gerbangnya: sebelum production `[DOK: backlog.md]`.
- Pendaftaran HR dan undangan HR di realm `korporat` (F1-T101, F1-T105, F1-T107) akan membutuhkan klien sejenis `[DOK: 07-phase-plan.md]`.

**Kemampuan Keycloak 26.8.2 yang relevan.**
- Endpoint pengguna dan izin yang diperiksanya `[SRC-842]` `[SRC-843]`:
  - butuh `requireManage`: membuat pengguna, mengubah pengguna (termasuk email dan `enabled`), menghapus pengguna, menghapus kredensial, `execute-actions-email`, `send-verify-email`, dan `logout`;
  - butuh `requireResetPassword`: hanya `reset-password`;
  - butuh `requireQuery`: mencari pengguna.
- Tidak ada peran admin realm yang lebih sempit dari `manage-users` untuk membuat pengguna atau mengirim email aksi `[SRC-844]`.
- Uji F1-T65 dengan token klien `manage-users` membuktikan `POST users`, `execute-actions-email`, `PUT enabled=false`, `logout`, dan `DELETE` berhasil, sedangkan akses ke klien, event, impersonasi, dan realm lain ditolak `[SRC-674]`.
- Tautan `execute-actions-email` sekali pakai untuk aksi bawaan dan berlaku sesuai `lifespan` `[SRC-672]`. Admin REST mewajibkan cakupan `kc-admin-api` `[SRC-625]`.
- **Fine-grained admin permissions v2 (FGAP v2)** `[SRC-840]` `[SRC-841]`:
  - diaktifkan per realm;
  - pemegang peran seperti `manage-users` melewati mekanismenya ("will skip the mechanisms provided by this feature"); di kode, `canManage` dan `canResetPassword` langsung `true` bagi pemegang `MANAGE_USERS`;
  - scope pengguna saling independen. `reset-password` jatuh ke `manage` hanya bila tidak ada permission `reset-password`, dan policy dapat berlogika `NEGATIVE`. Jadi permission tolak untuk `reset-password` mungkin dibuat, tetapi hanya berlaku untuk klien yang **tidak** memegang peran `manage-users`;
  - permission dapat dibatasi ke *All Users* atau *Specific Groups*.
- Atribut pengguna yang tidak dideklarasikan di user profile diabaikan server. Atribut tak terkelola nonaktif secara bawaan. Izin lihat dan ubah per atribut dapat dibatasi ke Admin `[SRC-845]`. Pencarian pengguna mendukung parameter `q` untuk atribut kustom `[SRC-843]`.
- Admin event dapat diambil lewat `GET admin-events` dengan filter `authClient`, `operationTypes`, `resourcePath`, dan `resourceTypes`, dengan peran `view-events` `[SRC-846]` `[SRC-621]`. Admin event sudah aktif di realm `pasien`, `admin`, dan `korporat` (`adminEventsEnabled: true`) `[DOK: infra/keycloak/realms/*.json]`.

**Topologi.**
- Yang publik hanya load balancer 443 ke Caddy, yang meneruskan ke `api` dan BFF `[DOK: adr/ADR-025-hosting-vps-openbao.md]` butir 3.
- Proses `worker` tidak membuka port HTTP. Saat ini ia menjalankan pengambil event Keycloak (F1-T34) dengan klien `rs-backend-event-reader` (`view-events`) `[DOK: apps/rs-backend/src/cli.rs]`.
- Setiap proses punya identitas OpenBao dengan policy minimum `[DOK: adr/ADR-025-hosting-vps-openbao.md]` butir 7.

**Batasan dari keputusan sebelumnya.**
- KEPUTUSAN-201 dan klarifikasi §2.7 butir 4 menolak pembuatan akun asinkron, karena password teks asli akan tersimpan di muatan job `[DOK: decision-log.md]` `[DOK: 07-klarifikasi-ac-fase-1.md]`.
- US-101 AC3 dan UP-73 mewajibkan respons pendaftaran yang tidak dapat dibedakan dan waktu respons yang ditahan 900 ms `[DOK: 03-prd.md]` `[USER] C2-B4`.
- NFR-PERF-05 menetapkan notifikasi diserahkan ke penyedia kanal ≤ 1 menit setelah kejadian `[DOK: 03-prd.md]`.

## Keputusan

### 1. Rahasia `manage-users` hanya ada di proses `worker` `[KEPUTUSAN-302]`

- Setiap realm punya satu klien layanan ber-`manage-users`:
  - `pasien`: `rs-backend-registrar`;
  - `admin`: `rs-backend-admin-manager`;
  - `korporat`: klien baru dengan pola nama yang sama, ditetapkan di task.

  Rahasianya disimpan di KV OpenBao pada path yang hanya dapat dibaca identitas OpenBao `worker` (ADR-025 butir 7). Identitas `api`, BFF, `email-relay`, dan perintah CLI tidak punya hak baca atas path itu.
- Konfigurasi `api` (`ApiConfig`) tidak memuat rahasia, alamat, atau konstruktor klien Admin REST pengguna. Perintah bootstrap Super Admin (US-208 AC4) juga hanya mencatat niat (butir 2) dan tidak lagi memegang rahasia. Arch-check menolak pemakaian tipe klien Admin REST pengguna di luar modul worker.
- Klien `rs-backend-event-reader` (`view-events`) tidak berubah.
- `worker` tetap tanpa port HTTP masuk dan berjalan minimal dua instans (ADR-019 butir 3). Job diambil dengan `FOR UPDATE SKIP LOCKED` lewat `platform-jobs` (ADR-007).

### 2. Niat dan job dicatat dalam satu transaksi beraudit `[KEPUTUSAN-302]` `[KEPUTUSAN-283]`

- `api` (atau perintah bootstrap) mencatat, di dalam satu `in_audited_tx`:
  - perubahan bisnis (akun berstatus menunggu, butir 5; bukti persetujuan; peran);
  - satu baris **niat penyediaan identitas**: realm, jenis operasi, akun, aktor pemohon, waktu;
  - event audit (E-04, E-10, E-11, E-13 sesuai use case);
  - job di `app.job`.

  Semuanya tersimpan bersama atau batal bersama.
- Muatan job hanya berisi ID niat: tanpa email, nama, password, atau data pribadi lain (sejalan TD-14). Kunci deduplikasi job diturunkan dari ID niat.
- Kelas tabel niat dan riwayat statusnya mengikuti ADR-008, ditetapkan saat task bersama DBA.

### 3. Daftar jenis job tertutup `[KEPUTUSAN-302]`

Jenis job adalah enum di kode. Jenis yang tidak dikenal digagalkan dan memicu peringatan. Susunan required action, `lifespan`, `client_id`, dan `redirect_uri` ditetapkan di kode per realm dan per tujuan, tidak pernah diambil dari muatan job atau dari baris niat.

Setiap prasyarat diperiksa terhadap **keadaan di Keycloak**, bukan hanya terhadap database aplikasi, karena database aplikasi dapat ditulis oleh `api` yang diretas.

| Jenis | Panggilan Keycloak | Prasyarat yang diperiksa worker | Dampak bila `api` diretas lalu menyisipkan job jenis ini |
| --- | --- | --- | --- |
| `idp_create_user` | `POST users`: username = email, `enabled: true`, `emailVerified: false`, atribut `rs_intent_id` = ID niat, tanpa kredensial kecuali diputuskan lain di butir 4 `[SRC-843]` `[SRC-674]` | Niat berstatus menunggu; akun berstatus `pending_provisioning` tanpa `idp_subject` | Pengguna tanpa kredensial dibuat (spam, penguasaan alamat email sebelum pemiliknya mendaftar). Tidak ada akses ke akun yang sudah ada |
| `idp_send_activation` | `PUT users/{id}/execute-actions-email?lifespan=…` `[SRC-672]` | `rs_intent_id` di Keycloak sama dengan niat; pengguna belum punya kredensial (tanpa password, atau `emailVerified: false` bila butir 4 memilih R2); batas kirim ulang US-101 AC2b | Email aksi terkirim ke alamat pemilik yang sah. Tidak ada pengambilalihan |
| `idp_disable_user` | `PUT users/{id}` `enabled: false`, lalu `POST users/{id}/logout` `[SRC-72]` `[SRC-674]` | Akun di database aplikasi sudah `inactive`, yang menurut KU-10 sudah menolak akses (ADR-011 butir 8) | Penolakan layanan. Hak ini tidak melebihi hak tulis database yang sudah dipegang `api` |
| `idp_logout_user` | `POST users/{id}/logout` | Alasan tercatat, misalnya pencabutan sesi setelah atur ulang (TD-33) | Sesi pengguna berakhir (penolakan layanan) |
| `idp_delete_orphan` (kompensasi) | `DELETE users/{id}` | `rs_intent_id` sama dengan niat yang gagal atau batal; pengguna tanpa kredensial (daftar `credentials`, butuh `view`, termasuk dalam `manage-users` `[SRC-841]` `[SRC-842]`); akun aplikasi belum aktif | Hanya pengguna yang belum pernah aktif dan dibuat oleh niat itu yang terhapus. Akun yang sudah ada tidak tersentuh (KEPUTUSAN-201 butir 2) |
| `idp_reconcile` (terjadwal) | `GET users?q=rs_intent_id:…` atau `GET users?email=…&exact=true` dengan `briefRepresentation=false` `[SRC-843]` | Nilai atribut dicocokkan persis di worker, tidak mengandalkan semantik pencarian | Hanya baca. Hasilnya diteruskan ke `idp_delete_orphan` atau dipakai untuk mengadopsi `idp_subject` |

**Dilarang bagi klien worker dan tidak termasuk daftar:**
- `reset-password`;
- menghapus kredensial;
- mengubah email, username, atau atribut pengguna yang sudah ada;
- pemetaan peran, keanggotaan grup, dan impersonasi;
- semua resource selain `users`.

Menambah jenis job berarti merevisi ADR ini dan menjalani review keamanan T1. Tiga fitur mendatang membutuhkan revisi itu:
- ubah email (US-105 AC4) dan reset MFA oleh Layanan Pelanggan (US-207 AC5). Keduanya dapat dipakai untuk mengambil alih akun, sehingga butuh analisis ancaman tersendiri;
- akhiri satu sesi (US-110).

### 4. Password pada pendaftaran mandiri: menunggu keputusan user

- **Yang berlaku apa pun pilihannya:** password teks asli tidak pernah disimpan di muatan job, baris niat, tabel mana pun, atau log. Dasar KEPUTUSAN-201 tetap berlaku.
- **Pilihan R1 (usulan):** formulir pendaftaran pasien (US-101) dan HR (US-1901) tidak lagi memuat password.
  - Tautan aktivasi dari `idp_send_activation` memuat `VERIFY_EMAIL` dan `UPDATE_PASSWORD`, sama seperti undangan admin yang sudah diuji `[SRC-674]`. Kebijakan password NFR-SEC-03 ditegakkan di halaman Keycloak, seperti aktivasi admin (US-101 AC1a sudah mencakup jalur itu) `[DOK: 03-prd.md]`.
  - Password tidak pernah melewati `api`.
  - Apakah `CONFIGURE_TOTP` ikut di tautan itu, atau tetap di login pertama (US-101 AC5), ditetapkan bersama keputusan ini.
- **Pilihan R2:** password tetap diisi di formulir.
  - `api` mengenkripsi password dengan kunci Transit khusus. `api` hanya punya hak `encrypt`, sedangkan `worker` hanya `decrypt`.
  - Ciphertext disimpan di tabel terpisah berumur pendek, lalu dihapus setelah dipakai atau kedaluwarsa. Job hanya membawa ID.
  - Risiko sisanya: ciphertext ikut WAL dan backup PITR selama 35 hari, sehingga kompromi identitas `worker` ditambah salinan backup dapat membuka password. Pilihan ini juga menafsirkan ulang dasar KEPUTUSAN-201 dan wajib direview keamanan.
- **Sampai diputuskan:**
  - jalur undangan (US-208, US-1903, US-1904 AC2), yang tidak membawa password, dapat dikerjakan;
  - pendaftaran pasien dan HR tetap memakai rancangan lama hanya di lokal dan staging. Gerbang TD-30 (sebelum production) tetap berlaku.

### 5. Keadaan akun menunggu tanpa `idp_subject` `[KEPUTUSAN-302]`

- Status akun ditambah `pending_provisioning`, dan `idp_subject` boleh kosong hanya pada status itu (constraint CHECK, ditetapkan lewat file migrasi bersama DBA).
- Akun di status ini tidak dapat masuk, karena belum ada user Keycloak.
- Email di `app.account` hanya salinan tanpa constraint unik. Keunikan email tetap ditangani Keycloak per realm `[KEPUTUSAN-46]` `[USER] T4-G3`. Agar dua pendaftaran bersamaan dengan email yang sama tidak sama-sama membuat niat dan bukti persetujuan, `api` mengambil kunci advisory transaksi atas (realm, email ternormalisasi) sebelum memeriksa akun yang belum terhapus di realm itu (butir 7). Mekanismenya dikonfirmasi DBA saat task. Kasus sisa, yaitu user Keycloak ada tetapi akun aplikasinya tidak, tertangkap lewat 409 di worker.
- Transisinya:
  - `pending_provisioning` → `pending_activation` setelah `idp_create_user` berhasil dan `idp_subject` terisi (aktivasi admin dan HR, serta email belum terverifikasi untuk pasien), lalu → `active`;
  - bila percobaan ulang habis atau galat permanen: akun dihapus lunak dengan `delete_reason` penyediaan gagal (ADR-003), `idp_delete_orphan` dijadwalkan bila user Keycloak sempat terbentuk, dan email dapat dipakai mendaftar ulang (US-101 AC1b).
- Perlakuan bukti persetujuan (ADR-004, immutable) milik akun yang gagal dibuat, misalnya entri pembalik, ditetapkan saat task bersama DBA dan Petugas PDP.

### 6. Idempotensi `[KEPUTUSAN-302]`

- **Satu niat, satu efek.** Kunci deduplikasi job per niat. Kirim ulang tautan dicatat sebagai niat baru dengan batas laju US-101 AC2b.
- **Atribut `rs_intent_id`** dideklarasikan di user profile tiap realm dengan izin lihat dan ubah hanya Admin, dan tidak dipetakan ke token `[SRC-845]`. Bila `POST users` gagal batas waktu, 5xx, atau 409:
  - worker mencari pengguna lewat atribut atau email;
  - worker mengadopsi `idp_subject` hanya bila nilai atributnya sama persis dengan ID niat;
  - bila tidak sama, kasusnya diperlakukan sebagai "email sudah terdaftar" (butir 7).
- Hasil (`idp_subject`, status niat, event audit E-04/E-10) dicatat dalam satu transaksi dengan penandaan job selesai. `complete` menerima transaksi pemanggil `[DOK: crates/platform-jobs/src/queue.rs]`, sehingga hasil tidak tercatat dua kali bila sewa job hilang.

### 7. Respons API tetap seragam `[KEPUTUSAN-302]` `[USER] C2-B4`

- **Pendaftaran mandiri (US-101, US-1901):**
  - selalu `202` dengan isi yang sama ("Cek email Anda untuk melanjutkan"), ditahan sampai 900 ms (US-101 AC3, US-1901 AC4);
  - bila di realm itu sudah ada akun belum terhapus dengan email yang sama (butir 5), `api` tidak membuat niat maupun bukti persetujuan. Ia hanya menjadwalkan email pemberitahuan "Anda sudah punya akun" lewat jalur email aplikasi, dengan batas per alamat KEPUTUSAN-192 (US-101 AC3: akun lama tidak berubah, tidak ada persetujuan baru);
  - bila user Keycloak ada tetapi akun aplikasinya tidak (yatim tanpa `rs_intent_id` yang cocok), worker menerima 409, menjadwalkan pemberitahuan yang sama, lalu menghapus lunak akun menunggu. Bukti persetujuan yang sempat tercatat diperlakukan menurut butir 5. Kasus ini adalah anomali yang juga dibersihkan rekonsiliasi.

  Karena `api` tidak lagi memanggil Keycloak di jalur ini, selisih waktu dari panggilan Keycloak (catatan P2-1 review Tahap 7) hilang.
- **Undangan admin dan HR (US-208, US-1903, US-1904 AC2):**
  - `202` dengan ID akun dan status penyediaan;
  - backoffice menampilkan status "undangan diproses", "terkirim", atau "gagal";
  - konflik email di realm `admin` tetap ditampilkan ke Super Admin, sama dengan perilaku F1-T65 untuk pengguna internal;
  - perilaku undangan HR ke email yang sudah terdaftar di realm `korporat` `[TIDAK DIKETAHUI]` (lihat bagian di bawah).

### 8. Jeda dan target penyerahan

- Pengguna akan menerima email aktivasi beberapa detik setelah respons. Target teknisnya: email diserahkan ke Keycloak, lalu ke `email-relay`, ≤ 1 menit setelah niat tercatat (NFR-PERF-05).
- Interval polling job jenis IdP ditetapkan di task, dan p95 jedanya diukur di uji integrasi.

### 9. Pemantauan dan peringatan `[KEPUTUSAN-302]`

Pengambil event F1-T34 (klien `view-events`) juga mengambil admin event per realm dengan filter `authClient` = klien worker `[SRC-846]`. Peringatan keamanan (security log, ADR-010) dibunyikan bila:
- (a) pasangan `operationType`/`resourcePath` di luar peta izin per jenis job. Contohnya `reset-password`, `credentials`, `role-mappings`, `groups`, atau resource selain `users`;
- (b) ada admin event klien worker tanpa catatan operasi worker yang cocok (ID niat, ID pengguna Keycloak, operasi, jendela waktu). Ini mendeteksi rahasia klien yang dicuri lalu dipakai di luar worker;
- (c) niat tertahan di `pending_provisioning` melewati ambang, job IdP gagal permanen, atau rekonsiliasi menemukan pengguna yatim.

Nilai `operationType`, `resourcePath`, dan `authClient` (ID internal atau `clientId`) untuk setiap panggilan diamati lewat `scripts/keycloak-check.sh`, tidak diasumsikan. Masa simpan admin event mengikuti ADR-011 butir 10.

### 10. FGAP v2 sebagai pelengkap opsional, bukan syarat penutupan TD-26/TD-30

- Klien worker dapat melepas peran `manage-users`, lalu diberi permission FGAP v2 `view` dan `manage` *All Users* ditambah permission `reset-password` berpolicy `NEGATIVE`. Dengan begitu `PUT reset-password` tertolak `[SRC-840]` `[SRC-841]`.
- Manfaatnya kecil, karena `manage` tetap mengizinkan `execute-actions-email`, penghapusan kredensial, dan perubahan email `[SRC-842]`, yang cukup untuk mengambil alih akun.
- Pembatasan per grup juga tidak mengurangi jangkauan, karena semua pengguna realm dibuat lewat worker dan termasuk satu kelas yang sama.
- Diputuskan saat task berdasarkan biaya konfigurasi (fitur per realm, policy sebagai kode, uji di `keycloak-check`).

### 11. Realm lain

Realm `nakes` (US-202) belum punya klien `manage-users`. Saat dibangun, ADR ini berlaku sebagai pola bawaan kecuali diputuskan lain lewat ADR. Backend RME adalah sistem terpisah dan memutuskan sendiri, dengan ADR ini sebagai rujukan.

## Alternatif yang ditolak

- **B: FGAP v2 saja, klien tetap di `api`.** Permission tolak hanya menutup `reset-password`. Klien yang memegang `manage` tetap dapat mengirim `UPDATE_PASSWORD`, menghapus OTP, dan mengubah email `[SRC-840]` `[SRC-842]`. Klien yang memegang peran `manage-users` malah melewati FGAP sepenuhnya `[SRC-841]`. Pengurangannya kecil, sehingga hanya dipakai sebagai pelengkap (butir 10) `[USER]` (KEPUTUSAN-302).
- **C: menerima risiko di `api` dengan peringatan admin event saja.** Kompromi `api`, satu-satunya proses backend yang menerima lalu lintas internet, langsung memberi kendali atas semua akun di tiga realm. Peringatan baru berbunyi setelah pengambilalihan terjadi `[USER]` (KEPUTUSAN-302).
- **D: layanan penyedia identitas terpisah dengan HTTP internal sinkron dari `api`.** `api` yang diretas tetap dapat memanggil operasi layanan itu, sehingga wewenangnya setara dengan menyisipkan job. Pola ini menambah layanan jaringan dan autentikasi antarproses baru, tanpa pengurangan risiko dibanding butir 3.
- **E: pendaftaran bawaan Keycloak ("User Registration" ON).** Bertentangan dengan KEPUTUSAN-201 butir 1 (jalur tidak terdokumentasi, 6.3.4 L2) dan dengan kewajiban persetujuan sebelum akun dibuat (US-101 AC4).
- **Status quo (pembuatan sinkron di `api`, worker hanya untuk kompensasi).** Rahasia `manage-users` tetap di proses yang menghadap internet (TD-26, TD-30).

## Konsekuensi

**Positif.**
- Kompromi `api` tidak lagi memberi kemampuan reset password, hapus OTP, ubah email, atau hapus akun yang sudah aktif. Dampak terburuk jenis job tertutup adalah penolakan layanan dan pembuatan pengguna tanpa kredensial (butir 3).
- Jalur pendaftaran tidak lagi bergantung pada ketersediaan Keycloak saat respons. Penyamaan waktu 900 ms lebih mudah dipenuhi.

**Negatif dan risiko sisa.**
- `worker` kini memegang `manage-users` di tiga realm. Kompromi `worker` (butuh pergerakan lateral, tanpa port masuk) setara dengan kondisi lama di `api`. Mitigasinya: rahasia hanya di identitas OpenBao `worker`, peringatan butir 9 (b), dan rotasi rahasia.
- Pengguna menunggu beberapa detik sebelum email tiba. Kegagalan penyediaan tidak lagi tampil sebagai pesan "gagal, coba lagi" di layar pendaftaran.
- Rancangan bertambah satu status akun, satu tabel niat, enam jenis job, atribut user profile, rekonsiliasi, dan peringatan baru. Semuanya masuk modul kritis T1 (Autentikasi, sesi, dan MFA).

**Dampak ke dokumen lain.**

| Dokumen | Butir | Perubahan |
| --- | --- | --- |
| ADR-011 | Butir 2 | Klien Admin REST per realm dengan peran minimum dipegang proses `worker`, bukan backend secara umum |
| ADR-011 | Butir 6 | Pembuatan user Keycloak dan kompensasinya dijalankan worker dari niat. Urutannya berubah: akun dan bukti persetujuan tercatat lebih dulu dengan status `pending_provisioning` |
| ADR-011 | Butir 8 | Penonaktifan dan logout di Keycloak lewat job `idp_disable_user`. Penolakan seketika tetap lewat database aplikasi dan cache (tidak berubah) |
| ADR-027 | Butir 3 | Klien Admin REST realm `korporat` hanya di `worker`. Pendaftaran mandiri dan undangan HR mengikuti butir 2–7 |
| ADR-025 | Butir 7 | Policy identitas `worker` ditambah baca KV rahasia klien `manage-users` per realm. Policy `api` tidak boleh memuatnya |
| KEPUTUSAN-201, klarifikasi §2.7 butir 4 | Alternatif ditolak | Pembuatan akun asinkron kini dipilih, dengan syarat password tidak disimpan (butir 4) |
| KEPUTUSAN-288 | Alasan | Endpoint pendaftaran tidak lagi memanggil Keycloak secara sinkron. Keycloak efemeral di langkah Schemathesis ditinjau ulang di task dan tidak dihapus tanpa izin user (melonggarkan verifikasi) |
| PRD US-101 | AC1, AC1b, AC2b; AC1a bila R1 | AC1: email dikirim beberapa detik setelah respons. AC1b: pesan gagal dan tombol coba lagi diganti dengan "email tidak tiba, daftar ulang atau kirim ulang". Penghapusan kompensasi tetap lewat antrean job. AC2b: kirim ulang lewat worker. Bila R1: formulir tanpa password, dan AC1a pindah ke halaman aktivasi Keycloak |
| PRD US-208 | AC1, AC4 | Status "undangan diproses" sebelum "menunggu aktivasi". Bootstrap mencatat niat, dan undangan dikirim worker |
| PRD US-1901, US-1903, US-1904 | US-1901 AC1/AC5, US-1903 AC1, US-1904 AC2/AC5 | Pendaftaran dan undangan asinkron. Penonaktifan di Keycloak menyusul, sedangkan penolakan sesi tetap seketika (KU-10). Bila R1, password HR diatur lewat tautan aktivasi |
| Backlog | TD-26, TD-30 | Tertutup setelah butir "Perubahan implementasi" 1–8 selesai dengan test negatif lulus. Sub-butir TD-26 lain (ikatan accessor dan wrapping token, audit persetujuan terpakai, runbook COMMIT tak pasti) tetap terbuka. TD-33 mendapat jalur logout sisi server (`idp_logout_user`). TD-31 terbuka setelah rute US-208 dipasang tanpa klien di `api` |
| ADR-019 | — | Tidak berubah |

## Perubahan implementasi yang dibutuhkan (task berikutnya, semuanya T1, review keamanan dan DBA)

1. **Migrasi (DBA):** status `pending_provisioning`, `idp_subject` nullable dengan CHECK, tabel niat beserta riwayat status (ADR-008), hak role database, dan konfirmasi mekanisme kunci advisory per (realm, email) (butir 5). Pertimbangkan role terpisah untuk worker IdP, sehingga status hasil hanya dapat dicatat worker.
2. **Modul worker IdP:**
   - enum jenis job (butir 3);
   - handler idempoten dengan pemeriksaan prasyarat ke Keycloak;
   - adopsi lewat `rs_intent_id`;
   - pencatatan hasil dan audit dalam satu transaksi dengan `complete`;
   - interval polling dan pengukuran p95 jeda (butir 8).
3. **Konfigurasi dan OpenBao:** `ApiConfig` dan bootstrap tanpa rahasia klien `manage-users`; `WorkerConfig` memuat rahasia per realm dari KV; policy OpenBao per identitas di `infra/openbao/`; arch-check yang menolak klien Admin REST pengguna di luar modul worker.
4. **Keycloak sebagai kode:** atribut `rs_intent_id` di user profile realm `pasien`, `admin`, dan `korporat` (hanya Admin, tanpa mapper token); klien `korporat` baru; `keycloak-check` memverifikasi atribut tidak muncul di token, nilai `operationType`/`resourcePath`/`authClient` per panggilan, dan pencarian `q`.
5. **Ubah alur F1-T65 (US-208) dan bootstrap** ke niat dan job, lalu pasang rute kelola admin di `api` (menutup gerbang TD-26 dan membuka TD-31).
   **Catatan urutan (KEPUTUSAN-590, F1-T67):** rute kelola admin dipasang lebih dulu dengan klien Keycloak dinonaktifkan di `api` (`IdpNotConfigured`, gagal-tertutup) dan hanya memuat daftar dan ganti sub-peran yang tidak menyentuh Keycloak; pembuatan dan penonaktifan akun menyusul setelah alur niat dan job realm `admin` selesai (TD-102). Urutan semula (alur dipindah dulu, rute dipasang sesudahnya) tidak dipakai.
6. **Ubah alur F1-T50/F1-T51 (US-101) dan F1-T101/F1-T105/F1-T107 (korporat)** ke niat dan job. Jalur password menunggu keputusan butir 4.
7. **Pengambil event F1-T34:** ambil admin event klien worker, terapkan peta izin dan pencocokan catatan operasi, lalu peringatan (butir 9).
8. **Rekonsiliasi terjadwal** (`idp_reconcile`): pengguna yatim dan niat tertahan, beserta metrik dan peringatan.
9. (Opsional, butir 10) Evaluasi FGAP v2 untuk klien worker.

## Test negatif wajib

- `api` tidak dapat memperoleh token klien `manage-users`: konfigurasi `api` tanpa rahasia gagal-tertutup, policy OpenBao `api` ditolak membaca path rahasia, dan arch-check gagal bila tipe klien dipakai di modul `api`.
- Job berjenis tidak dikenal, atau muatan berisi field selain ID niat, digagalkan dan memicu peringatan tanpa panggilan Keycloak.
- `idp_send_activation` untuk pengguna aktif berkredensial, atau dengan `rs_intent_id` berbeda, ditolak tanpa email. Susunan aksi atau `redirect_uri` dari muatan diabaikan.
- `idp_delete_orphan` untuk pengguna berkredensial, pengguna tanpa atribut, atau pengguna dengan atribut niat lain ditolak, dan akun korban utuh (KEPUTUSAN-201 butir 2).
- Pendaftaran dengan email terdaftar: respons dan waktu tidak dapat dibedakan (≥ 100 permintaan per kasus, median dan p95, klarifikasi §2.7 butir 4). Tidak ada niat baru, dan akun lama tidak berubah.
- Crash atau batas waktu setelah `POST users` sukses: percobaan ulang mengadopsi pengguna yang sama, tanpa duplikat dan tanpa email ganda.
- Galat permanen: akun dihapus lunak, kompensasi menghapus user Keycloak berdasarkan ID, dan pendaftaran ulang dengan email yang sama berhasil.
- Sewa job hilang di tengah eksekusi: hasil dan audit tidak tercatat dua kali.
- Admin event `reset-password`, `credentials`, atau `role-mappings` dari klien worker, dan admin event tanpa catatan operasi yang cocok, memicu peringatan keamanan.
- Penonaktifan akun: sesi terbuka ditolak seketika walaupun job `idp_disable_user` belum jalan atau Keycloak mati (KU-10).
- Password teks asli tidak muncul di `app.job`, tabel niat, log, atau audit (pemeriksaan pola di test integrasi).

## Butir yang menunggu keputusan user

| No | Pertanyaan | Pilihan | Usulan | Pemilik |
| --- | --- | --- | --- | --- |
| P30-1 | Jalur password pendaftaran mandiri pasien dan HR (butir 4) | R1: password diatur lewat tautan aktivasi, formulir tanpa password. R2: password terenkripsi Transit di tabel berumur pendek | R1. Password tidak pernah melewati `api`, polanya sudah teruji di realm `admin` `[SRC-674]`, dan tidak ada ciphertext password di backup | User (perubahan perilaku US-101 dan US-1901) — **Diputuskan R1** `[USER]` 2026-11-22 (KEPUTUSAN-303) |
| P30-2 | Tampilan bagi HR yang mengundang email yang sudah terdaftar di realm `korporat` (US-1904 AC2) | Tampilan sama dengan undangan baru dan pemberitahuan dikirim ke alamat itu; atau pesan "sudah terdaftar" | Tampilan sama, karena pesan "sudah terdaftar" membuka keberadaan akun HR perusahaan lain `[TIDAK DIKETAHUI]` | User / pemilik PRD — **Diputuskan: tampilan sama + pemberitahuan ke alamat itu** (usulan default; arahan user "jawab sesuai rekomendasimu", KEPUTUSAN-303) |
| P30-3 | Penghapusan pengguna Keycloak berkredensial untuk pendaftaran pasien kedaluwarsa (usulan revisi butir 3) | Setujui dengan pengaman; atau tolak (pengguna berkredensial tidak pernah dihapus, email terblokir sampai dibersihkan manual) | Setujui. Tanpa itu pendaftar yang sudah memakai tautan tetapi tidak pernah masuk memblokir emailnya selamanya | User, sebelum gerbang fase 1 — **Menunggu keputusan** |

## Usulan revisi butir 3: penghapusan pengguna Keycloak berkredensial untuk pendaftaran kedaluwarsa

Status usulan: **Diusulkan** (F1-T50, review putaran 2, KEPUTUSAN-537). BELUM Diterima: butuh persetujuan user dan review keamanan T1 sebelum fase 1 ditutup (gerbang di TD-76). Isi di bawah sudah berjalan di kode (`idp_delete_orphan` tujuan `registration_expiry`), tetapi hanya untuk realm `pasien` dan hanya sesudah usulan ini disetujui boleh dianggap bagian ADR yang berlaku.

**Latar.** Keputusan user `[USER]` 2026-11-28 (opsi A, KEPUTUSAN-524 s.d. KEPUTUSAN-526): pendaftaran pasien yang tidak diaktivasi dalam 7 hari dihapus otomatis. Pendaftar yang sudah memakai tautan aktivasi (password dibuat, jadi pengguna Keycloak berkredensial) tetapi tidak pernah masuk akan memblokir emailnya selamanya bila pengguna Keycloak-nya tidak dihapus. Baris `idp_delete_orphan` pada butir 3 melarang penghapusan pengguna berkredensial.

**Usulan.** Tambah satu baris pada tabel butir 3:

| Jenis | Panggilan Keycloak | Prasyarat yang diperiksa worker | Dampak bila `api` diretas lalu menyisipkan job jenis ini |
| --- | --- | --- | --- |
| `idp_delete_orphan` (kedaluwarsa, realm `pasien` saja) | `DELETE users/{id}` | `rs_intent_id` di Keycloak sama persis dengan niat `create_user` asal yang berhasil (pengguna dicari menurut atribut itu, tidak pernah menurut email atau `idp_subject`); akun aplikasi masih hidup, berstatus `pending_activation`, bukan akun aktif atau nonaktif; pengguna BELUM menyelesaikan login pertama (tidak ada kredensial OTP, TOTP dibuat pada login pertama, US-101 AC5); tidak ada akun hidup lain yang memegang pengguna itu sebagai `idp_subject` | Pengguna berkredensial milik pendaftaran tak teraktivasi dapat dihapus (penolakan layanan bagi pendaftar itu, yang tetap bisa mendaftar ulang). Akun aktif, pengguna tanpa atribut atau beratribut niat lain, dan pengguna yang sudah login tidak tersentuh |

**Pengaman (keputusan teknis, review putaran 2 butir 4):**
1. Dua tahap: penyapu hanya mencatat niat; akun, pasien, dan penerima layanan dihapus lunak di transaksi hasil worker, SESUDAH pengguna Keycloak terhapus. Email tidak pernah bebas selagi pengguna Keycloak masih ada, sehingga pendaftaran ulang tidak dapat membuat akun kedua yang kemudian ikut terhapus oleh niat lama.
2. Sebelum menghapus, worker memeriksa kredensial OTP: bila ada, pengguna dianggap sudah login (event login belum terbaca pembaca), niat ditolak `idp_user_logged_in`, dan akun diaktivasi di transaksi yang sama (E-10). Pemeriksaan memakai keadaan Keycloak (daftar kredensial), bukan database aplikasi.
3. Penyapu berhenti sementara dengan peringatan bila pembaca event Keycloak realm `pasien` belum pernah menyelesaikan putaran atau tertinggal lebih dari `PATIENT_REGISTRATION_EXPIRY_MAX_EVENT_LAG_SECS` (bawaan 900 detik), supaya login yang belum terbaca tidak diperlakukan sebagai "tidak pernah aktivasi".
4. Sasaran dipagari ganda: atribut niat asal dan larangan menghapus pengguna yang dipegang akun hidup lain.
5. Penyapu tidak menumpuk niat: akun dengan niat kedaluwarsa menunggu, atau niat yang ditolak atau gagal kurang dari satu jam, dilewati.

**Asumsi yang dicatat (review keamanan putaran 3, butir 5).**
- Pemeriksaan pemegang `idp_subject` (akun hidup lain) dan `DELETE` pengguna Keycloak TIDAK berada dalam satu transaksi: Keycloak adalah sistem luar. Aman karena akun lama tetap hidup sampai pengguna Keycloak terhapus, sehingga email itu tetap terpakai dan tidak ada akun baru dengan email yang sama yang dapat memegang pengguna yang sama selama jendela itu. Bila kelak akun dihapus lunak lebih dulu (urutan dibalik), asumsi ini gugur dan pemeriksaan harus ditinjau ulang.
- Hasil pemeriksaan `CONFIGURE_RECOVERY_AUTHN_CODES` di `infra/keycloak/realms/pasien.json` (dibaca 2026-11-29, belum dijalankan terhadap Keycloak sungguhan di mesin ini): required action itu `enabled: true`, `defaultAction: false`, prioritas 20 (setelah `CONFIGURE_TOTP`, prioritas 10, yang berkonfigurasi `add-recovery-codes: true`). Required action yang belum diselesaikan tetap melekat pada pengguna Keycloak dan diminta lagi pada login berikutnya; `infra/keycloak/test/keycloak_check.py` (langkah TOTP, baris sekitar 294 s.d. 301) memeriksa bahwa sesudah TOTP pengguna memiliki required action itu dan 12 kode pemulihan terbit. Akibat untuk usulan ini: pengguna yang sudah membuat OTP tetapi belum menyelesaikan kode pemulihan dianggap "sudah login" (tidak dihapus, akun diaktivasi); kode pemulihan tetap diwajibkan Keycloak pada login berikutnya karena required action-nya masih melekat. Tidak ada celah MFA dari aktivasi dini ini, dengan syarat konfigurasi realm di atas tidak berubah.

**Risiko sisa yang diterima dalam usulan.** Jendela sempit antara pemeriksaan OTP dan `DELETE`: pendaftar yang menyelesaikan login pertama tepat di jendela itu kehilangan akunnya dan mendaftar ulang. TOTP wajib saat login pertama menjadikan "kredensial OTP ada" penanda login yang dapat diandalkan; bila kelak TOTP tidak lagi wajib saat login pertama, pemeriksaan ini harus diganti dengan pembacaan event login langsung.

**Keputusan yang diminta dari user.** Setujui atau tolak penghapusan pengguna Keycloak berkredensial pada pendaftaran pasien kedaluwarsa dengan pengaman di atas. Bila ditolak, kode kembali ke "pengguna berkredensial tidak pernah dihapus" dan emailnya terblokir sampai dibersihkan manual (TD-76).

## Amandemen 2026-12-05 (A32-T14 bagian B0): jenis job `idp_reset_wa_factor` dan `idp_send_wa_reenroll`

**Status dan dasar.**
- Dua jenis job ini sudah disetujui sebagai tabel "Amandemen ADR-030 (analisis ancaman)" di ADR-032 butir 7.3, bersama bagian pemulihan akses HR `[USER]` Telegram 2026-12-04 (KEPUTUSAN-920) `[DOK: adr/ADR-032-mfa-otp-whatsapp-korporat.md]`. Butir 3 ADR ini mensyaratkan revisi ADR dan review keamanan T1 untuk setiap jenis job baru. Bagian ini adalah revisi itu.
- Teks butir 1 sampai 11 di atas **tidak diubah**. Bagian ini menambah dua baris pada daftar jenis butir 3, pengecualian sempit atas daftar larangannya, metode klien baru, dan peta izin admin event butir 9 (a).
- Perincian teknis (badan PUT daftar izin, prasyarat riwayat niat, pencabutan per sesi, peta izin) berasal dari rancangan A32-T14 Revisi 1 dan review keamanan T1 atas rancangan itu (putusan LAYAK DENGAN PERUBAHAN, temuan S-1 sampai S-13) `[DOK: cadangan/review/a32t14-rancangan.md]` `[DOK: cadangan/review/a32t14-rancangan-review-keamanan.md]`. Perincian ini keputusan teknis, bukan keputusan bisnis baru, dan menjalani review keamanan serta fact-check bagian B0.
- Prasyarat `enabled` tetap sama dengan tabel yang disetujui. Pelonggaran untuk buka kunci permanen **tidak** termasuk amandemen ini. Pelonggaran itu hanya mungkin lewat jawaban user atas UQ-3 (ditanyakan sesudah pengukuran B7b) dan akan menjadi revisi tersendiri (review S-3, S-7, S-10).

**Tambahan daftar jenis job butir 3.**

| Jenis | Panggilan Keycloak (urutan, tanpa transaksi DB terbuka selama HTTP) | Prasyarat yang diperiksa worker | Dampak bila `api` diretas lalu menyisipkan job jenis ini |
| --- | --- | --- | --- |
| `idp_reset_wa_factor` (operasi `reset_wa_factor`, tujuan `hr_access_recovery`, realm `korporat` saja) | 1. `GET users/{id}` (representasi awal, disimpan di memori untuk perbandingan) dan `GET users/{id}/credentials` (jenis dan ID saja). 2. `PUT users/{id}` dengan badan daftar izin: hanya peta `attributes` (semua atribut terkelola yang terlihat admin di langkah 1, dikurangi `rs_wa_phone` dan `rs_wa_phone_pending`, ditambah `rs_wa_reset_pending` = ID niat) dan `requiredActions: []`. Field puncak `enabled`, `email`, `emailVerified`, `username`, `firstName`, `lastName`, `credentials`, dan `id` tidak pernah dikirim (review S-2). 3. `GET users/{id}/sessions`, lalu pencatatan `session_revocation` per ID sesi dengan alasan `factor_reset` sebelum logout (KEPUTUSAN-1023). 4. `DELETE users/{id}/credentials/{credentialId}` hanya untuk kredensial bertipe kode pemulihan. 5. `POST users/{id}/logout`, dengan percobaan ulang cepat di dalam job. 6. Verifikasi: `GET users/{id}` dibandingkan penuh dengan langkah 1 (hanya tiga atribut di atas dan `requiredActions` yang boleh berbeda), dan `GET users/{id}/sessions` harus kosong | **Riwayat:** riwayat status append-only niat belum memuat status terminal, dan umur eksekusi ≤ 48 jam sejak `corporate_access_recovery_execution.created_at` (jam server) (KEPUTUSAN-1024). **Database:** niat terikat ke tepat satu permintaan pemulihan lewat tabel tautan eksekusi (KEPUTUSAN-985); permintaan berstatus `executed`; persetujuan dibuat ≥ masa tunggu yang lalu menurut jam server; penyetuju, pemverifikasi, dan pemohon berbeda berpasangan (review S-12); akun HR, keanggotaan yang tercatat, dan perusahaan masih aktif; email pemilik "dibuat" dan "disetujui" tercatat terkirim (KEPUTUSAN-1025). **Identitas:** atribut `rs_intent_id` pengguna Keycloak sama persis dengan ID niat `create_user` akun itu yang berhasil. Akun tanpa `rs_intent_id` tidak dapat dipulihkan worker (gagal-tertutup). **Keycloak:** pengguna ada di realm `korporat` dan `enabled == true`; `rs_wa_reset_pending` kosong, sama dengan niat ini (pengulangan), atau berisi niat lama yang sudah final (selain itu ditolak); batas harian lapis IdP 5 per 24 jam (jam server), terlampaui = ditunda. Prasyarat gagal = niat `rejected`, security log, nol panggilan tulis | Sama dengan tabel ADR-032 butir 7.3: faktor kedua beberapa akun terhapus (penolakan layanan dan penurunan sementara ke satu faktor). Pengambilalihan tetap menuntut mailbox pemilik dan password saat ini. Pemutaran ulang niat yang sudah berhasil ditolak trigger DB dan pemeriksaan riwayat (review S-1). Badan PUT tanpa `enabled` tidak menghapus catatan brute force dan tidak mengaktifkan kembali pengguna yang baru dinonaktifkan (review S-2). "Catatan jujur" ADR-032 tetap berlaku: rantai persetujuan palsu yang lengkap oleh `rs_app` masih mungkin sesudah 24 jam |
| `idp_send_wa_reenroll` (operasi `send_wa_reenroll`, tujuan `hr_access_recovery`, realm `korporat` saja) | `PUT users/{id}/execute-actions-email` dengan aksi tetap di kode `["rs-wa-enroll"]` dan `lifespan` 86400 detik, tanpa `UPDATE_PASSWORD`, tanpa `redirect_uri` atau `client_id` dari muatan job maupun baris niat `[SRC-672]` | Niat ini wajib punya niat asal (`origin_intent_id`, CHECK DB) berupa niat `reset_wa_factor` akun yang sama yang berstatus `succeeded` (KEPUTUSAN-990); riwayat kedua niat lulus pemeriksaan status terminal (KEPUTUSAN-1024); `rs_wa_reset_pending` di Keycloak sama persis dengan ID niat asal; pengguna `enabled`; `rs_wa_phone` tidak ada. Alamat email tidak pernah diambil dari muatan: Keycloak mengirim ke alamat akun | Email aksi terkirim ke alamat pemilik yang sah. Tautan menuntut password saat ini sebelum nomor baru diikat (ADR-032 butir 7.3 langkah 2). Tidak ada pengambilalihan |

Catatan B5a (KEPUTUSAN-1050): job `idp_reset_wa_factor` yang menunjuk niat beroperasi lain (mis. `disable_user`) ditolak pemeriksaan umum `job_kind_mismatch`: job `failed`, niat itu tidak disentuh (tidak menjadi `rejected`), tanpa panggilan Keycloak. Ini menggantikan bunyi "niat `rejected`" di KEPUTUSAN-1034.

**Larangan butir 3 sesudah amandemen.**
- Tetap dilarang untuk semua jenis job: `reset-password`; mengubah email atau username; pemetaan peran, keanggotaan grup, dan impersonasi; resource selain `users`, kecuali pembacaan `GET attack-detection/brute-force/users/{id}` di bawah.
- "Menghapus kredensial" hanya diizinkan untuk `idp_reset_wa_factor`, dan hanya kredensial bertipe kode pemulihan. Nama tipe kredensial itu di Keycloak 26.8.2 `[TIDAK DIKETAHUI]`, dibaca dari Keycloak saat build (rancangan A32-T14 §2.5 langkah 6).
- "Mengubah atribut pengguna yang sudah ada" hanya diizinkan untuk `idp_reset_wa_factor`, terbatas pada `rs_wa_phone` dan `rs_wa_phone_pending` (dihapus), `rs_wa_reset_pending` (ditulis), dan pengosongan `requiredActions`.
- Kedua jenis job tidak pernah mengirim `enabled`.

**Metode klien Admin REST baru** (worker, modul identitas; arch-check butir 1 tetap berlaku).
- Membaca representasi pengguna lengkap untuk perbandingan. Isinya tidak diuraikan ke tipe Rust selain fakta keberadaan; nomor dan email tidak pernah masuk `Debug` atau log.
- `PUT users/{id}` dengan badan daftar izin di atas. Bentuk badan dibekukan di berkas kontrak bersama Rust dan `keycloak-check`; test menolak badan yang memuat kunci di luar daftar.
- `GET users/{id}/credentials` dan `DELETE users/{id}/credentials/{credentialId}`.
- `GET users/{id}/sessions`.
- `GET attack-detection/brute-force/users/{id}` (status brute force, `requireView(user)`) `[SRC-1724]`. Dipakai pengukuran B7b. Apakah token `manage-users` worker lolos pemeriksaan itu `[TIDAK DIKETAHUI]`, diuji B7b.
- `PUT users/{id}` dengan badan terpisah `{"enabled": true}` **tidak berlaku** sampai user menjawab UQ-3. Bila jawaban user menuntut cabang buka kunci permanen, cabang itu hanya berjalan bila keempat syarat review S-3 terpenuhi: `enabled == false`; status brute force `disabled == true` dan `failedLoginNotBefore` bernilai `Long.MAX_VALUE`; tidak ada niat `idp_disable_user` berhasil untuk akun itu; akun aplikasi aktif. Amandemen ini lalu direvisi lagi, karena prasyarat `enabled` yang disetujui berubah.

**Perilaku Keycloak 26.8.2 yang menjadi dasar** (kode sumber resmi, dibaca ulang developer saat build).
- `PUT users/{id}` tanpa peta `attributes` menggabungkan atribut lama (`putIfAbsent`). Dengan peta, `profile.update(rep.getAttributes() != null)` menghapus atribut yang tidak dikirim `[SRC-1721]`. Atribut read-only dilewati saat penghapusan, dan `email`/`username` tidak dihapus `[SRC-1722]`. Atribut tak terkelola read-only bila penyuntingannya tidak diizinkan `[SRC-1726]`.
- `requiredActions` yang dikirim (tidak null) menghapus aksi tingkat pengguna yang tidak ada di daftar. `enabled: true` memanggil `removeUserLoginFailure`, dan pengguna yang terkunci permanen ikut dibersihkan (`cleanUpPermanentLockout`). Karena itu `enabled` tidak dikirim `[SRC-1721]`.
- `POST users/{id}/logout` memanggil `setNotBeforeForUser`, lalu `backchannelLogout` atas sesi online pengguna. `DELETE credentials/{credentialId}` menuntut `requireManage`, ditambah `requireResetPassword` hanya untuk tipe password atau tanpa tipe `[SRC-1721]` `[SRC-842]`.

**Peta izin admin event per jenis job (butir 9 (a))** `[KEPUTUSAN-1028]`.

| Jenis job | Panggilan tulis yang diizinkan (metode dan path relatif realm) |
| --- | --- |
| `idp_create_user` | `POST users` |
| `idp_send_activation` | `PUT users/{id}/execute-actions-email` |
| `idp_disable_user` | `PUT users/{id}`, `POST users/{id}/logout` |
| `idp_logout_user` | `POST users/{id}/logout` |
| `idp_delete_orphan` | `DELETE users/{id}` |
| `idp_reconcile` | Tidak ada (hanya baca) |
| `idp_reset_wa_factor` | `PUT users/{id}`, `DELETE users/{id}/credentials/{credentialId}`, `POST users/{id}/logout` |
| `idp_send_wa_reenroll` | `PUT users/{id}/execute-actions-email` |

- Resource `credentials` hanya diizinkan untuk `idp_reset_wa_factor`. Admin event klien worker atas `credentials` tanpa catatan operasi reset yang cocok tetap memicu peringatan (butir 9 (a) dan (b)).
- Peta (a) saja tidak membedakan `PUT users/{id}` milik `idp_disable_user` dari milik `idp_reset_wa_factor`. Pembedanya pencocokan catatan operasi worker (butir 9 (b)).
- Nilai `operationType`, `resourcePath`, dan `authClient` untuk setiap baris tetap diamati lewat `scripts/keycloak-check.sh`, tidak diasumsikan (paragraf terakhir butir 9). Apakah panggilan baca (`GET`) juga menghasilkan admin event `[TIDAK DIKETAHUI]`, diamati di B7a.
- Pemantauan butir 9 (b) belum ada di kode, padahal cakupan worker bertambah. Ini dicatat sebagai TD-260, blokir sebelum production (review S-9).

**Test negatif tambahan** (dikerjakan di bagian pelaksana A32-T14, rancangan A32-T14 §9):
- Pemutaran ulang: event status niat yang keluar dari `succeeded`, `rejected`, atau `failed` ditolak DB, begitu juga event yang melompati versi atau memalsukan `from_status` (KEPUTUSAN-1031) dan proyeksi status yang dimundurkan (KEPUTUSAN-1032). Niat `succeeded` yang diproyeksikan ulang lalu diberi job baru ditolak `intent_replayed` tanpa panggilan Keycloak.
- Niat tanpa tautan eksekusi, dua niat untuk satu permintaan, niat milik akun lain, dan `send_wa_reenroll` tanpa niat asal ditolak (DB dan worker).
- Badan PUT yang memuat `enabled`, `email`, `username`, atau `firstName` menggagalkan test kontrak. Pengguna terkunci sementara yang direset tidak kehilangan penghitung brute force.
- Reenroll tanpa reset, dengan `rs_wa_reset_pending` milik niat lain, atau saat `rs_wa_phone` ada: `rejected`, tanpa email aksi.

## Amandemen 2026-12-07 (US-105 AC4, F1-T57): jenis job `idp_update_email`

**Status: Diusulkan, menunggu review keamanan T1** (dan review DBA untuk migrasinya). Bagian ini belum Diterima. Kodenya dibangun di F1-T57, tetapi job ini baru boleh dianggap bagian ADR yang berlaku sesudah review itu lulus.

**Dasar.**
- User memilih opsi A untuk ubah email pasien, termasuk tiga sub-butirnya `[USER]` Telegram 2026-12-07 10:09 UTC (KEPUTUSAN-1530):
  - pasien mengetik email baru di aplikasi sesudah masuk ulang;
  - tautan sekali pakai ke email baru memakai App Links/Universal Links (pola KEPUTUSAN-267);
  - token hanya dapat ditukar pemilik akun yang sedang masuk di aplikasi pasien;
  - sesudah itu job worker mengganti email dan username, mengakhiri sesi lain, dan email lama diberi tahu.
  - Sub-butir: (1) tautan yang dibuka di desktop hanya menampilkan "buka di ponsel"; (2) email baru yang keburu dipakai akun lain di antara pengajuan dan penukaran diperlakukan seperti AC4c (email tidak berubah, pasien diminta mengajukan ulang); (3) masuk ulang `max_age=0` di realm `pasien` meminta kode WhatsApp (KEPUTUSAN-1349), dan biayanya diterima.
- Butir 3 ADR ini melarang klien worker mengubah email atau username. Butir itu menyebut ubah email (US-105 AC4) sebagai fitur yang wajib merevisi ADR dengan analisis ancaman tersendiri. Bagian ini adalah revisi itu.
- AC yang diimplementasikan: PRD US-105 AC4 dan AC4a–AC4e; KEPUTUSAN-187 (24 jam, sekali pakai, permintaan baru membatalkan tautan lama), KEPUTUSAN-192 (batas laju), KEPUTUSAN-195 (masuk ulang 5 menit), KEPUTUSAN-198 butir 3 (sesi lain diakhiri), KEPUTUSAN-200 (email lama tetap berlaku sampai tautan dibuka, lalu diberi tahu), UP-73 butir 7 `[USER] C2-B4`.
- Teks butir 1 sampai 11 dan amandemen 2026-12-05 **tidak diubah**.

**Ancaman utama.**
- Email adalah identitas masuk: di realm `pasien` username sama dengan email (`registrationEmailAsUsername: true`).
- Email juga kanal pemulihan: atur ulang password dan pemulihan nomor WhatsApp lewat tautan email (`rs-wa-enroll` mode pemulihan, TD-453).
- Siapa pun yang dapat mengganti email akun ke alamat miliknya dapat mengambil alih akun lewat "Lupa password" ditambah pemulihan nomor.
- Butir 3 mengasumsikan `api` dapat diretas dan menulis semua tabel `rs_app` (api dan worker berbagi role, KEPUTUSAN-305). Jadi worker tidak boleh mengganti email hanya karena database aplikasi berkata begitu.

**Bukti yang diperiksa worker: alternatif yang ditimbang.**

| Alternatif | Yang dibuktikan | Dapat dipalsukan `api` yang diretas? | Putusan |
| --- | --- | --- | --- |
| A1. Hanya database (permintaan, token, konfirmasi) | Ada baris yang ditulis `api` | Ya, seluruhnya | Ditolak sebagai satu-satunya bukti |
| A2. Penanda di atribut Keycloak khusus Admin (mis. `rs_email_change_pending` berisi ID permintaan dan hash email baru), ditulis worker saat pengajuan | Pengajuan sudah melewati worker | Ya: penanda ditulis worker atas job yang juga dapat disisipkan `api`. Menambah satu PUT atribut, satu atribut user profile, dan satu job, tanpa membuktikan kehendak pemilik | Ditolak. Pengikatan email baru sudah dijamin baris permintaan yang tidak dapat di-UPDATE: `rs_app` tidak diberi hak UPDATE atas tabel itu (tidak ada trigger penolak) |
| A3. Token akses pengguna disalin ke muatan job, lalu tanda tangannya diperiksa worker | Pemilik memegang token segar | Hanya oleh penyerang yang hidup di `api` saat pemilik memakai tokennya | Ditolak: menulis token ke database melanggar ADR-005 dan TD-14, dan muatan job hanya boleh ID niat (butir 2) |
| A4. **Event `LOGIN` Keycloak milik pengguna itu dari klien `rs-pasien-mobile` dalam jendela autentikasi ulang di sekitar waktu server pengajuan**, dibaca langsung dari Keycloak dengan klien `rs-backend-event-reader` (`view-events`) yang sudah ada di proses `worker` | Ada event `LOGIN` apa pun milik pengguna itu dari klien tersebut beberapa menit sebelum pengajuan. Yang diharapkan adalah autentikasi ulang `max_age=0` (password dan kode WhatsApp, KEPUTUSAN-1349), tetapi event itu sendiri tidak membedakannya dari login lain klien itu (lihat "Risiko sisa" 2 dan 3) | Tidak: event Keycloak tidak ditulis `rs_app`, `api` tidak memegang klien Admin REST mana pun (butir 1), dan waktu pengajuan diisi trigger jam server, bukan masukan | **Dipilih** |
| A5. Pemberitahuan ke email lama | Pemilik lama diberi tahu (detektif, bukan pencegah) | Sebagian: job pemberitahuan ada di `app.job`, sehingga `rs_app` yang diretas dapat menghapusnya | Dipakai sebagai kontrol detektif (AC4d), bukan bukti |

Komponen yang dipakai sudah ada: klien pembaca event Keycloak (F1-T34), klien worker `manage-users` (butir 1), antrean job, dan pekerja email aplikasi (ADR-026 butir 7). Tidak ada komponen, atribut Keycloak, atau rahasia baru.

**Tambahan daftar jenis job butir 3.**

| Jenis | Panggilan Keycloak (urut, tanpa transaksi DB terbuka selama HTTP) | Prasyarat yang diperiksa worker | Dampak bila `api` diretas lalu menyisipkan job jenis ini |
| --- | --- | --- | --- |
| `idp_update_email` (operasi `update_email`, tujuan `email_change`, realm `pasien` saja) | 1. Klien pembaca event: `GET /admin/realms/pasien/events?type=LOGIN&user={id}&client=rs-pasien-mobile&dateFrom=..&dateTo=..` (parameter `type`, `client`, `user`, `dateFrom`, `dateTo` dan `requireViewEvents` di `RealmAdminResource.getEvents` `[SRC-1940]`; milidetik inklusif `[SRC-620]`). 2. `GET users/{id}` (representasi utuh di memori). 3. Bila email di Keycloak belum sama dengan email baru: `GET users?email=<baru>&exact=true` (pengguna lain pemegang alamat itu), lalu `PUT users/{id}` dengan badan tepat `{"email": <baru>, "emailVerified": true}`: tanpa peta `attributes` (atribut lama digabung `[SRC-1721]`), tanpa `enabled`, `username`, `requiredActions`, atau `credentials`. Username ikut berganti karena `DefaultAttributes.normalizeAttributes` mengisi username dari email bila `isRegistrationEmailAsUsername()` `[SRC-1941]`. 4. `GET users/{id}` verifikasi. Email sudah alamat baru = hasil "email berganti" (lihat "Hasil sesudah PUT"); `emailVerified`, username, `enabled`, atau atribut di luar rencana hanya menambah security log `idp_email_change_lost_update`. Sesi lain TIDAK diakhiri di job ini (review keamanan BLOKIR-1 b) | **Database (tidak cukup sendiri, A1):** niat terikat ke tepat satu konfirmasi (`email_change_confirmation.intent_id` UNIQUE); permintaan milik akun niat, `delivery = link`, dan masih permintaan terakhir akun itu; konfirmasi dibuat sebelum permintaan kedaluwarsa (24 jam, jam server), dan umur konfirmasi ≤ 48 jam; akun aktif, realm `pasien`, belum terhapus. **Identitas:** atribut `rs_intent_id` pengguna Keycloak sama persis dengan satu-satunya niat `create_user` akun itu yang berhasil (pengikatan KEPUTUSAN-986, sama dengan reset). **Keycloak (A4):** ada event `LOGIN` pengguna itu dari klien `rs-pasien-mobile` dengan `time` di [waktu permintaan − 360 detik, waktu permintaan + 60 detik] (jendela KEPUTUSAN-195 ditambah toleransi jam yang sama dengan pemeriksaan `auth_time`); pengguna `enabled`; alamat baru tidak dipegang pengguna lain. Prasyarat gagal = niat `rejected`, security log, nol panggilan tulis. Alamat dipegang akun hidup lain di database atau pengguna Keycloak lain, atau PUT 409 = niat `rejected` `idp_email_taken` (sub-butir 2); klien melihatnya di `GET /patient/v1/email-change-requests/latest` sebagai `failed` | Email akun pasien hanya dapat diganti untuk pasien yang punya event `LOGIN` dari aplikasi pasien saat penyerang hidup di `api`, dan hanya dalam 6 menit sesudah event itu. Pasien lain tidak tersentuh. Email lama menerima pemberitahuan sebelum dan sesudah perubahan, kecuali penyerang juga menghapus job pemberitahuannya (A5). Lihat "Risiko sisa" |
| `idp_end_other_sessions` (operasi `end_other_sessions`, tujuan `email_change`, realm `pasien` saja; niat asal wajib = niat `update_email` yang `succeeded`; dicatat di transaksi hasil "email berganti") | 1. `GET users/{id}/sessions`. 2. Catat `session_revocation` alasan `email_changed` untuk **semua** sesi selain sesi yang menukar token (API menolak sesi itu sejak saat ini). 3. `DELETE /admin/realms/pasien/sessions/{session}` per sesi itu, paling banyak 10 per percobaan (anggaran 12 panggilan per job); sisanya pada percobaan berikutnya. 4. Percobaan terakhir yang masih menyisakan sesi (melebihi anggaran, atau `DELETE` gagal) mencatat pencabutan sesi penukar token juga, lalu `POST users/{id}/logout` mengakhiri **semua** sesi pengguna, termasuk sesi penukar token (review keamanan catatan 1; paling banyak 1 + 10 + 1 panggilan) (`auth.users().requireManage()`, `backchannelLogout` `[SRC-1940]`; metode itu tidak memeriksa pemilik sesi, sehingga worker hanya menghapus ID sesi dari `GET users/{id}/sessions` pengguna itu). Klien `rs-pasien-mobile` tidak memakai sesi offline (`offline_access` tidak ada di cakupannya), jadi daftar itu mencakup semua sesinya | Niat asal `update_email` `succeeded` milik akun yang sama; konfirmasinya ada (ID sesi yang dipertahankan dibaca dari sana). Daftar sesi 404 = `rejected` `idp_user_missing`; percobaan habis = `failed`. Kegagalannya tidak menyentuh hasil ubah email maupun pemberitahuan email lama | Hanya sesi pengguna yang emailnya baru saja berganti yang diakhiri, kecuali sesi penukar token (cadangan logout percobaan terakhir: semua sesinya, termasuk sesi penukar token). Tidak ada efek ke pasien lain. Risiko sisa: bila cadangan logout pun gagal di percobaan terakhir, niat `failed` dan sesi Keycloak dapat bertahan sampai kedaluwarsa; API tetap menolaknya karena pencabutan dicatat lebih dulu (lihat "Risiko sisa" 6) |

**Larangan butir 3 sesudah amandemen.**
- "Mengubah email atau username" hanya diizinkan untuk `idp_update_email`, hanya di realm `pasien`, dan hanya lewat badan PUT dua kunci di atas. Badan dibekukan di kode (`check_email_body`), dan test menolak badan yang memuat kunci lain.
- `DELETE sessions/{session}` hanya diizinkan untuk `idp_end_other_sessions`; jenis job itu juga boleh `POST users/{id}/logout` sebagai cadangan percobaan terakhir.
- `idp_update_email` tidak pernah mengirim `enabled`, `attributes`, `requiredActions`, atau `credentials`, dan tidak menghapus kredensial.

**Metode klien baru.**
- Klien worker (`IdpAdminCalls`): `find_by_email_exact` (`GET users?email=..&exact=true&briefRepresentation=true`, hanya `id` yang diuraikan), `put_email` (badan dua kunci dengan penjaga terakhir sebelum kirim), dan `delete_session`.
- Klien pembaca event (`KeycloakClient`): `fetch_user_logins`. Hanya `time`, `type`, `userId`, dan `clientId` yang diuraikan; IP dan ID sesi tidak dibaca.

**Token dan penukaran** (bukan panggilan Keycloak, tetapi bagian dari analisis).
- Token 32 byte dari CSPRNG, base64url (43 karakter), dibuat pekerja email saat tautan dikirim.
  - Database hanya menyimpan SHA-256-nya (`email_change_token`).
  - Token hanya ada di fragmen URL (`…#t=<token>`), sehingga tidak masuk log server web. Token tidak pernah masuk log, audit, atau muatan job.
- Masa berlaku 24 jam dihitung dari waktu server permintaan.
  - Sekali pakai lewat `UNIQUE (request_id)` di `email_change_confirmation`.
  - Permintaan baru membuat semua token permintaan lama tidak berlaku, karena penukaran dan worker sama-sama mensyaratkan permintaan terakhir akun.
- Penukaran mensyaratkan sesi pasien yang sah **untuk akun yang sama** dengan pemilik permintaan.
  - Token akun lain, bekas, kedaluwarsa, digantikan, atau berbentuk salah dijawab satu kode seragam `3130`, dan penolakannya tercatat E-04 hasil gagal.
  - Orang yang menerima tautan karena salah ketik tidak dapat memakainya.
- Batas laju:
  - per alamat IP 30 per 60 menit untuk pengajuan dan penukaran (`1006`, KEPUTUSAN-192);
  - email tautan 1 per 60 detik dan 5 per 60 menit per akun pemohon (diam);
  - email "alamat ini sudah terdaftar" berbagi kuota per alamat tujuan dengan email "Anda sudah punya akun" (KEPUTUSAN-192; kunci = ID akun pemegang alamat).
- Pengajuan mensyaratkan `auth_time` ≤ 5 menit (`401` `2008`, pola KEPUTUSAN-910).
- Tautan = `EMAIL_CHANGE_LINK_URL` (konfigurasi worker, `https://` wajib di luar `local`) + `#t=<token>`. Tanpa konfigurasi itu job tautan tidak diambil (gagal-tertutup). Berkas App Links/Universal Links dan halaman "buka di ponsel" di domain itu belum ada karena nama paket, sidik jari sertifikat, dan Team ID aplikasi `[TIDAK DIKETAHUI]` (TD).
- Kedaluwarsa dihitung terhadap jam server aplikasi (`Clock`) dari `created_at` pengajuan yang diisi trigger jam server database.

**Hasil sesudah PUT (review keamanan US-105 BLOKIR-1).** Begitu Keycloak berganti, email lama selalu diberi tahu dan salinan email akun mengikuti Keycloak, atau niat ditandai jelas untuk rekonsiliasi.
- a. GET verifikasi menunjukkan alamat baru = transaksi hasil tunggal: kunci baris akun (`FOR UPDATE`), periksa ulang "pengajuan terakhir", ganti `account.email`, simpan alamat lama (`email_change_notice`) dan job pemberitahuannya, catat niat lanjutan `idp_end_other_sessions`, E-04 `email_changed`, dan tandai job selesai.
- b. Mengakhiri sesi lain dipindah ke niat lanjutan, sehingga kegagalannya (404, anggaran, percobaan habis) tidak pernah membatalkan pemberitahuan.
- c. Setiap hasil akhir gagal (`rejected`, `failed`, atau percobaan habis) didahului `GET users/{id}`. Bila email Keycloak sudah alamat baru, hasilnya "email berganti" (security log `idp_email_change_applied_on_failure_path`), bukan gagal. GET itu gagal = job ditunda satu jam tanpa menghabiskan percobaan (`idp_email_change_settle_deferred`).
- d. Di transaksi hasil:
  - pengajuan sudah digantikan pengajuan lain (niat bertumpuk) = `failed` `email_change_lost_update`;
  - salinan email tidak dapat diganti karena alamat sudah tercatat pada akun pasien hidup lain atau akun tidak hidup. `app.account` tidak punya indeks unik email (keunikan di Keycloak per realm, KEPUTUSAN-46; `ix_account_idp_realm_lower_email` hanya indeks biasa), jadi akun lain diperiksa eksplisit; `23505` tetap ditangkap lewat savepoint sebagai lapis bertahan. Hasilnya = `failed` `email_change_account_conflict`.
  Keduanya tetap memberi tahu email lama, security log `idp_email_change_needs_reconciliation`, tanpa percobaan ulang tanpa akhir.
- e. GET verifikasi menunjukkan email Keycloak berubah ke alamat di luar rencana = `failed` `email_change_lost_update`, email lama tetap diberi tahu. Email Keycloak tidak berubah sama sekali = `failed` tanpa pemberitahuan.

**Pemberitahuan dan audit.**
- Sebelum perubahan (US-105 AC4f, keputusan pemilik 2026-12-07 15:49 UTC "A", merevisi KEPUTUSAN-200): saat token ditukar, di transaksi yang sama dengan konfirmasi, dijadwalkan job `identity_email_change_pending_notice` (muatan: ID konfirmasi saja).
  - Penerimanya email akun saat dikirim, dibaca dari baris akun. Isinya "email akun akan diganti ke b***@domain" (alamat baru tersamar) dan kontak Layanan Pelanggan, tanpa tautan atau token.
  - Bila worker lebih dulu mengganti email akun, job ini selesai tanpa email (pemberitahuan sesudah perubahan yang menjangkau email lama).
- Sesudah perubahan (AC4d): email lama menerima pemberitahuan "email akun diganti" beserta kontak Layanan Pelanggan.
  - Alamatnya = salinan `app.account.email` yang dibaca di bawah kunci baris di transaksi hasil (bukan representasi Keycloak).
  - Alamat lama disimpan di `email_change_notice` di transaksi hasil, lalu dikirim pekerja email (at-least-once).
- Retensi (review DBA B1): penyapu worker IdP menghapus pengajuan beserta token, konfirmasi, dan pemberitahuannya sesudah 96 jam (24 jam tautan + 48 jam umur konfirmasi + margin 24 jam), 500 per putaran, kecuali yang niatnya masih `pending`; baris pemberitahuan dihapus begitu jobnya selesai. Pengajuan `address_taken` tidak menyimpan alamat (CHECK `ck_email_change_request_delivery_new_email`).
- Audit:
  - E-04 `email_change_requested` untuk pengajuan, sama untuk alamat bebas dan alamat terpakai;
  - E-04 `email_change_confirmed`, atau hasil gagal `email_change_confirm_refused`, untuk penukaran;
  - E-04 `email_changed` dari worker (field `account_email`, nama saja; nama `email` tidak dipakai karena kebijakan objek akun worker melarang nama itu, test `idp_account_policy_records_no_identifier_value`); hasil gagal dan rekonsiliasi E-10 `email_change_refused` dengan kode alasan;
  - E-10 `email_change_sessions_ended` (field `idp_sessions`) atau `email_change_sessions_end_failed` dari niat lanjutan.
  - Tidak ada token, hash token, alamat email, kode, atau password di audit, log, atau muatan job.

**Kanal pemulihan WhatsApp (TD-453; US-105 AC4g, keputusan pemilik 2026-12-07 15:49 UTC "A").** Sesudah email berganti, atur ulang password dan pemulihan nomor lewat tautan email pergi ke alamat baru. Karena itu pemulihan nomor WhatsApp lewat tautan email ditolak selama **72 jam** sejak perubahan diterapkan, dan pasien diarahkan ke Layanan Pelanggan.
- Waktu penerapan = `created_at` riwayat status niat `update_email` (`succeeded`, atau `failed` rekonsiliasi sesudah Keycloak mungkin berganti), diisi `DEFAULT now()` dan append-only. Pembandingnya `now()` database, jadi keduanya jam server database.
- Penjaga: `wa_recovery_blocked_by_email_change` (modul identitas). Jalur pasien yang memulai pemulihan nomor (B48-T7, US-207 AC5: petugas memulai reset, lalu tautan `rs-wa-enroll` mode pemulihan) belum dibangun, dan realm `pasien` belum dapat mencapai mode pemulihan (`rs_wa_reset_pending` hanya ditulis job reset yang kini khusus realm `korporat`). B48-T7 wajib memanggil penjaga ini sebelum niat reset dicatat, dengan jawaban seragam yang mengarahkan ke Layanan Pelanggan. Kode respons baru ditetapkan di task itu bila endpoint-nya memerlukannya.

**Risiko sisa (catatan jujur, semangatnya sama dengan ADR-032 butir 7.3).**
1. Penyerang yang hidup di `api` saat seorang pasien punya event `LOGIN` dari klien `rs-pasien-mobile` dapat menyisipkan pengajuan dalam 6 menit sesudahnya. Kontrolnya hanya detektif: pemberitahuan ke email lama, yang juga dapat dihapus penyerang dengan hak `rs_app` atas `app.job`.
2. A4 menerima event `LOGIN` apa pun dari klien `rs-pasien-mobile`. Event itu tidak membedakan autentikasi ulang `max_age=0` dari login biasa di perangkat baru, maupun dari login yang hanya memakai cookie SSO yang masih hidup. Login dengan cookie SSO juga menghasilkan event `LOGIN` tanpa password dan kode WhatsApp. Ini wajib dibuktikan `scripts/keycloak-check.sh` sebelum fitur dinyalakan (TD); bila terbukti, bukti A4 lebih lemah dari "login penuh".
3. Bahwa autentikasi ulang `max_age=0` di dalam sesi yang ada menghasilkan event `LOGIN` di Keycloak 26.8.2 belum diamati di mesin ini `[TIDAK DIKETAHUI]`. Wajib dibuktikan `scripts/keycloak-check.sh` sebelum fitur dinyalakan. Bila tidak menghasilkan event, worker selalu menolak (gagal-tertutup).
4. Masa simpan event Keycloak realm `pasien` 7 hari (`eventsExpiration` 604800). Jendela 24 jam ditambah 48 jam masih di dalamnya. Bila masa simpan diperpendek di bawah 3 hari, A4 gagal-tertutup.
5. Celah tipis antara pemeriksaan "alamat dipegang pengguna lain" dan PUT ditutup Keycloak sendiri: PUT 409 menjadi `rejected`.
6. Sesi lain dapat bertahan di Keycloak bila percobaan `idp_end_other_sessions` habis dan cadangan `POST users/{id}/logout` di percobaan terakhir juga gagal (Keycloak tidak terjangkau). Niat menjadi `failed` (E-10 `email_change_sessions_end_failed`); API tetap menolak sesi itu karena `session_revocation` dicatat sebelum panggilan Keycloak, tetapi token refresh di Keycloak baru berhenti saat sesi kedaluwarsa.

**Peta izin admin event (butir 9 (a)).**

| Jenis job | Panggilan tulis yang diizinkan |
| --- | --- |
| `idp_update_email` | `PUT users/{id}` |
| `idp_end_other_sessions` | `DELETE sessions/{session}`, `POST users/{id}/logout` (cadangan percobaan terakhir) |

`PUT users/{id}` milik `idp_update_email` dibedakan dari milik `idp_disable_user` dan `idp_reset_wa_factor` lewat pencocokan catatan operasi (butir 9 (b), TD-260).

**Test negatif tambahan** (`apps/rs-backend/tests/identity_email_change.rs`): token asing, kedaluwarsa, digantikan, dan dipakai ulang; token ditukar akun lain yang sedang masuk; pengajuan tanpa autentikasi ulang; alamat terpakai saat pengajuan (respons sama, pemberitahuan ke pemegang alamat) dan saat PUT (409); batas laju; worker menolak job tanpa event `LOGIN` di jendela (nol PUT); badan PUT di luar dua kunci; audit dan log tanpa token, hash token, dan alamat. Sesudah review pertama: PUT berhasil lalu gagal sementara sampai percobaan habis (hasil "email berganti", email lama diberi tahu; GET terakhir gagal = ditunda); GET verifikasi tidak cocok (rekonsiliasi, email lama diberi tahu); daftar sesi 404 di niat lanjutan (hasil ubah email dan pemberitahuan tetap); penyapu retensi (niat `pending` tidak disapu); pemberitahuan sebelum perubahan dengan alamat tersamar; masa tenang 72 jam (di dalam ditolak, sesudahnya boleh, akun lain tidak terpengaruh).

## Amandemen 2026-12-13 (US-110 bagian pasien): daftar dan pengakhiran sesi oleh pemilik akun

Status: **Diterima 2026-12-13 (keputusan teknis orkestrator), menunggu review keamanan T1 di gate.** Butir 1–11 dan amandemen sebelumnya tidak diubah. Tidak ada peran Keycloak baru: semua panggilan memakai klien worker `rs-backend-idp-worker` (`manage-users`, yang mencakup `view-users` untuk `GET users/{id}/sessions` `[SRC-841]` `[SRC-842]`). Proses `api` tetap tanpa klien Admin REST pengguna.

**Konteks.** US-110 AC1 meminta daftar sesi aktif milik akun sendiri dari Keycloak (KEPUTUSAN-205), AC2/AC3 mengakhiri satu sesi atau semua sesi lain dengan autentikasi ulang ≤ 5 menit (KEPUTUSAN-195, ASVS 7.5.2), AC5 menolak ID sesi akun lain tanpa membocorkan keberadaannya. Butir 3 ADR ini mencatat "akhiri satu sesi (US-110)" sebagai jenis job yang menuntut revisi. Daftar sinkron dari `api` akan menuntut peran `view-users` di proses `api` (dapat membaca profil semua pasien bila `api` diretas); Account REST API Keycloak (`/realms/pasien/account/sessions/devices`, kode sumber `SessionResource` 26.8.2) menuntut audiens `account` dan peran `manage-account` pada token pasien, sehingga token curian dapat berbuat lebih banyak. Keduanya ditolak.

**Jenis job dan tujuan baru** (realm `pasien` saja; tujuan `user_request`; tanpa niat asal):

| Jenis | Panggilan Keycloak | Prasyarat yang diperiksa worker | Dampak bila `api` diretas lalu menyisipkan job jenis ini |
| --- | --- | --- | --- |
| `idp_list_sessions` (operasi `list_sessions`) | `GET users/{id}/sessions` saja (1 panggilan). Field yang diurai: `id`, `ipAddress`, `start`, `lastAccess` (milidetik epoch), nilai `clients` (`clientId`) `[SRC-275]`; `username` dan `userId` diabaikan | Baris `idp_session_request` milik niat dan akun niat; akun punya `idp_subject` | Potret sesi satu pasien (ID sesi, alamat IP, waktu, klien) tertulis di database aplikasi yang memang dapat dibaca `api`. Tidak ada tulis ke Keycloak |
| `idp_end_session` (operasi `end_session`) | `GET users/{id}/sessions`, lalu `DELETE /admin/realms/pasien/sessions/{session}` hanya bila sesi sasaran ada di daftar itu (`deleteSession` tidak memeriksa pemilik `[SRC-1940]`) | Baris permintaan dengan `target_session_id` milik akun niat; sesi sasaran ada di daftar sesi pengguna akun niat di Keycloak, selain itu niat `rejected` `session_not_listed` dengan nol panggilan tulis | Satu sesi milik pengguna akun niat berakhir (penolakan layanan atas pasien itu). Sesi pasien lain tidak dapat disentuh karena kepemilikan diperiksa di Keycloak |
| `idp_end_other_sessions` bertujuan `user_request` | Sama dengan tujuan `email_change` (amandemen 2026-12-07): `GET users/{id}/sessions`, pencabutan, `DELETE sessions/{session}` paling banyak 10 per percobaan, cadangan `POST users/{id}/logout` di percobaan terakhir | Baris permintaan milik akun niat; sesi yang dipertahankan = `current_session_id` permintaan | Semua sesi pasien itu kecuali satu berakhir (penolakan layanan atas pasien itu) |

**Alur di `api`.**
- Daftar: `POST /patient/v1/session-lists` mencatat niat `list_sessions`, permintaan, dan job dalam satu transaksi (bukan aksi sensitif, tanpa event audit API; hasil worker E-10 `session_list_built`), lalu aplikasi menanyakan `GET /patient/v1/session-lists/{id}` sampai `ready`. Potret tampil 2 menit (`expired` sesudahnya), menjadi bukti kepemilikan 10 menit, lalu entri (alamat IP) dihapus penyapu worker; permintaan final disapu sesudah 24 jam. Daftar milik akun lain = `404` `3001`.
- Akhiri satu sesi: autentikasi ulang ≤ 5 menit (`401` `2008`); sesi harus ada di potret milik akun pemanggil dari 10 menit terakhir, selain itu `404` `3001` tanpa efek (AC5); "Sesi ini" = `422` (pakai keluar, AC4). Satu `in_audited_tx`: `session_revocation` alasan `user_revoke` (alasan tersendiri agar pencabutan oleh admin, `admin_revoke`, tetap terbedakan; review DBA) berumur 90 hari (≥ `ssoSessionMaxLifespan` realm `pasien`, dijaga test `user_revocation_outlives_every_pasien_session` yang juga memastikan realm tidak memberi token offline; supaya sesi tetap ditolak walaupun `DELETE` tertunda dan token penyegar masih mencetak token akses dengan `sid` yang sama), E-03 `session_ended_from_list` (hanya nama field `idp_session`), niat `end_session`, permintaan, dan job. Sesudah commit pencabutan disalin ke Valkey: permintaan berikutnya dengan token sesi itu ditolak `4010001` (rc `2001`) seketika (KEPUTUSAN-193).
- Akhiri semua sesi lain: autentikasi ulang; semua sesi lain di potret 10 menit terakhir yang belum dicabut dicabut seketika (E-03 per sesi; tanpa sesi = satu E-03 hasil gagal `no_listed_session`), lalu niat `end_other_sessions` `user_request` mengakhiri di Keycloak semua sesi selain sesi pemohon, termasuk sesi yang belum ada di potret (dicabut worker dengan alasan dan umur yang sama). Audit sesi di luar potret (keputusan orkestrator AC8): tidak ada E-03 per sesi dari API karena API tidak mengenalnya; cakupannya E-10 worker `other_sessions_ended` (field `idp_sessions`, nama saja) atau `other_sessions_end_failed` pada niat `end_other_sessions` `user_request` tersebut.

**Skema** (migrasi `20261213100000_identity_session_request.sql`): CHECK niat diperluas (operasi `list_sessions`, `end_session`; tujuan `user_request` realm `pasien` saja; `end_other_sessions` wajib niat asal hanya untuk `email_change`); tabel O `idp_session_request` (FK komposit ke niat dan akun, `created_at` jam server lewat trigger) dan `idp_session_list_entry`, keduanya `rs_app` SELECT, INSERT, DELETE tanpa UPDATE (review DBA: `created_at` hanya dipaksa jam server saat INSERT, jadi UPDATE dapat memperpanjang bukti kepemilikan atau menahan alamat IP dari penyapu, dan entri dapat dipindah lewat `request_id`; preseden F1-T57); CHECK `session_revocation.reason_code` menambah `user_revoke`.

**Peta izin admin event (butir 9 (a)).**

| Jenis job | Panggilan tulis yang diizinkan |
| --- | --- |
| `idp_list_sessions` | tidak ada |
| `idp_end_session` | `DELETE sessions/{session}` |
| `idp_end_other_sessions` (`user_request`) | `DELETE sessions/{session}`, `POST users/{id}/logout` (cadangan percobaan terakhir) |

**Risiko sisa.**
1. Cadangan `POST users/{id}/logout` di percobaan terakhir `end_other_sessions` ikut mengakhiri "Sesi ini" di Keycloak (pola amandemen 2026-12-07); pasien harus masuk ulang. Terjadi hanya bila sesi lain lebih dari 10 atau `DELETE` gagal sampai percobaan terakhir.
2. Daftar tidak memuat nama perangkat: representasi sesi Keycloak tidak memuatnya (KEPUTUSAN-205); pencatatannya saat login menunggu keputusan tersendiri.
3. Sesi yang dibuat sesudah potret tidak dapat diakhiri satu per satu sampai daftar diminta ulang (aplikasi meminta daftar baru); "akhiri semua sesi lain" tetap mencakupnya lewat worker.
4. Bagian realm `nakes`, `admin`, `korporat`, dan web RME (US-110 AC6, BFF) belum dicakup amandemen ini.
5. Pemutusan koneksi WebSocket yang sedang terbuka saat sesi diakhiri (US-110 AC2) dan batas laju permintaan daftar sesi belum ada (TD).

**Test negatif** (`apps/rs-backend/tests/identity_session_list.rs`): ID sesi akun lain, ID yang tidak pernah terdaftar, dan ID berbentuk tidak sah (`404` `3001`, tanpa pencabutan dan job); daftar akun lain (`404`); tanpa autentikasi ulang dan autentikasi lebih dari 5 menit (`401` `2008`); "Sesi ini" (`422`); token realm `korporat` (`401`); token sesi yang diakhiri (`401` `2001`, sebelum dan sesudah worker); worker menolak `end_session` untuk sesi yang tidak ada di daftar Keycloak pengguna akun niat (nol `DELETE`); worker menolak niat `user_request` tanpa baris permintaan (`end_session`, `end_other_sessions`, `list_sessions`) dan `end_session` tanpa sasaran (`session_request_missing`, nol panggilan tulis); `rs_app` tidak dapat meng-UPDATE `created_at` permintaan atau `request_id` entri (`42501`, `db/test/tabel-app-a1.sql`); audit tanpa ID sesi, alamat IP, atau token.

## Amandemen 2026-12-14 (US-207 AC1, AC4): pengaktifan kembali akun dan pencabutan sesi saat penonaktifan

Status: **Diusulkan** (developer US-207, 2026-12-14; direvisi sesudah review keamanan T1 pertama BLOKIR-1, BLOKIR-2, catatan 1–4), menunggu keputusan orkestrator dan review ulang keamanan T1. Butir 1–11 dan amandemen sebelumnya tidak diubah. Tidak ada peran Keycloak baru: klien worker `rs-backend-idp-worker` (`manage-users`, mencakup `view-users` untuk `GET users/{id}/sessions` `[SRC-841]` `[SRC-842]`). Proses `api` tetap tanpa klien Admin REST pengguna.

**Konteks.** US-207 AC4 meminta admin mengaktifkan kembali akun nonaktif dengan alasan `[DOK: 03-prd.md]`. Daftar tertutup butir 3 hanya punya `idp_disable_user`; tanpa jenis job pembalik, pengguna Keycloak akun yang diaktifkan kembali tetap `enabled: false` dan pemiliknya tidak dapat masuk. Selain itu status `inactive` menolak semua token akun selama nonaktif (KU-10), tetapi token akses yang masih hidup akan diterima lagi begitu akun aktif kembali.

**Jenis job baru dan perubahan prasyarat** (semua realm akun; tanpa niat asal):

| Jenis | Panggilan Keycloak | Prasyarat yang diperiksa worker | Dampak bila `api` diretas lalu menyisipkan job jenis ini |
| --- | --- | --- | --- |
| `idp_enable_user` (operasi `enable_user`, tujuan `account_reactivation`) | Akun aktif: `GET users/{id}/sessions`, pencabutan setiap sesi di `session_revocation` (alasan `account_deactivated`), `POST users/{id}/logout`, lalu `PUT users/{id}` dengan badan satu kunci `{"enabled": true}`. Bila status akun aplikasi sesudah PUT bukan lagi `active`: pembalik `PUT users/{id}` `{"enabled": false}`, GET sesi + pencabutan, logout. Akun sudah tidak `active` saat job mulai (misalnya percobaan ulang sesudah PUT berhasil): `GET users/{id}`, dan bila pengguna masih `enabled`, pembalik yang sama (gagal-tertutup) | Akun aplikasi `active` dan belum dihapus, punya `idp_subject`; status dibaca ulang sesudah PUT. `api` hanya mencatat niat ini bila niat `disable_user` terbaru akun itu `succeeded` | Pengguna Keycloak yang dinonaktifkan admin aktif lagi. `api` yang diretas sudah dapat menulis `account.status = 'active'` (akses backend pulih lewat resolver akun), jadi kuasa tambahan hanya login Keycloak akun itu, yang tetap menuntut password dan faktor kedua pemiliknya. `enabled: true` juga membersihkan kegagalan login dan kunci permanen brute force pengguna itu (`removeUserLoginFailure`, `cleanUpPermanentLockout` `[SRC-1721]`) |
| `idp_disable_user` (diubah) | `PUT users/{id}` `enabled: false` DULU, lalu `GET users/{id}/sessions`, lalu `POST users/{id}/logout` | Tidak berubah (akun aplikasi `inactive`). Setiap sesi online dicatat di `session_revocation` alasan `account_deactivated` (360 detik, `LOGOUT_REVOCATION_TTL`) sesudah PUT dan SEBELUM logout, pola reset faktor (KEPUTUSAN-1023); PUT lebih dulu supaya tidak ada sesi baru di antara GET dan penonaktifan | Tidak berubah (penolakan layanan); GET hanya baca |

**Alur di `api`** (`apps/rs-backend/src/modules/identity/patient_account.rs`): satu `in_audited_tx` mengunci baris akun, membaca ulang sub-peran pelaku (Super Admin atau Layanan Pelanggan, M-13), mengubah status + alasan, E-10 (`patient_account_deactivated` / `patient_account_reactivated`, alasan hanya nama field), dan niat + job; sesudah commit entri cache akun ditimpa (KU-10 "berikutnya"). Aktifkan kembali ditolak `409` `3005` kecuali niat `disable_user` terbaru akun itu `succeeded` (masih `pending`: coba sesaat lagi; `failed`, `rejected`, atau tidak ada: sesi lama belum pasti dicabut). Jalan keluar untuk penonaktifan yang tidak tuntas adalah "nonaktifkan lagi": niat `disable_user` baru untuk akun yang tetap `inactive`, alasan diganti, E-10 `patient_account_deactivation_retried` (tanpa perubahan status). Hasil cari akun memuat `deactivation_state` (`processing`, `completed`, `incomplete`) sehingga layar hanya menawarkan aksi yang sah. Dialog aktifkan kembali memperingatkan bahwa `enabled: true` juga membuka kunci brute force, jadi identitas pemilik akun diverifikasi lebih dulu (usulan SOP Layanan Pelanggan, laporan US-207).

**Skema** (migrasi `20261215000000_identity_account_reactivation.sql`): CHECK operasi menambah `enable_user`, CHECK tujuan menambah pasangan `enable_user` → `account_reactivation`. CHECK niat asal dan realm tidak berubah; `session_revocation` tidak berubah.

**Peta izin admin event (butir 9 (a)).**

| Jenis job | Panggilan tulis yang diizinkan |
| --- | --- |
| `idp_enable_user` | `POST users/{id}/logout` (paling banyak dua kali: sebelum aktifkan, sesudah pembalik), `PUT users/{id}` (`enabled`, paling banyak dua kali: aktifkan, pembalik). Paling banyak 6 panggilan per job (termasuk dua GET sesi), di bawah `MAX_ADMIN_CALLS_PER_JOB` = 12 |
| `idp_disable_user` | `PUT users/{id}` (`enabled`), `POST users/{id}/logout` (3 panggilan termasuk GET sesi) |

**Risiko sisa.**
1. Niat `disable_user` dan `enable_user` untuk akun yang sama yang berjalan bersamaan: pembalik menutup arah berbahaya (pengguna aktif untuk akun nonaktif) kecuali bila status berubah lagi setelah pembacaan ulang dan sebelum PUT pembalik selesai; arah sebaliknya (pengguna nonaktif untuk akun aktif) menolak login sampai admin menonaktifkan lalu mengaktifkan lagi. Rekonsiliasi terjadwal (langkah 7–8) belum ada.
2. Celah sesi baru di antara GET sesi dan PUT `enabled: false` ditutup dengan urutan PUT lebih dulu (review keamanan catatan 1). Pencabutan `account_deactivated` berlaku 360 detik; token akses realm `pasien` berumur 300 detik (`accessTokenLifespan`), sedangkan token penyegar mati bersama sesi yang di-logout.
3. Realm `nakes` dan admin mitra belum punya akun di backend; pengaktifan kembali akun admin Ruang Sehat belum ada endpoint (lihat laporan US-207).

**Test** (`apps/rs-backend/tests/identity_idp_worker.rs`, `identity_admin_provisioning.rs`, `identity_patient_accounts_http.rs`, `db/test/tabel-app-a1.sql`): `enable_user` untuk akun nonaktif dengan pengguna Keycloak nonaktif ditolak `account_state` hanya dengan GET pengguna; akun nonaktif dengan pengguna Keycloak masih aktif dinonaktifkan kembali, sesinya dicabut dan di-logout; akun aktif: sisa sesi dicabut dan di-logout SEBELUM PUT, badan PUT persis `{"enabled": true}`; akun dinonaktifkan selama PUT dibalik ke `enabled: false` beserta pencabutan dan logout, niat `rejected` (urutan panggilan diperiksa); `disable_user` (pasien, HR, dan admin) memanggil PUT lalu GET sesi lalu logout dan mencatat setiap sesi `account_deactivated`; aktifkan kembali ditolak `409` `3005` sesudah niat `disable_user` `failed` atau `rejected`, nonaktifkan lagi mencatat niat baru tanpa mengubah status, dan sesudah tuntas aktifkan kembali berhasil; CHECK menolak `enable_user` dengan tujuan lain, `account_reactivation` untuk operasi lain, dan `enable_user` dengan niat asal.

## Amandemen 2026-12-14b (US-207 AC5): tujuan `patient_factor_reset` untuk reset faktor WhatsApp pasien

Status: **Diusulkan** (developer US-207 AC5, 2026-12-14), menunggu keputusan orkestrator, jawaban pemilik atas penyimpangan di "Risiko sisa" 1, dan review keamanan T1. Butir 1–11 dan amandemen sebelumnya tidak diubah. Tidak ada jenis job, peran Keycloak, atau panggilan Admin REST baru: `idp_reset_wa_factor` dan `idp_send_wa_reenroll` (amandemen 2026-12-05) dipakai untuk realm `pasien` seperti diminta backlog B48-T7.

**Konteks.** US-207 AC5 meminta Layanan Pelanggan memulai reset faktor kedua pasien; KEPUTUSAN-665 `[USER]` (Q48-3 = A) menetapkan mekanismenya: petugas memulai, pasien membuka tautan di email akun dan memasukkan password, lalu mendaftarkan nomor baru, tanpa masa tunggu, dengan email pemberitahuan, nomor lama berlaku sampai nomor baru terbukti, dan petugas tidak pernah mengatur nomor `[DOK: decision-log.md]`. Amandemen 2026-12-07 mewajibkan pemeriksaan masa tenang 72 jam sesudah email berganti sebelum niat reset dicatat.

**Alur dua langkah.**
1. `POST /backoffice/v1/patient-accounts/{account_id}/factor-resets` (hanya `customer_service`, sub-peran dibaca ulang di transaksi; Super Admin `403`, KU-03). Satu `in_audited_tx`: kunci akun, akun `active`, belum dianonimkan, terikat `idp_subject`; tidak ada niat reset/reenroll `patient_factor_reset` yang masih `pending`; paling banyak 3 permintaan per akun per 24 jam (`429` `1006`); baris `patient_factor_reset_request` (alasan, pemohon), job email `identity_factor_reset_link`, E-04 `patient_factor_reset_requested` (aktor petugas + sub-peran, `factor_reset_reason` hanya nama field). Masa tenang email (`409` `3149`) diperiksa sebelum transaksi. **Tidak ada niat IdP**: Keycloak tidak berubah, nomor lama tetap berlaku.
2. Pekerja email membuat token 32 byte acak, menyimpan SHA-256-nya saja, dan mengirim tautan ke **email akun saat ini** (bukan kanal laporan), berlaku 60 menit sejak permintaan (jam server DB), hanya untuk permintaan terbaru. `POST /patient/v1/factor-reset-confirmations` (publik, `PublicReason::PatientFactorReset`, batas laju per IP) menukar token: tautan bukan milik permintaan terbaru, sudah dipakai, kedaluwarsa, akun tidak aktif, atau email berganti < 72 jam → `409` `3148` seragam, tanpa perubahan (log keamanan + E-04 gagal bila pemilik diketahui). Token sah → niat `reset_wa_factor`/`patient_factor_reset` (aktor sistem) + baris `patient_factor_reset_confirmation` (unik per permintaan dan per niat) + E-04 `patient_factor_reset_confirmed`.
3. Worker `idp_reset_wa_factor` untuk tujuan `patient_factor_reset` mengambil konteks eksekusi dari konfirmasi yang mengikat niat itu (akun sama, umur ≤ 48 jam jam server DB), lalu menjalankan urutan tulis amandemen 2026-12-05 tanpa perubahan (hapus nomor dan kode pemulihan, `rs_wa_reset_pending`, cabut + logout semua sesi). Di transaksi hasil sukses: niat `send_wa_reenroll` (tujuan sama) dan job `identity_factor_reset_notice` (email akun, kontak Layanan Pelanggan, tanpa tautan). Mode RECOVERY ekstensi `rs-wa-otp` meminta password akun sebelum `rs-wa-enroll` mengikat nomor baru (KEPUTUSAN-204).

**Skema** (migrasi `20261215300000_identity_patient_factor_reset.sql`): tiga tabel kelas O (`patient_factor_reset_request`, `_token`, `_confirmation`; `rs_app` S,I,D tanpa UPDATE; jam server lewat trigger), FK komposit konfirmasi → permintaan dan → niat dengan akun yang sama; CHECK tujuan menambah `patient_factor_reset` untuk `reset_wa_factor`/`send_wa_reenroll`, CHECK tujuan-realm menambah `patient_factor_reset` ke daftar `pasien`. Kunci advisory 102 batas harian reset kini per realm (kunci 1 korporat, 2 pasien) dan hitungannya per realm, supaya reset pasien tidak memakan kuota HR.

**Peta izin admin event (butir 9 (a)).** Sama dengan `idp_reset_wa_factor` dan `idp_send_wa_reenroll` amandemen 2026-12-05; realm `pasien` perlu dimasukkan ke pemeriksaan admin event yang sama (TD).

**Risiko sisa.**
1. **Penyimpangan dari "berlaku sesudah pasien membuktikan password"**: nomor lama dinonaktifkan begitu tautan pertama dibuka (bukti penguasaan kotak surat), sebelum password dimasukkan di email kedua. Mode RECOVERY yang ada mensyaratkan `rs_wa_reset_pending` terpasang lebih dulu dan gerbang login menolak login biasa selama itu. Penyerang yang hanya menguasai kotak surat dapat menyebabkan penolakan layanan (pasien tidak dapat masuk sampai mendaftarkan nomor baru dengan password-nya), tetapi tidak dapat mengambil alih akun. Penutup harfiah: mode "ditawarkan" di ekstensi Keycloak yang tidak memblokir gerbang sampai password terbukti (perubahan Java T1, butuh keputusan pemilik).
2. Sakelar `reset_writes` production masih mati (KEPUTUSAN-1190): sampai dinyalakan, niat reset pasien tertunda dan layar menampilkan "Sedang diproses".
3. Halaman tautan aplikasi pasien (`PATIENT_FACTOR_RESET_LINK_URL`, App Links/Universal Links) ada di repositori mobile terpisah dan belum ada; tanpa nilai itu job tautan tidak didaftarkan.
4. Tabel baru belum punya penyapu retensi.

**Test** (`apps/rs-backend/tests/identity_patient_factor_reset.rs`, `db/test/tabel-app-a1.sql`, unit test `idp_domain.rs`, `patient_factor_reset.rs`): alur penuh sampai niat, konfirmasi, E-04 lengkap tanpa token/alasan/email, dan email pemberitahuan; Super Admin, Verifikator, Keuangan, Konten, Auditor, Petugas PDP `403`, token pasien `401`; akun nonaktif atau belum aktivasi `409` `3005`; alasan kosong `422`; akun tidak ada `404`; kiriman keempat `429`; masa tenang email `3149`; tautan bentuk salah, asing, digantikan, kedaluwarsa, dipakai ulang `3148` tanpa niat; tautan pasien lain tidak mengenai akun ini; worker menolak niat `patient_factor_reset` tanpa konfirmasi; CHECK menolak `patient_factor_reset` di realm korporat dan untuk operasi lain.

## Amandemen 2026-12-25 (US-110 bagian Back Office): tujuan `user_request` juga di realm `admin`

**Keputusan.** Jenis job `idp_list_sessions`, `idp_end_session`, dan `idp_end_other_sessions` bertujuan `user_request` kini juga melayani realm `admin` (akun Back Office), dengan aturan, batas, dan peta izin yang sama dengan amandemen 2026-12-13. Realm `korporat` dan `nakes` tetap ditolak di CHECK niat dan di worker (`session_realm`). Panggilan `DELETE` memakai path realm niat, bukan `pasien` tetap. Tanpa peran Keycloak baru: klien worker realm `admin` sudah memegang `manage-users`. Skema: migrasi `20261225430000_identity_admin_session_request.sql` (CHECK `ck_idp_provisioning_intent_purpose_realm`). Alur `api`: `POST/GET /backoffice/v1/me/session-lists`, `DELETE /backoffice/v1/me/sessions/{id}`, `POST /backoffice/v1/me/sessions/end-others` dengan autentikasi ulang ≤ 5 menit, batas laju bersama, E-03 dengan sub-peran (KEPUTUSAN-3020–3024).

**Catatan deploy.** Worker versi baru di-deploy bersamaan atau lebih dulu dari `api`, supaya niat realm `admin` tidak diproses worker lama (TD-1964).

## Amandemen 2026-12-28 (KEPUTUSAN-752 satu nomor, TD-460): jenis job `idp_sync_wa_phone`

**Status: Diterima** 2026-12-29 (KEPUTUSAN-3965; code review, DBA, dan keamanan T1 LULUS). Butir 1–11 tidak diubah; tanpa peran Keycloak baru.

**Masalah.** KEPUTUSAN-752 `[USER]`: nomor WhatsApp pasien yang dipakai masuk juga nomor HP profil, dan mengganti nomor itu harus lewat kode verifikasi. Nomor terverifikasi hanya ada di atribut Keycloak `rs_wa_phone` (diikat `rs-wa-enroll` saat aktivasi atau pemulihan nomor). Proses `api` tidak memanggil Keycloak (butir 1) dan event Keycloak tidak membawa nomor (ADR-032 butir 5).

**Keputusan.**

| Jenis job | Panggilan | Prasyarat | Kuasa tambahan bila `api` diretas |
| --- | --- | --- | --- |
| `idp_sync_wa_phone` (operasi `sync_wa_phone`, tujuan `wa_phone_sync`, realm `pasien` saja, tanpa niat asal) | Satu `GET users/{id}` (hanya baca). Atribut `rs_wa_phone` tepat satu nilai bentuk simpan `+62...` (KEPUTUSAN-756) ditulis ke `patient.phone` di transaksi hasil, hanya bila berbeda, dengan event E-10 `profile_phone_synced` (nama field `phone` saja). `rs_wa_phone_pending` tidak pernah dibaca | Akun pasien belum dihapus, status `pending_activation` atau `active`, punya `idp_subject`. Tanpa nomor sah = ditolak `wa_phone_missing`, profil tidak berubah | Tidak ada: niat hanya memicu GET pengguna akun itu sendiri dan menyalin nilai Keycloak ke kolom yang sudah dapat ditulis `rs_app` |

Niat dicatat pengambil event (`identity/jobs.rs`) di transaksi event `UPDATE_CREDENTIAL` `credential_type=rs-wa-phone` yang sukses untuk akun pasien realm `pasien` (aksi audit E-04 baru `wa_phone_bound`); event diputar ulang tidak mencatat niat kedua (tanda terima duplikat). Simpan profil (`PUT /patient/v1/profile`) tidak lagi mengubah nomor HP: tidak dikirim/`null` = tetap, nomor sama = diterima, nomor lain = `422` field `phone` kode `read_only`.

**Skema** (migrasi `20261229200000_identity_wa_phone_sync.sql`): CHECK operasi menambah `sync_wa_phone`, CHECK tujuan menambah pasangan `sync_wa_phone` → `wa_phone_sync`, CHECK tujuan-realm menambah `wa_phone_sync` → `pasien`. CHECK niat asal tidak berubah.

**Peta izin.** `idp_sync_wa_phone` tidak memancarkan admin event (hanya GET). Paling banyak 1 panggilan per job, di bawah `MAX_ADMIN_CALLS_PER_JOB`.

**Catatan deploy.** Worker versi baru di-deploy bersamaan atau lebih dulu dari pengambil event versi baru (keduanya proses `worker`, satu rilis); job `idp_sync_wa_phone` untuk worker lama digagalkan penyapu jenis tak dikenal tanpa panggilan Keycloak, dan niatnya tetap `pending` sampai rekonsiliasi.

**Risiko sisa.** (1) Akun yang mengikat nomor sebelum rilis ini tidak punya niat; profilnya terisi saat pengikatan berikutnya (pra go-live hanya data demo). (2) Bila pemulihan nomor dan salinan berjalan berselang, salinan membaca nilai Keycloak saat job berjalan, jadi hasil akhirnya nomor terbaru selama job salinan untuk akun yang sama tidak berjalan paralel di dua instans worker; urutan antar-instans menjadi TD-2846 (review DBA dan keamanan p28). (3) Salinan tetap berjalan saat pemrosesan dibatasi (KEPUTUSAN-3968).

## Riwayat revisi

| Tanggal | Revisi | Sumber |
| --- | --- | --- |
| 2026-11-22 | Diterima: aksi `manage-users` dipindah ke `worker`, niat dan job tertutup, keadaan `pending_provisioning`, idempotensi, peringatan admin event, FGAP v2 opsional. Butir 4 menunggu P30-1 | `[USER]` Telegram "A" (KEPUTUSAN-302) |
| 2026-11-22 | P30-1 diputuskan R1 (formulir pendaftaran mandiri tanpa password; password diatur lewat tautan aktivasi), P30-2 tampilan seragam `[USER]` (KEPUTUSAN-303) |
| 2026-11-29 | **Diusulkan** (belum Diterima): revisi butir 3, penghapusan pengguna Keycloak berkredensial untuk pendaftaran pasien kedaluwarsa dengan pengaman butir 1 s.d. 5 (lihat "Usulan revisi butir 3"). Butuh persetujuan user dan review keamanan T1 | F1-T50 review putaran 2 (KEPUTUSAN-537) |
| 2026-12-05 | Amandemen (bagian "Amandemen 2026-12-05"): jenis job `idp_reset_wa_factor` dan `idp_send_wa_reenroll` sesuai tabel amandemen ADR-032 butir 7.3 yang disetujui user, dengan prasyarat, badan PUT daftar izin, metode klien baru, pengecualian sempit atas larangan butir 3, dan peta izin admin event per jenis job. Prasyarat `enabled` tidak dilonggarkan. Teks butir 1–11 tidak diubah | `[USER]` KEPUTUSAN-920 (tabel amandemen ADR-032); rancangan A32-T14 Revisi 1 dan review keamanannya (S-1–S-13); KEPUTUSAN-1028 |
| 2026-12-05 | Perbaikan sesudah review amandemen: review keamanan T1 B0–B2 (e2953a8) LULUS DENGAN CATATAN; fact-check B0 (4006238) TIDAK LULUS karena KEPUTUSAN-994 (catatan ADR-032), dikoreksi. Di bagian amandemen: syarat `disabled == true` ditambahkan ke syarat buka kunci (bila kelak dibuka UQ-3), rujukan KEPUTUSAN-1025 untuk syarat email pemilik terkirim, dan test negatif menyebut rantai versi riwayat serta proyeksi maju saja (KEPUTUSAN-1031, -1032). Isi kuasa job tidak berubah; menunggu fact-check ulang | Fact-check B0 B-1 dan catatan non-blokir; review keamanan K-1, K-2; KEPUTUSAN-994, -1031, -1032 |
| 2026-12-07 | **Diusulkan** (belum Diterima): amandemen jenis job `idp_update_email` (US-105 AC4, F1-T57) dengan bukti event `LOGIN` Keycloak (A4), badan PUT dua kunci, `DELETE sessions/{session}` untuk sesi lain, dan peta izin admin event. Menunggu review keamanan T1 dan DBA. Teks butir 1–11 dan amandemen 2026-12-05 tidak diubah | `[USER]` Telegram 2026-12-07 10:09 UTC, opsi A (KEPUTUSAN-1530); SRC-1940, SRC-1941 |
| 2026-12-07 | Revisi usulan sesudah review pertama (tetap **Diusulkan**): A2 tanpa trigger penolak (hanya tanpa hak UPDATE); A4 = event `LOGIN` apa pun dari klien itu, dengan risiko sisa login cookie SSO; bagian "Hasil sesudah PUT" (hasil "email berganti" begitu GET verifikasi cocok, GET sebelum setiap hasil gagal, kunci baris akun dan periksa ulang pengajuan terakhir, `23505` jadi rekonsiliasi); sesi lain diakhiri niat lanjutan `idp_end_other_sessions` dengan batas 10 per percobaan; retensi 96 jam dan `address_taken` tanpa alamat; pemberitahuan sebelum perubahan (merevisi KEPUTUSAN-200) dan masa tenang pemulihan nomor 72 jam | Review keamanan T1 US-105 BLOKIR-1 dan catatan 2, 4; review DBA B1, N1, N4; `[USER]` Telegram 2026-12-07 15:49 UTC "A" |
| 2026-12-07 | Revisi kedua (tetap **Diusulkan**; review ulang keamanan dan DBA LULUS DENGAN CATATAN): "Risiko sisa" 1 memakai "punya event `LOGIN` dari klien `rs-pasien-mobile`"; cadangan `POST users/{id}/logout` di percobaan terakhir `idp_end_other_sessions` (peta izin diperbarui) dan risiko sisa 6; satu niat `end_other_sessions` per niat asal (index unik parsial); `app.account` tanpa indeks unik email sehingga akun lain diperiksa eksplisit di transaksi hasil; worker tidak start tanpa `NOTICE_SUPPORT_CONTACT` di luar `local` | Review ulang keamanan T1 US-105 catatan 1, 3, 4; review ulang DBA catatan 1 |
| 2026-12-13 | Amandemen (bagian "Amandemen 2026-12-13"): jenis job `idp_list_sessions`, `idp_end_session`, dan tujuan `user_request` untuk `idp_end_other_sessions` (US-110 bagian pasien), tanpa peran Keycloak baru. Diterima sebagai keputusan teknis orkestrator; menunggu review keamanan T1 di gate | Keputusan orkestrator 2026-12-13 (opsi L2); SRC-275, SRC-1940, usulan SRC baru (kode sumber `UserResource.getSessions`, `ModelToRepresentation.toRepresentation(UserSessionModel)`, `SessionResource` 26.8.2) |
| 2026-12-14 | **Diusulkan** (belum Diterima): amandemen US-207 AC1/AC4, jenis job `idp_enable_user` (tujuan `account_reactivation`, badan satu kunci, pembalik bila akun dinonaktifkan lagi) dan GET sesi + pencabutan `account_deactivated` sebelum PUT di `idp_disable_user`. Tanpa peran Keycloak baru. Menunggu keputusan orkestrator dan review keamanan T1 | Developer US-207; SRC-841, SRC-842, SRC-1721 |
| 2026-12-14 | Revisi usulan sesudah review keamanan T1 pertama (tetap **Diusulkan**): `idp_disable_user` PUT dulu lalu GET sesi + pencabutan lalu logout; `idp_enable_user` mencabut dan me-logout sisa sesi sebelum PUT, pembalik juga mencabut dan me-logout, dan akun yang sudah tidak aktif saat job mulai dinonaktifkan kembali bila pengguna masih `enabled`; `api` menolak aktifkan kembali kecuali niat `disable_user` terbaru `succeeded`, dengan jalan keluar "nonaktifkan lagi"; peta izin diperbarui | Review keamanan T1 US-207 BLOKIR-1, BLOKIR-2, catatan 1–4 |
| 2026-12-14 | **Diusulkan** (belum Diterima): amandemen 2026-12-14b US-207 AC5, tujuan `patient_factor_reset` untuk `idp_reset_wa_factor`/`idp_send_wa_reenroll` realm `pasien`, alur dua langkah (permintaan Layanan Pelanggan → tautan 60 menit ke email akun → niat), batas harian reset per realm. Penyimpangan "faktor lama berhenti saat tautan dibuka, sebelum password" menunggu keputusan pemilik | Developer US-207 AC5; KEPUTUSAN-665 `[USER]`, KEPUTUSAN-204, backlog B48-T7 |
| 2026-12-25 | Amandemen (bagian "Amandemen 2026-12-25"): tujuan `user_request` untuk job sesi juga di realm `admin` (US-110 Back Office). Keputusan teknis orkestrator; review DBA migrasi 20261225430000 LULUS; review keamanan T1 di gate | KEPUTUSAN-3020–3024 |
| 2026-12-29 | **Diterima** (KEPUTUSAN-3965) sesudah code review, DBA, dan keamanan T1 LULUS: amandemen 2026-12-28 | KEPUTUSAN-752 `[USER]`, TD-460 |
| 2026-12-28 | **Diusulkan**: amandemen jenis job `idp_sync_wa_phone` (tujuan `wa_phone_sync`, realm `pasien`, hanya GET) untuk menyalin nomor WhatsApp terverifikasi ke nomor HP profil; niat dicatat pengambil event saat `UPDATE_CREDENTIAL` `rs-wa-phone`. Tanpa peran Keycloak baru. Menunggu keputusan orkestrator dan review keamanan T1 | KEPUTUSAN-752 `[USER]`, TD-460 |
