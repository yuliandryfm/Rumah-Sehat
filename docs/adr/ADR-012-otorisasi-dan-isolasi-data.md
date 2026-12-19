# ADR-012: Otorisasi berbasis peran dan relasi, dengan isolasi per rekanan dan per fasyankes

Status: Diterima (gate Tahap 4, 2026-11-18 `[USER] T4-G5`)
Tanggal: 2026-11-18
Diamandemen: butir 3 (2026-11-26, F1-T101, `[KEPUTUSAN-323]`): alasan publik `CorporateRegistration` untuk pendaftaran perusahaan mandiri. Butir 3 (2026-12-01, ADR-033, `[KEPUTUSAN-677]`): alasan publik `PaymentGatewayNotification`. Butir 1 (2026-12-19, CR-063, `[KEPUTUSAN-1850]`): aplikasi Back Office per admin di samping sub-peran.

## Konteks

- Matriks akses PRD §3.1 membatasi data per peran: tenaga kesehatan hanya sesi yang ditanganinya; admin rekanan hanya data rekanannya; tidak ada admin Ruang Sehat yang melihat isi klinis; foto KTP/KK hanya untuk Verifikator; Operator RME tidak dapat melihat rekam medis `[DOK: 03-prd.md]` `[UP-17]`.
- Percobaan akses dengan mengganti ID harus ditolak tanpa membocorkan keberadaan data, dan percobaan ke data sensitif dicatat (KU-03) `[DOK: 03-prd.md]`.
- Isolasi antar-rekanan dan antar-fasyankes wajib diuji (NFR-SEC-06), dan hak akses mengikuti prinsip hak minimum (NFR-SEC-07) `[DOK: 03-prd.md]`.
- Multi-tenancy adalah keputusan data yang ditetapkan di Tahap 4 `[DOK: .claude/skills/runbook/references/tahap-04-arsitektur.md]`.

## Keputusan

1. **Model otorisasi**: peran (RBAC) ditambah pemeriksaan relasi terhadap objek. Setiap endpoint menyatakan kebijakannya, dan permintaan tanpa kebijakan ditolak (*default deny*). Kebijakan dievaluasi di satu modul otorisasi di backend, tidak tersebar di handler `[KEPUTUSAN-27]`. Relasi yang diperiksa:
   - **kepemilikan**: pasien atas dirinya dan anggota keluarganya;
   - **penugasan**: tenaga kesehatan atas sesi dan kunjungan yang ditugaskan kepadanya, dalam batas waktu yang berlaku (misalnya nomor HP pasien home visit hanya di hari kunjungan, US-503);
   - **tenant**: admin rekanan atas data rekanannya; pengguna RME atas data fasyankesnya;
   - **sub-peran admin**: tujuh sub-peran admin Ruang Sehat sesuai §3.1.
   - **Amandemen 2026-12-19 (CR-063, keputusan pemilik opsi A `[USER]`, `[KEPUTUSAN-1850]`)**: di samping sub-peran, setiap admin Ruang Sehat memegang daftar **aplikasi Back Office** (Aplikasi Pasien, Aplikasi Tenaga Kesehatan, Web Korporat, Portal Rekanan, Situs Ruang Sehat, Umum; tabel `rs_admin_app_access`). Kebijakan rute admin = sub-peran **dan** aplikasi: setiap endpoint backoffice menyatakan tepat satu aplikasi lewat tabel pusat (`apps/rs-backend/src/backoffice_apps.rs`, `AdminAppScope`), kecuali profil sendiri dan ringkasan Beranda (`Session`, isi disaring per aplikasi) dan dua bacaan bersama (`AnyOf`). Rute admin tanpa aplikasi gagal saat start (`PolicySetupError::MissingAdminApp`, *default deny*). Admin tanpa aplikasi rute dijawab 403 `2003` seperti sub-peran yang salah. Super Admin dan Auditor aktif terakhir yang memegang aplikasi Umum tidak dapat kehilangan aplikasi Umum (`3102`/`3103`), supaya Kelola admin dan audit log selalu terjangkau.
2. **Data sensitif** (§3.1 kolom "Sensitif") hanya dibuka lewat fungsi akses yang memeriksa kebijakan dan menulis event E-05 sebelum data dikirim (ADR-009). Akses yang ditolak ke data sensitif dicatat dengan hasil gagal `[KEPUTUSAN-27]`.
3. **Endpoint publik tanpa login** hanya untuk konten yang memang publik (UP-21) dan halaman verifikasi resep (US-309 AC6–AC8, CR-008 `[USER] T4-Q5`). Halaman verifikasi resep hanya dapat dibuka dengan kode verifikasi acak dari PDF, dan menampilkan data minimal. Setiap akses dicatat E-05 `[KEPUTUSAN-27]`. Pengamannya (threat model RX-01, M-31):
   - kode di QR minimal 128 bit acak, sedangkan kode yang diketik manual dipasangkan dengan nomor resep;
   - batas laju per sumber dan batas laju global;
   - kode tidak masuk log;
   - halaman tidak di-cache dan tidak diindeks mesin pencari.
   - **Amandemen 2026-11-26 (F1-T101, `[KEPUTUSAN-323]`)**: ditambah satu alasan publik, `PublicReason::CorporateRegistration`: pendaftaran perusahaan mandiri oleh calon HR yang belum punya akun (US-1901) dan teks persetujuannya, di `POST /v1/public/corporate-registrations` dan `GET /v1/public/corporate-registrations/consent-text`. Alasannya: pendaftar belum punya akun di realm `korporat`, sehingga tidak ada token yang dapat diperiksa. Pengamannya: (a) jawaban `202` seragam untuk pendaftaran baru, NIB terdaftar, dan email terdaftar, tanpa membocorkan keberadaan perusahaan atau akun; (b) waktu respons disamakan ke batas bawah yang sama (ADR-030 butir 7); (c) batas laju per sumber dan global dengan anggaran terpisah dari konten publik (M-47); (d) persetujuan teks versi berlaku wajib, dan teks draf ditolak di production (KEPUTUSAN-289); (e) tanpa password di isian (KEPUTUSAN-303); (f) setiap penolakan NIB atau email terdaftar tercatat sebagai E-10 hasil gagal tanpa NIB, email, atau ID perusahaan lain. Endpoint ini bukan di namespace `/v1/corporate/` (yang wajib HR bersesi, ADR-027 butir 2).
   - **Amandemen 2026-12-01 (ADR-033, `[KEPUTUSAN-677]`)**: ditambah satu alasan publik, `PublicReason::PaymentGatewayNotification`, untuk satu rute `POST` notifikasi DOKU. Alasannya: DOKU tidak dapat mengirim ke URL yang dilindungi autentikasi `[SRC-1127]`; keasliannya dari HMAC DOKU. Pengaman dan syarat wajib (pesanan tidak pernah lunas tanpa cek status ke DOKU) ada di ADR-033. Rute dan varian enum belum dibangun (TD-126).
4. **Respons penolakan**: objek yang tidak boleh diakses dijawab seperti objek yang tidak ada (HTTP 404), sehingga keberadaannya tidak bocor (KU-03). Aksi yang dikenal tetapi tidak diizinkan untuk peran itu dijawab 403 `[KEPUTUSAN-27]`.
5. **Isolasi di database Ruang Sehat**: skema bersama. Setiap query portal rekanan wajib melewati lapisan repository yang meminta `partner_id` dari sesi, bukan dari parameter permintaan. Kepatuhan diperiksa dengan test isolasi otomatis yang mencoba mengakses data rekanan lain lewat ID untuk setiap endpoint portal (NFR-SEC-06). Row Level Security tidak dipakai di database ini, karena hanya sedikit endpoint yang bersifat per tenant (laporan, profil, keluhan, pengaturan konsultasi) `[KEPUTUSAN-27]`.
6. **Isolasi di database RME minimalis**: skema bersama, dengan kolom `fasyankes_id` di setiap tabel milik tenant, dan **Row Level Security** sebagai lapisan kedua di bawah pemeriksaan aplikasi `[KEPUTUSAN-27]`:
   - kebijakan RLS membatasi baris ke `fasyankes_id` milik pengguna, dari pengaturan sesi database yang dipasang per transaksi oleh aplikasi;
   - role aplikasi bukan pemilik tabel, tidak punya atribut `BYPASSRLS`, dan tabel memakai `FORCE ROW LEVEL SECURITY`, karena superuser, role `BYPASSRLS`, dan pemilik tabel normalnya melewati RLS `[SRC-34]`;
   - fungsi Operator RME (onboarding fasyankes) memakai jalur dan role database terpisah yang tidak punya hak `SELECT` atas tabel rekam medis, kunjungan, dan hasil lab.
7. **Pemisahan tugas**: admin tidak dapat mengubah peran akunnya sendiri; Super Admin terakhir dan Admin Fasyankes terakhir tidak dapat dinonaktifkan (US-208, US-1302); perubahan rekening rekanan berlaku setelah disetujui Verifikator (US-1202 AC3); export audit log hanya oleh Auditor (US-1503).
8. **Hak database minimum**: role aplikasi, role relay audit, role pembaca audit, role verifikasi audit, role pekerja privasi dan role rotasi kunci (ADR-013), serta role migrasi dipisah, dengan hak per tabel sesuai kelasnya (ADR-008). Di RME ada dua role tambahan dengan cakupan sempit, yaitu `rme_auth` (memetakan subjek Keycloak ke pengguna lintas tenant saat login) dan `rme_worker` (memproses antrean lintas tenant). Keduanya tidak punya akses ke tabel rekam medis kecuali yang diperlukan job-nya, dan rinciannya ada di data dictionary §0.6 `[KEPUTUSAN-55]`.
9. **Isolasi log akses di database audit RME**: Admin Fasyankes membaca event fasyankesnya lewat role `audit_tenant_reader` yang dibatasi RLS berdasarkan `tenant_id`. Bila RLS pada tabel terpartisi ternyata tidak memenuhi kebutuhan saat diverifikasi di Tahap 5, dipakai fungsi baca per tenant. Auditor internal tetap memakai role pembaca audit biasa `[KEPUTUSAN-27]`.

## Alternatif yang ditolak

- **Database atau skema terpisah per fasyankes di RME**: migrasi dan operasi berlipat sesuai jumlah fasyankes, terlalu berat untuk tim. RLS memberi lapisan kedua dengan satu skema.
- **RLS juga di database Ruang Sehat**: hampir semua tabel Ruang Sehat tidak bersifat per tenant tunggal, karena satu pesanan melibatkan pasien, rekanan, dan tenaga kesehatan. Biaya pemasangan konteks per transaksi tidak sebanding dengan manfaatnya.
- **Mengandalkan kerahasiaan ID**: UUIDv7 sulit ditebak, tetapi otorisasi tidak boleh bergantung pada ID yang tidak diketahui.

## Konsekuensi

- Satu titik kebijakan memudahkan review dan test. Setiap endpoint baru wajib menambah kebijakan dan test penolakan (Definition of Done Tahap 8).
- Test isolasi otomatis menjadi bagian `scripts/verify.sh` untuk endpoint portal dan RME (rincian Tahap 5).
- Konfigurasi RLS dan role database RME adalah modul kritis (T1) yang direview DBA dan keamanan.
