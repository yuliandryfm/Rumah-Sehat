# CR-047: Semua fitur Backoffice dan Web Korporat selesai di Fase 1

Tanggal: 2026-11-29
Versi: 0.2 (tanggal disetujui user, Q-1–Q-5 dan Q-7 menunggu)
Penyusun: Claude, persona Project Manager dengan tinjauan Tech Lead (urutan dan dependensi teknis)
Status: **Tanggal disetujui user** (2026-11-29 13:03, §17): gerbang Fase 1 **2027-01-15**, dengan target antara **2026-12-15** untuk set prioritas. Q-1–Q-5 dan Q-7 masih ditanyakan satu per satu. Tabel phase plan belum diubah; perubahannya diterapkan setelah Q-1–Q-5 terjawab (§12).
Tingkat ketelitian: T2 (dokumen perencanaan). Urutan task modul kritis T1 (uang, data karyawan, integrasi, autentikasi) ditinjau teliti.

**Label sumber.** `[USER]` adalah pernyataan user yang dikutip. `[DOK: berkas]` merujuk dokumen proyek. `[KEPUTUSAN-xx]` dan `[ASUMSI-xx]` tercatat di `docs/decision-log.md`. `[TIDAK DIKETAHUI]` masuk §14. Semua angka jam-task adalah **estimasi** dengan metode `[KEPUTUSAN-178]`, bukan janji. Satuannya sama dengan phase plan: satu jam-task adalah ukuran usaha task, termasuk `scripts/verify.sh` dan satu putaran review `[ASUMSI-01]`.

---

## 0. Ringkasan

- **Permintaan user.** Semua fitur Backoffice (BO) dan Web Korporat diselesaikan di Fase 1. Gerbang Fase 1 (semula 2026-12-11) ditunda sampai semuanya selesai (opsi A) `[USER]` (§1).
- **Koreksi atas daftar awal** (§2):
  - K1-F2 (reset MFA HR, M 12) **digantikan** pemulihan lewat tiket support dari CR-041/ADR-032, yang sudah dimajukan ke Fase 1 (P32-7 B).
  - US-1102 adalah layar aplikasi pasien (mobile), bukan BO.
  - Katalog korporat US-1905 bergantung pada data master layanan dan harga rekanan (CR-023), bukan pada Partner Integration API.
  - Ditemukan 9 butir BO yang belum ada di daftar: US-808, US-809, US-812, US-1003, bagian backoffice US-110, US-1405, US-1603, sisa US-1916, dan master jenis layanan CR-023.
  - US-207 AC5 dan US-208 AC8 (tambahan Fase 2 atas story yang sudah ada di daftar) dimasukkan secara eksplisit.
- **Jam-task backend/web yang harus selesai sebelum gerbang baru: ±937** (§7):
  - ±785 dari CR-047: korporat 213, BO dari daftar user 222, BO tambahan 117, prasyarat yang dimajukan 233;
  - ±152 sisa Fase 1 yang sudah ada sebelum CR-047: F1-T70, F1-T71, F1-T80, F1-T110, ADR-032 ±107, ditambah cadangan ADR-030 dan tech debt.
  - Porsi mobile tidak dihitung.
- **Prasyarat yang ikut maju** (§5):
  - EN-15 staging, EN-17 (bagian realm `nakes`), EN-20 kerangka portal, EN-24 pajak;
  - US-801, US-802, US-803, US-806 (bagian backend pembayaran dan refund);
  - US-1001 + UI-04 (email), EN-21 + US-1401 (Partner Integration API dan sandbox), US-901 (penerimaan hasil);
  - bagian backend US-1103 dan US-1602.
- **Kapasitas terukur** (§8):
  - Rata-rata Fase 1: ±26 jam-task terencana per hari kalender (2026-11-18 – 11-29).
  - 5 hari terakhir: hanya ±5,4 jam-task terencana per hari. Sebagian besar kapasitas terpakai change request dan tech debt yang tidak punya ukuran jam-task. Kapasitas kotornya diperkirakan ±45–51 per hari `[ASUMSI-04]`.
- **Kandidat tanggal gerbang** (§9): A 2026-12-31 (laju 30 per hari, keyakinan rendah), **B 2027-01-15 (laju 20, keyakinan sedang)**, C 2027-02-16 (laju 12, keyakinan tinggi). Bila pola minggu terakhir berlanjut (5,4 per hari), gerbang baru tercapai sekitar 2027-05-22.
- **Dampak ke go-live** (jalur backend/web, §10): A tetap 2027-03-01, B 2027-03-17 (+16 hari), C 2027-05-07 (+67 hari). Jalur mobile belum mulai dan throughput-nya `[TIDAK DIKETAHUI]`, sehingga bisa menjadi pembatas go-live di skenario mana pun.
- **Rekomendasi penyusun:** **2027-01-15**, dengan syarat dan titik pantau 2026-12-11 (§16).

---

## 1. Keputusan user dan tafsiran

| # | Kutipan | Sumber |
| --- | --- | --- |
| U-1 | "belum mulai. saya mau semua fitur di BO & Web Korporat selesai semua di fase 1". "Belum mulai" berarti pekerjaan Flutter di repositori mobile terpisah (CR-019) belum dimulai | `[USER]` Telegram 2026-11-29 08:18 |
| U-2 | "A", yaitu gerbang Fase 1 (sekarang 2026-12-11) ditunda sampai semua fitur Backoffice dan Web Korporat selesai. Orkestrator menghitung tanggal baru dan mengirimnya ke user untuk disetujui | `[USER]` Telegram 2026-11-29 10:12 |

Dasar yang masih berlaku:
- Go-live boleh mundur bila scope penuh tidak muat; semua fitur harus berjalan `[USER]` CR-022 `[DOK: backlog.md]`.
- Kerja 7 hari per minggu `[USER]` 2026-11-19 `[DOK: fase-1-catatan.md]`.
- Mobile ada di repositori terpisah dan dikerjakan mobile developer `[USER]` CR-019, C2-Q3.

**Tafsiran batas scope `[KEPUTUSAN-532]` (perlu dikonfirmasi user, Q-1).** Yang dimaksud "fitur BO & Web Korporat":
- Masuk scope:
  - story yang aktornya admin Ruang Sehat (sub-peran Super Admin, Verifikator, Layanan Pelanggan, Keuangan, Konten, Auditor, Petugas PDP) di `web/backoffice`;
  - story yang aktornya HR di `web/korporat`;
  - backend story tersebut;
  - prasyarat backend minimum, supaya acceptance criteria dapat diuji tanpa aplikasi mobile.
- Tidak masuk: portal rekanan (EP-12, US-301), web RME (EP-13), aplikasi pasien, dan aplikasi tenaga kesehatan. Alasannya, ketiganya aplikasi tersendiri `[DOK: 03-prd.md]` §5 dan `[DOK: 04-arsitektur.md]`.

---

## 2. Koreksi atas daftar scope awal

| # | Butir di daftar awal | Temuan | Perlakuan di CR-047 | Sumber |
| --- | --- | --- | --- | --- |
| K-1 | K1-F2 reset MFA HR, US-1904 AC7–AC9, M 12 | CR-041 mengganti faktor kedua HR dari TOTP ke OTP WhatsApp. Pemulihan HR lewat tiket support (Layanan Pelanggan memverifikasi, Verifikator menyetujui) dimajukan ke Fase 1 (P32-7 B) dan sudah tercakup di ADR-032 A32-T13–A32-T16 (±38 jam-task dari total ±107). Daftar ulang TOTP (AC7) tidak berlaku lagi untuk HR | **0 jam-task tambahan.** K1-F2 dihapus dari Fase 2. Seluruh ADR-032 (±107) dihitung sebagai sisa Fase 1 yang sudah diputuskan (§3 kelompok D). Teks PRD US-1904 diselaraskan lewat A32-T11 | `[DOK: backlog.md]` CR-041; `[DOK: adr/ADR-032-mfa-otp-whatsapp-korporat.md]` "Rencana task Fase 1"; `[DOK: 03-prd.md]` US-1904 |
| K-2 | US-1102 sebagai fitur BO | Aktornya "pengguna" yang membuka beranda atau artikel di aplikasi pasien. Endpoint konten publik sudah dibangun di F1-T94 | **Dikeluarkan** (jalur mobile). Tidak ada sisa backend yang dikenali | `[DOK: 03-prd.md]` US-1102; `[DOK: 07-phase-plan.md]` §7.3 F1-T94 |
| K-3 | F1-T75 dan F1-T76 "untuk realm `admin`" | Setiap task mencakup realm `pasien` **dan** `admin` dalam satu mekanisme Keycloak (4 + 4 jam-task) | Dimajukan utuh. Layar pasien (F1-T77, F1-T78) tetap mobile dan tidak masuk scope | `[DOK: 07-phase-plan.md]` §7.3 |
| K-4 | Pindahan dari Fase 1 (25 jam-task) | Dari tujuh task pindahan, hanya F1-T67, F1-T75, F1-T76, F1-T79 yang terkait BO (15 jam-task). F1-T57 (ubah email pasien, dipakai layar mobile F1-T58), F1-T77, dan F1-T78 (mobile) bukan BO | 15 masuk CR-047; 10 tetap di Fase 2 | `[DOK: 07-phase-plan.md]` §8.1 tabel v0.3 |
| K-5 | US-1905 bergantung EN-21 (katalog lewat integrasi, K-04 opsi a) | CR-023 (disetujui user 2026-11-20) menetapkan jenis layanan dari data master Ruang Sehat, dengan harga ditetapkan rekanan per layanan "lewat portal/onboarding". K-04 berubah dari integrasi ke portal. PRD US-1905 AC5 belum diperbarui karena analisis dampak CR-023 belum dikerjakan | US-1905 bergantung pada master jenis layanan dan harga rekanan (butir C8), US-205, dan US-809 (margin AB-80), bukan EN-21. Kanal pengisian harga (portal atau backoffice) `[TIDAK DIKETAHUI]` (Q-4) | `[DOK: backlog.md]` CR-023; `[DOK: 03-prd.md]` US-1905 AC5 |
| K-6 | Daftar BO dari user | Story berikut beraktor admin Ruang Sehat di backoffice tetapi tidak ada di daftar: US-808 (Keuangan), US-809 (Keuangan), US-812 (Super Admin), US-1003 (notifikasi admin), US-110 bagian backoffice, US-1405 (pemantauan integrasi), US-1603 (Petugas PDP), US-1916 sisa (daftar perusahaan dan anggota HR, TD-39), serta master jenis layanan dari CR-023 (belum menjadi story). Tambahan Fase 2 atas story di daftar, yaitu US-207 AC5 (reset MFA pasien oleh Layanan Pelanggan) dan US-208 AC8 (UP-76), tidak disebut terpisah | Dimasukkan sebagai kelompok C (§3), kecuali US-1916 sisa (kelompok A) serta US-207 AC5 dan US-208 AC8 (kelompok B). Menunggu konfirmasi user (Q-3) | `[DOK: 07-phase-plan.md]` §4, §8.1, §8.2; `[DOK: 03-prd.md]` story terkait; `[DOK: backlog.md]` TD-39 |
| K-7 | US-202 sebagai fitur BO | Aktornya tenaga kesehatan di aplikasi tenaga kesehatan (mobile). Verifikator (US-203) membutuhkan pengajuannya | Hanya bagian backend yang dimajukan (pendaftaran, dokumen, status) agar US-203 dapat diuji. Layar tetap mobile | `[DOK: 03-prd.md]` US-202, US-203 |

---

## 3. Tabel scope

Metode estimasi `[KEPUTUSAN-531]`:
- Kelas story mengikuti phase plan §8.1–§8.2 dan CR-021 analisis §8: S = 6, M = 12, L = 21, XL = 36 jam-task `[KEPUTUSAN-178]`.
- Porsi mobile dikeluarkan ±6 per story yang punya layar mobile, mengikuti pola CR-021 (US-1908, US-1911, US-1913, US-1915).
- US-110 (XL) dibagi rata ke empat aplikasi.
- EN-17 (16) dibagi 8 untuk backend/realm dan 8 untuk mobile.
- Butir tanpa kelas diberi kelas oleh penyusun dan ditandai.

Kolom "BW" berarti jam-task backend/web yang masuk CR-047.

### 3.1 Kelompok A: Web Korporat

| ID | Isi | Aplikasi | Kelas / jam total | Mobile keluar | BW | Fase asal | Sumber |
| --- | --- | --- | --- | --- | --- | --- | --- |
| K1-F2 | Reset MFA HR (US-1904 AC7–AC9) | korporat, BO | M 12 | — | **0** (digantikan ADR-032, K-1) | 2 | `[DOK: 07-phase-plan.md]` §8.1; K-1 |
| US-1905 | Katalog paket korporat | korporat | M 12 | 0 | 12 | 3 | §8.2 |
| US-1906 | Pesan layanan korporat | korporat | L 21 | 0 | 21 | 3 | §8.2 |
| US-1907 | Unggah daftar peserta CSV/XLSX | korporat, worker | L 21 | 0 | 21 | 3 | §8.2 |
| US-1908 | Undangan peserta dan penautan akun | korporat, email (layar peserta mobile) | L 21 | 6 | 15 | 3 | §8.2 |
| US-1909 | Invoice B2B | korporat | L 21 | 0 | 21 | 3 | §8.2 |
| US-1910 | Mutasi bank dan pelunasan (Keuangan) | BO | L 21 | 0 | 21 | 3 | §8.2 |
| US-1911 | Penjadwalan setelah lunas | korporat, BO (tampilan peserta mobile) | M 12 | 6 | 6 | 3 | §8.2 |
| US-1912 | Rekap kehadiran HR | korporat | M 12 | 0 | 12 | 3 | §8.2 |
| US-1913 | Persetujuan berbagi ringkasan (backend dan invarian; layar peserta mobile) | backend | M 12 | 6 | 6 | 3 | §8.2 |
| — | Jurnal korporat | backend | M 12 | 0 | 12 | 3 | §8.2 |
| — | Email aplikasi korporat (outbox, templat undangan dan invoice) | backend | M 12 | 0 | 12 | 3 | §8.2 |
| — | Mutasi bank dan alokasi | backend, BO | S 6 | 0 | 6 | 3 | §8.2 |
| — | Pengerasan undangan (App Links, batas kirim ulang, konfirmasi tanggal lahir bila PT-78 disetujui) | backend, infra | S 6 | 0 | 6 | 3 | §8.2 |
| — | Test kanal turunan | backend | S 6 | 0 | 6 | 3 | §8.2 |
| **K2** | | | **195** | **18** | **177** | | Sama dengan CR-021 analisis §8 |
| US-1914 | Ringkasan hasil untuk HR dengan persetujuan | korporat | M 12 | 0 | 12 | 3 | §8.2 |
| US-1915 | Hasil lengkap peserta (penerimaan dan otorisasi; layar mobile) | backend | M 12 | 6 | 6 | 3 | §8.2 |
| US-1917 | Penerusan pesanan korporat ke rekanan | backend, integrasi | M 12 | 0 | 12 | 3 | §8.2 |
| **K3** | | | **36** | **6** | **30** | | Sama dengan CR-021 analisis §8 |
| US-1916 sisa | Daftar perusahaan dan anggota HR, nonaktifkan perusahaan, reaktivasi (TD-51), tampilan pesanan dan invoice | BO | S 6 (kelas penyusun) | 0 | 6 | 1/3 | `[DOK: 03-prd.md]` US-1916; `[DOK: backlog.md]` TD-39, TD-51 |
| **Subtotal A** | | | | | **213** | | |

### 3.2 Kelompok B: Backoffice dari daftar user

| ID | Isi | Kelas / jam total | Mobile keluar | BW | Fase asal | Sumber |
| --- | --- | --- | --- | --- | --- | --- |
| F1-T67 | Layar kelola admin dan sub-peran | 3 | 0 | 3 | 2 (pindahan) | §7.3 |
| F1-T75 | Daftar ulang TOTP realm `pasien` dan `admin` | 4 | 0 | 4 | 2 (pindahan) | §7.3 |
| F1-T76 | Ubah password realm `pasien` dan `admin` | 4 | 0 | 4 | 2 (pindahan) | §7.3 |
| F1-T79 | Web backoffice: ubah password dan daftar ulang TOTP | 4 | 0 | 4 | 2 (pindahan) | §7.3 |
| US-202 | Pendaftaran tenaga kesehatan (bagian backend, K-7) | L 21 | 6 | 15 | 2 | §8.1 |
| US-203 | Verifikasi tenaga kesehatan | M 12 | 0 | 12 | 2 | §8.1 |
| US-204 | Pemantauan masa berlaku SIP | M 12 | 0 | 12 | 2 | §8.1 |
| US-205 | Onboarding rekanan | L 21 | 0 | 21 | 2 | §8.1 |
| US-206 | Akun admin mitra | M 12 | 0 | 12 | 2 | §8.1 |
| US-207 | Menonaktifkan dan mengaktifkan akun | L 21 | 0 | 21 | 2 | §8.1 |
| US-207 AC5 | Reset MFA pasien oleh Layanan Pelanggan | M 12 | 0 | 12 | 2 | §8.1, `[KEPUTUSAN-217]` |
| US-208 AC8 | Pemberitahuan sub-peran sensitif (UP-76) | S 6 | 0 | 6 | 2 | §8.1, `[KEPUTUSAN-220]` |
| US-1102 | Konten di aplikasi pasien | S 6 | 6 | **0** (K-2) | 3 | §8.2 |
| US-1104 | Kelola keluhan | M 12 | 0 | 12 | 3 | §8.2 |
| US-1502 | Halaman Audit Log | M 12 | 0 | 12 | 3 | §8.2 |
| US-1503 | Export audit log | M 12 | 0 | 12 | 3 | §8.2 |
| US-1701 | Dasbor KPI | M 12 | 0 | 12 | 3 | §8.2 |
| US-807 | Klaim refund (pasien mengajukan di mobile; Layanan Pelanggan memutuskan di BO) | L 21 | 6 | 15 | 3 | §8.2 |
| US-810 | Pengaturan biaya rekanan | M 12 | 0 | 12 | 3 | §8.2 |
| US-811 | Laporan transaksi dan rekonsiliasi | L 21 | 0 | 21 | 3 | §8.2 |
| **Subtotal B** | | | | **222** | | |

### 3.3 Kelompok C: Backoffice yang tidak ada di daftar user (K-6)

| ID | Isi | Aktor (PRD) | Kelas / jam total | Mobile keluar | BW | Fase asal | Sumber |
| --- | --- | --- | --- | --- | --- | --- | --- |
| C1 US-808 | Eksekusi dan status refund | Keuangan | L 21 | 0 | 21 | 2 | §8.1; PRD US-808 |
| C2 US-809 | Pengaturan margin per rekanan | Keuangan | M 12 | 0 | 12 | 2 | §8.1; PRD US-809 |
| C3 US-812 | Parameter bisnis (termasuk tarif pajak PB-21) | Super Admin, Keuangan | M 12 | 0 | 12 | 2 | §8.1; PRD US-812 |
| C4 US-1003 | Notifikasi tenaga kesehatan dan admin (bagian email admin) | admin, tenaga kesehatan | M 12 | 6 | 6 | 2 | §8.1; PRD US-1003 |
| C5 US-110 | Perangkat dan sesi aktif, bagian backoffice | admin Ruang Sehat | XL 36 ÷ 4 = 9 | 27 (aplikasi pasien, aplikasi tenaga kesehatan, portal tetap Fase 2) | 9 | 2 | §8.1; PRD US-110 |
| C6 US-1405 | Pemantauan status integrasi per rekanan | admin Ruang Sehat | M 12 | 0 | 12 | 3 | §8.2; PRD US-1405 |
| C7 US-1603 | Proses permintaan hak subjek data | Petugas PDP | L 21 | 0 | 21 | 3 | §8.2; PRD US-1603 |
| C8 CR-023 | Master jenis layanan (BO) dan pemilihan layanan serta harga rekanan saat onboarding. Belum menjadi story; analisis CR-023 belum dikerjakan | admin Ruang Sehat (sub-peran pengelola `[TIDAK DIKETAHUI]`) | M 12 + M 12 (kelas penyusun) | 0 | 24 | — (baru) | `[DOK: backlog.md]` CR-023 |
| **Subtotal C** | | | | | **117** | | |

### 3.4 Kelompok P: prasyarat yang dimajukan (backend dan infrastruktur)

Dasar pemilihan: `[KEPUTUSAN-533]` (transaksi dan notifikasi hanya bagian backend) dan `[KEPUTUSAN-534]` (integrasi minimum).

| ID | Dibutuhkan oleh | Kelas / jam total | Mobile keluar | BW | Fase asal | Sumber |
| --- | --- | --- | --- | --- | --- | --- |
| EN-15 staging + CD | EN-21 (sandbox di staging), demo ke user | 24 | 0 | 24 | 2 | §6.2a rincian enabler; §8.1 |
| EN-17 bagian realm `nakes`, MFA, validasi token | US-202, US-203, US-204, US-207 | 16 | 8 (kerangka aplikasi tenaga kesehatan, kunci 15 menit) | 8 | 2 | §8.1 |
| EN-20 kerangka portal + `PartnerScope` + klien admin rekanan | US-206 (akun admin mitra masuk portal), C8 bila harga diisi lewat portal | 10 | 0 | 10 | 2 | §8.1 |
| EN-24 pajak CR-013 | US-801, US-1906, US-1909 | 8 | 0 | 8 | 2 | §8.1 |
| US-801 ringkasan harga (mesin harga dan pajak) | US-1906, US-1909 (pajak sebagai baris terpisah) | L 21 | 6 | 15 | 2 | §8.1 |
| US-802 pembayaran, adaptor DOKU, verifikasi notifikasi | US-806, US-808, US-811 | XL 36 | 6 | 30 | 2 | §8.1 |
| US-803 pembagian dana dan pencatatan (inti jurnal ADR-015) | jurnal korporat, US-811 | L 21 | 0 | 21 | 2 | §8.1 |
| US-806 refund otomatis (mesin refund dan kewajiban AB-34) | US-807, US-808 | L 21 | 0 | 21 | 2 | §8.1 |
| US-1001 notifikasi (kanal email SES dan outbox; kotak notifikasi aplikasi tetap mobile) | email korporat, US-1003, US-1603 AC3, US-1902 AC3, US-201 AC2 | L 21 | 6 | 15 | 2 | §8.1 |
| UI-04 templat email | US-1001, email korporat | 6 | 0 | 6 | 2 | §6.2a |
| EN-21 gateway Partner Integration API | US-1917, US-1914, US-1915, US-1405, US-901 | 30 | 0 | 30 | 3 | §8.2 |
| US-1401 kontrak integrasi dan lingkungan uji | EN-21, US-1917 | L 21 | 0 | 21 | 3 | §8.2 |
| US-901 penerimaan hasil lab | US-1915, US-1914 | M 12 | 0 | 12 | 3 | §8.2 |
| US-1103 ajukan keluhan, bagian backend | US-1104 (antrean tiket) | M 12 | 6 | 6 | 3 | §8.2 |
| US-1602 ajukan hak subjek data, bagian backend | US-1603 (antrean permintaan) | M 12 | 6 | 6 | 3 | §8.2 |
| **Subtotal P** | | | | **233** | | |

### 3.5 Kelompok D: sisa Fase 1 yang sudah ada sebelum CR-047

| ID | Isi | BW | Sumber |
| --- | --- | --- | --- |
| F1-T70, F1-T80 | Uji end-to-end MVP pasien dan CR-018. Bergantung pada task mobile F1-T53, F1-T54, F1-T63, yang belum dimulai. Usulan: gerbang memakai uji tingkat API + backoffice, sedangkan e2e aplikasi mobile diverifikasi saat repositori mobile siap `[KEPUTUSAN-535]` | 6 | §7.3; U-1 |
| F1-T110 | Uji end-to-end CR-021 Fase 1 | 3 | §7.3 |
| F1-T71 | Penutupan Fase 1 (QA, consistency review, laporan kecepatan) | 3 | §7.3 |
| ADR-032 | MFA HR lewat OTP WhatsApp dan pemulihan lewat tiket support (A32-T1–A32-T16). A32-T10 baru bisa dikerjakan setelah BSP dipilih | ±107 | `[DOK: adr/ADR-032-mfa-otp-whatsapp-korporat.md]`; P32-7 B `[USER]` |
| ADR-030 sisa | Langkah 1–4 untuk realm `pasien`/`admin`, langkah 5–8 (pengambil admin event, alarm, rekonsiliasi). Cadangan L 21 `[KEPUTUSAN-531]` | 21 | `[DOK: backlog.md]` CR-026 bagian "Progres" |
| Tech debt bertarget "sebelum penutupan Fase 1" | TD-32, TD-38, TD-41, TD-42, TD-81. Cadangan M 12 `[KEPUTUSAN-531]` | 12 | `[DOK: backlog.md]` Tech Debt |
| **Subtotal D** | | **152** | |

---

## 4. Di luar scope CR-047

| Butir | Alasan | Tetap di |
| --- | --- | --- |
| **Porsi mobile** (layar peserta US-1908, US-1911, US-1913, US-1915; layar US-202, US-801, US-802, US-807, US-1001, US-1003, US-1103, US-1602; US-1102; kerangka aplikasi tenaga kesehatan EN-17; F1-T44–F1-T48, F1-T52–F1-T54, F1-T58, F1-T63, F1-T77, F1-T78) | Repositori mobile terpisah belum dimulai `[USER]` U-1, CR-019. Total jalur mobile tetap ≥ 383 jam-task `[DOK: 07-phase-plan.md]` §6.8.2 | Jalur mobile, terpisah dari gerbang (§10.2) |
| F1-T57 ubah email pasien | Fitur pasien yang dipakai layar mobile F1-T58 | Fase 2 |
| US-110 bagian aplikasi pasien, aplikasi tenaga kesehatan, dan portal | Bukan BO | Fase 2 |
| Portal rekanan EP-12 (US-1201–US-1203), US-301 tarif | Aplikasi portal rekanan, bukan BO atau korporat (tafsiran `[KEPUTUSAN-532]`, Q-1). US-1104 AC2 (tiket terlihat di portal, US-1203) menjadi AC bertahap | Fase 3 (US-301: Fase 2) |
| Web RME EP-13, EN-22 | Aplikasi web RME tersendiri. US-1917 jalur "RME minimalis" menjadi AC bertahap (PT-74 juga terbuka) | Fase 3 |
| US-1402–US-1404 | Tidak dibutuhkan korporat setelah CR-023. Gateway EN-21 sudah menyediakan mekanisme kirim dan terima `[KEPUTUSAN-534]` | Fase 3 |
| US-804, US-805, US-1002, US-1406, EN-16, EN-18, EN-19, US-301–US-311, US-107 | Alur konsultasi dan pasien | Fase 2 |
| US-1604, US-1605, US-1606, EN-23 | Unduhan pasien, retensi. US-1605 dan US-1606 terblokir PT-24 | Fase 3 |
| CR-017, daftar ulang TOTP, dan US-110 untuk realm `nakes` | Layarnya di aplikasi tenaga kesehatan | Fase 2 |

---

## 5. Analisis dependensi (tinjauan Tech Lead)

### 5.1 Urutan gelombang

Urutan mengikuti prinsip phase plan §3 butir 4: skema dan autentikasi sebelum fitur, dan pustaka T1 dibuat sekali `[DOK: 07-phase-plan.md]`. Gelombang tidak harus berurutan penuh. Task dalam satu gelombang berjalan paralel bila dependensinya sudah selesai.

| Gelombang | Isi | Alasan urutan |
| --- | --- | --- |
| 0. Penyelesaian Fase 1 lama | F1-T110; ADR-032 A32-T1–A32-T9, A32-T12–A32-T16 (setelah ADR-032 diterima); ADR-030 sisa; tech debt kelompok D | Menutup fondasi autentikasi korporat sebelum fitur korporat baru. Pemulihan HR wajib selesai sebelum Fase 1 ditutup `[DOK: ADR-032]` |
| 1. Fondasi bersama | F1-T75 → F1-T76 → F1-T79, F1-T67; EN-24 → US-801 → US-802 → US-803 → US-806; US-1001 + UI-04 → US-1003 → US-208 AC8; EN-17 (bagian realm); EN-20; EN-15 (bila PT-39 terjawab) | Mesin harga, pajak, jurnal, refund, dan email dipakai hampir semua fitur Keuangan dan korporat |
| 2. Akun, rekanan, dan BO | US-202 (backend) → US-203 → US-204; C8 master layanan → US-205 → US-206 → US-809 → US-810; US-207 + AC5; US-110 BO; US-812; US-1502 → US-1503; US-1103 (backend) → US-1104; US-1602 (backend) → US-1603; US-808 | US-205 AC2 mensyaratkan margin (US-809) dan status integrasi (US-1405). Katalog korporat membutuhkan rekanan, layanan, harga, dan margin |
| 3. Korporat K2 | Jurnal korporat (setelah US-803) → US-1905 (setelah C8, US-809) → US-1906 (EN-24) → US-1909 (ADR-029; PT-59/L-21) → mutasi bank + US-1910 → US-1907 → US-1908 (email korporat, pengerasan undangan) → US-1911 → US-1912 → US-1913; test kanal turunan; US-1916 sisa | Mengikuti dependensi K2 di phase plan §8.2 (jurnal Fase 2, email US-1001, F1-T98–F1-T100) |
| 4. Integrasi K3 dan laporan | EN-21 → US-1401 → US-901 → US-1917 (setelah US-1911) → US-1914, US-1915 (backend); US-1405; US-807 → US-811; US-1701 paling akhir | US-1914 dan US-1915 memakai kontrak US-1917 dan alur US-901 `[DOK: 03-prd.md]`. US-1701 menghitung KPI dari data semua modul |
| 5. Penutupan | e2e CR-047 (API + backoffice + web korporat), F1-T70/F1-T80 versi API, F1-T71 | Laporan kecepatan untuk perencanaan Fase 2–3 |

Rincian task (nomor F1-T112 dst., ukuran 2–4 jam-task, kelas T1/T2, reviewer) disusun Tech Lead sebelum task pertama gelombang 1 dimulai. Ini mengikuti aturan phase plan §8: task dipecah di awal fase. Nomor sementara A32-Tn juga diberi nomor F1 saat itu.

### 5.2 Jalur kritis CR-047 (perkiraan)

EN-24 (8) → US-801 (15) → US-802 (30) → US-803 (21) → jurnal korporat (12) → US-1906 (21) → US-1909 (21) → US-1910 (21) → US-1911 (6) → US-1917 (12) → US-1914 (12) → F1-T71 (3), yaitu **±182 jam-task berurutan**. Cabang C8 → US-205 → US-809 → US-1905 (±69) dan EN-21 → US-1401 → US-901 (±63) bergabung sebelum US-1906 dan US-1917, dengan slack.
- Hitungan memakai jam-task kolom BW dan dependensi §5.1, dengan cara phase plan §7.4 `[KEPUTUSAN-531]`.
- Rantai ini lebih pendek dari durasi skenario mana pun di §9. Jalur kritis menjadi penentu hanya bila gerbang eksternal di rantai itu (PT-36, ADR-029 dengan PT-59/L-21, PT-62/PT-63) terlambat.

### 5.3 Dependensi dari Fase 2/3 yang ikut maju (ringkas)

| Prasyarat | Untuk | Catatan |
| --- | --- | --- |
| EN-15 staging | EN-21 sandbox, demo user dan marketing (CR-025) | Gerbang PT-39. Bila belum terbuka, sandbox berjalan di lingkungan lokal |
| EN-17 realm `nakes` | US-202, US-203 | Hanya realm, MFA, dan validasi token. Kerangka aplikasi tetap mobile |
| EN-20 kerangka portal | US-206 | Akun admin mitra masuk portal. Layar portal lain tetap Fase 3 |
| EN-24 pajak dan US-801 | US-1906, US-1909 | Pajak sebagai baris terpisah. Tarif bergantung sisa PT-28 |
| US-802, US-803, US-806 (backend) | US-807, US-808, US-811, jurnal korporat | Diuji dengan transaksi sintetis dan sandbox DOKU `[KEPUTUSAN-533]` |
| EN-21, US-1401, US-901 | US-1911/US-1917, US-1914, US-1915, US-1405 | Koreksi: US-1905 tidak bergantung EN-21 setelah CR-023 (K-5) |
| US-1001 + UI-04 | Email korporat (undangan, invoice), US-1003, US-208 AC8 | Juga menutup AC email yang ditunda: US-1902 AC3, US-201 AC2, pemberitahuan "sudah punya akun" US-1901 (Q5=A), TD-81 (email realm `korporat`) |

---

## 6. Gerbang eksternal

| Gerbang | Yang terblokir | Yang tetap dapat dibangun tanpa jawaban | Pemilik | Sumber |
| --- | --- | --- | --- | --- |
| PT-36 konfirmasi tertulis DOKU (target 2026-12-21) | Finalisasi US-802, eksekusi refund nyata (US-808) | Adaptor dirancang dari dokumentasi publik `[SRC-203]`–`[SRC-207]` dan diuji terhadap tiruan, tetapi tidak difinalkan (RT-27). Akses sandbox DOKU tanpa kontrak `[TIDAK DIKETAHUI]` | User | `[DOK: 07-phase-plan.md]` §8.1, G-09 |
| Sisa PT-28 (pajak) | Nilai tarif, pembulatan | EN-24, US-801, US-812 AC4 dibangun sebagai parameter tanpa nilai | CEO | G-10 |
| PT-59 + L-21 (arah dana invoice B2B), ADR-029 Diusulkan | Pengaktifan penagihan US-1909/US-1910 | Struktur invoice, jurnal, mutasi, dan alokasi dibangun tanpa arah dana final. Penagihan tidak diaktifkan | User, CEO, legal | G-25 |
| PT-62–PT-66 (margin korporat, aturan pesanan, kehadiran, ringkasan, NIK) | AC bertanda `[TIDAK DIKETAHUI]` di US-1905, US-1906 AC5/AC6, US-1907 AC9, US-1910 AC3, US-1912 AC1, US-1914 AC6, US-1917 AC2 | Alur utama dibangun. Perilaku yang belum diputuskan ditolak gagal-tertutup dan ditandai AC bertahap | User, CEO | G-25 |
| L-17, L-18, L-19, DPIA; PT-76, PT-77 (G-26) | Data peserta nyata, teks undangan dan persetujuan final | Pengembangan memakai data sintetis. Teks bertanda draf | CEO + legal | G-26 |
| PT-05 rekanan pertama dan kemampuan sistemnya | Uji US-1917/US-1914/US-1915 dengan rekanan nyata | EN-21 + sandbox (US-1401). Rekanan tiruan di test | User, CEO | G-11 |
| PT-74 (RME menerima pesanan korporat) | US-1917 jalur RME | Jalur sistem rekanan sendiri | User | `[DOK: 03-prd.md]` US-1917 AC4 |
| PT-39 Biznet Gio | EN-15 | Deploy hanya lokal. Kode infrastruktur `infra/` ditulis | User | G-06 |
| PT-24, L-06 (retensi) | US-1603 bagian penghapusan (US-1605) | Antrean, batas waktu, perbaikan, pembatasan, informasi (US-1603 AC1–AC7 kecuali yang bergantung US-1605) | CEO + legal | G-13 |
| L-07 (kanal cek STR/SIP), L-02/L-03 (dokumen izin rekanan) | US-203 AC4, US-205 AC4 | Pemeriksaan atas dokumen unggahan dan konfirmasi klinik. Daftar dokumen dapat diatur Super Admin | Legal | PRD US-203, US-205 |
| CR-023: kanal pengisian harga (portal atau backoffice), granularitas master, sub-peran pengelola | C8, US-1905 | Struktur master jenis layanan dan relasi rekanan–layanan | User | `[DOK: backlog.md]` CR-023 |
| ADR-032 diterima; P32-8–P32-20; BSP WhatsApp (P32-2 A) | A32-T1 dst. (menunggu ADR diterima); A32-T10 (menunggu BSP) | Demo memakai kode tetap di `local`/`staging` (P32-6 A) | User | `[DOK: adr/ADR-032...]` |
| PT-68 peran HR, PT-78 konfirmasi tanggal lahir peserta | US-1904 AC2 (semua HR berperan sama), US-1908 AC4a | Semua HR berperan sama. AC4a dibangun hanya bila PT-78 disetujui | User | PRD US-1904, US-1908 |
| PT-53 developer tambahan (Opsi E) | Tidak memblokir CR-047. Menentukan kapasitas mulai Januari 2027 | — | User/CEO | G-23 |

---

## 7. Total jam-task

| Kelompok | BW (jam-task) | Mobile yang dikeluarkan | Asal |
| --- | --- | --- | --- |
| A Web Korporat | 213 | 24 | Fase 2/3 (K1-F2 = 0) |
| B BO dari daftar user | 222 | 12 (+6 US-1102) | Fase 2/3 |
| C BO tambahan | 117 | 33 | Fase 2/3 + 24 baru (C8) |
| P Prasyarat | 233 | 38 | Fase 2/3 |
| **CR-047** | **785** | | |
| D Sisa Fase 1 yang sudah ada | 152 | — | Fase 1 (ADR-032, cadangan) |
| **Harus selesai sebelum gerbang baru** | **937** | | |

Effort total proyek (backend/web + mobile): ±2.131 (phase plan v0.5) + 107 (ADR-032) + 24 (C8) + 6 (US-1916 sisa) + 33 (cadangan D) − 12 (K1-F2) = **±2.289 jam-task**.
- Pekerjaan CR tak berukuran yang sudah selesai (CR-025–CR-046) tidak ada di angka ini.
- Selain ADR-032 dan cadangan, CR-047 hanya **memindahkan** effort, bukan menambah. Tambahan bersih yang berasal dari CR-047 sendiri ±30 jam-task (C8 dan US-1916 sisa) `[KEPUTUSAN-531]`.

---

## 8. Kapasitas terukur

### 8.1 Metode `[KEPUTUSAN-535]`

- **Sumber data:**
  - riwayat cabang `tahap-08-fase-1`: 166 pembaruan cabang beserta waktu dan pesan merge, 2026-11-18 13:00 – 2026-11-29 08:00 UTC. Riwayat ini setara riwayat first-parent cabang itu `[DOK: riwayat git cabang tahap-08-fase-1]`;
  - ukuran task di kolom "Jam" phase plan §7.3;
  - status task di `docs/backlog.md` (Tech Debt dengan asal "Review F1-Tnn") dan `docs/decision-log.md`.
  - `docs/STATUS.md` dan phase plan §7.3a terakhir diperbarui 2026-11-19/20, sehingga status sesudahnya disimpulkan dari sumber di atas `[ASUMSI-03]`.
- **Satuan:** jam-task terencana selesai per hari kalender, sama dengan definisi `v` di phase plan §6.5. Pekerjaan tanpa ukuran tidak dihitung di `v`, mengikuti `[KEPUTUSAN-284]`. Kapasitas kotor dihitung terpisah dengan ukuran imputasi `[ASUMSI-04]`.

### 8.2 Data

| Ukuran | Nilai | Dasar |
| --- | --- | --- |
| Task backend/web Fase 1 yang selesai (ukuran terencana) | **312 dari 324** | Sisa: F1-T70, F1-T71, F1-T80, F1-T110 (12). Task lain disimpulkan selesai dari pesan merge (mis. F1-T29, F1-T43, F1-T59–F1-T61, F1-T85–F1-T88, F1-T90, F1-T96–F1-T109) dan dari review yang tercatat (F1-T49–F1-T51 KEPUTUSAN-288/289, F1-T62 TD-31, F1-T64 TD-35, F1-T65 KEPUTUSAN-290, F1-T69 TD-36) `[ASUMSI-03]` |
| Task mobile Fase 1 selesai | 0 dari 37 | `[USER]` U-1 |
| `v` rata-rata Fase 1 (2026-11-18 – 11-29, 12 hari kalender) | **±26,0** jam-task/hari (312 ÷ 12) | Termasuk jeda tanpa merge 2026-11-22 15:00 – 11-25 02:00 (penyebab `[TIDAK DIKETAHUI]`) |
| `v` awal (2026-11-18 – 11-22, 5 hari) | ±57 jam-task/hari (±284 ÷ 5) | Fondasi berspesifikasi jelas dan sedikit CR. 73 jam-task selesai per 2026-11-20 `[DOK: 07-phase-plan.md]` §6.8.3 |
| `v` 5 hari terakhir (2026-11-25 – 11-29) | **±5,4** jam-task/hari (±27 ÷ 5: F1-T108 4, F1-T106 4, F1-T101 4, F1-T102 3, F1-T103 4, F1-T109 3, F1-T105 3, sisa F1-T107 ±2) | Task T1 korporat dengan 2–3 putaran review dan tanya-jawab user |
| Pekerjaan tak berukuran di 5 hari terakhir (imputasi kelas KEPUTUSAN-178) | ±228 jam-task | ADR-030 langkah 1–4 L 21, F1-T102b S 6, CR-035 S 6, CR-032 S 6, CR-033 M 12, brief desain situs S 6, CR-036 M 12, CR-038 S 6, TD-22 M 12, CR-039 M 12, CR-029 M 12, CR-040 M 12, dokumen CR-041/ADR-032 M 12, CI qpdf S 6, CR-042 + CR-042b L 21 + M 12, TD-61 S 6, pemetaan QA CR-021 S 6, CR-043 M 12, CR-044 M 12, TD-82/TD-84/TD-85 S 6, CR-045 S 6, CR-046 S 6 `[ASUMSI-04]` |
| Kapasitas kotor (terencana + imputasi) | ±51/hari (5 hari terakhir); ±45/hari (seluruh Fase 1, 540 ÷ 12) | `[ASUMSI-04]` |
| Porsi kapasitas untuk task terencana | ±11% (5 hari terakhir) | 27 ÷ 255 |

**Bacaan.** Kapasitas kotor jalur backend/web relatif stabil (±45–57 per hari). Yang berubah adalah porsi kapasitas untuk scope terencana. Di minggu terakhir, sebagian besar kapasitas dipakai change request tampilan situs, CI, dan ADR-032. Karena itu laju ke depan bergantung terutama pada **jumlah CR baru selama CR-047** dan pada **cepatnya jawaban gerbang bisnis**, bukan pada kecepatan teknis.

### 8.3 Skenario laju untuk sisa pekerjaan `[ASUMSI-05]`

| Skenario | Laju (jam-task terencana/hari kalender) | Porsi dari kapasitas kotor ±45 | Syarat |
| --- | --- | --- | --- |
| A optimistis | 30 | ±2/3 | CR baru yang tidak memblokir ditunda sampai setelah gerbang; jawaban gerbang bisnis (§6) datang sebelum task terdampak dimulai |
| B moderat | 20 | ±45% | CR baru dibatasi (perbaikan dan keputusan yang memblokir saja); sebagian jawaban gerbang terlambat |
| C konservatif | 12 | ±25% | Pola CR berlanjut lebih rendah dari minggu terakhir; 2–3 putaran review T1 per task uang dan data karyawan |
| Pembanding: pola minggu terakhir | 5,4 | ±11% | Bukan kandidat; ditampilkan sebagai peringatan |

Developer backend/web tambahan (Opsi E, mulai awal Januari 2027) **tidak dihitung**. Jumlah orang dan tanggal mulainya `[TIDAK DIKETAHUI]` (PT-53). Bila tersedia, tambahan ini menjadi potensi percepatan.

---

## 9. Kandidat tanggal gerbang Fase 1

Rumus `[KEPUTUSAN-535]`: tanggal gerbang = 2026-11-30 + ⌈937 ÷ v⌉ − 1 hari kalender. Kerja 7 hari per minggu `[USER]` 2026-11-19.

| Kandidat | v | Hari | Tanggal gerbang | Keyakinan (penilaian penyusun) | Risiko utama |
| --- | --- | --- | --- | --- | --- |
| A | 30 | 32 | **2026-12-31** | Rendah | Butuh laju ±5,5× minggu terakhir. Jatuh di libur akhir tahun, ketika jawaban penyedia luar (DOKU, legal) `[TIDAK DIKETAHUI]`. Setiap CR tampilan baru langsung menggeser tanggal |
| **B** | **20** | **47** | **2027-01-15** | **Sedang** | Butuh penundaan CR yang tidak memblokir dan jawaban PT-59/L-21, PT-62–PT-66, serta kanal harga CR-023 sebelum pertengahan Desember. PT-36 (2026-12-21) di jalur kritis pembayaran |
| C | 12 | 79 | **2027-02-16** | Tinggi | Go-live mundur jauh (§10). Jendela Februari (audit, toko aplikasi, production; §5 phase plan) bergeser. Biaya tim di atas toleransi +20% `[USER] T1-Q8` perlu ditinjau |
| (pembanding) | 5,4 | 174 | 2027-05-22 | — | Bila pola minggu terakhir berlanjut |

Risiko yang berlaku di semua kandidat:
- Estimasi kelas cenderung terlalu rendah untuk story T1 bergerbang bisnis (pengalaman F1-T101–F1-T103).
- Tafsiran batas scope (Q-1) dan definisi selesai (Q-2) dapat menambah scope.
- ADR-032 belum diterima. Bila ditolak atau berubah, ±107 jam-task berubah.

---

## 10. Dampak ke Fase 2/3 dan go-live

### 10.1 Jalur backend/web

Setelah gerbang, sisa backend/web adalah:
- Fase 2: ±167 (523 − 356 yang dimajukan);
- Fase 3: ≤ ±418 (≤ 829 − 411).

Total **±585**. Pekerjaan Februari (72) berjalan paralel di jendela pasca-pembekuan. Rinciannya di §11.
- Angka sisa ini adalah pendekatan. Phase plan memisahkan porsi mobile Fase 2–3 per fase, bukan per story `[DOK: 07-phase-plan.md]` §6.2a.
- Go-live = pembekuan fitur + 31 hari kalender, yaitu rumus phase plan §6.8.5. Go-live tidak lebih awal dari 2027-03-01, karena jendela pasca-pembekuan terikat kalender yang disetujui `[USER] C2-Q5`.

| Kandidat | Gerbang | Fase 2 sisa (bw) | Fase 3 sisa (bw) | Pembekuan fitur | Go-live | Selisih dari 2027-03-01 |
| --- | --- | --- | --- | --- | --- | --- |
| A (v 30) | 2026-12-31 | 2027-01-01 – 01-06 | 2027-01-07 – 01-20 | 2027-01-20 | 2027-03-01 (rumus memberi 02-20) | 0 |
| B (v 20) | 2027-01-15 | 2027-01-16 – 01-24 | 2027-01-25 – 02-14 | 2027-02-14 | **2027-03-17** | +16 hari |
| C (v 12) | 2027-02-16 | 2027-02-17 – 03-02 | 2027-03-03 – 04-06 | 2027-04-06 | **2027-05-07** | +67 hari |

Catatan:
- Di B, jendela deploy jatuh di sekitar Nyepi dan Idulfitri (8 Maret dan 10–11 Maret 2027, cuti bersama 9, 12, 15 Maret) `[SRC-282]` `[SRC-283]`. Ketersediaan auditor, toko aplikasi, dan penyedia luar `[TIDAK DIKETAHUI]`.
- Di C, staging berukuran production untuk uji beban (semula Januari) dan sewa host production (semula mulai 2027-02-01) `[DOK: 05-stack.md]` §2.9 ikut bergeser. Biaya sewa lebih awal dari kebutuhan perlu ditinjau.
- Dibanding rencana v0.4 tanpa CR-047, total effort backend/web hampir sama (§7). Dampak CR-047 terutama pada **urutan** dan pada **waktu keputusan**: pengukuran `v` dan penetapan go-live yang semula 2026-12-11.

### 10.2 Jalur mobile (di luar gerbang, tetapi menentukan go-live)

- Jalur mobile ≥ 383 jam-task (Fase 1 37, Fase 2 202, Fase 3 ≥ 144) belum dimulai `[USER]` U-1 `[DOK: 07-phase-plan.md]` §6.8.2.
- Kapasitas tercatat: 1 mobile developer ±40 jam/minggu `[USER] C2-Q3`. Throughput-nya dalam jam-task `[TIDAK DIKETAHUI]`.
- Laju mobile yang dibutuhkan agar selesai bersamaan dengan pembekuan tiap kandidat, bila mulai 2026-12-01 (tanggal ilustrasi; tanggal mulai `[TIDAK DIKETAHUI]`): A ±7,5 per hari (383 ÷ 51), B ±5,0 (÷ 76), C ±3,0 (÷ 127). Sebagai pembanding, phase plan menghitung kebutuhan rata-rata ≥ 5,1 per hari.
- Risiko urutan: backend konsultasi (US-301–US-311, EN-18, EN-19) baru dibangun setelah gerbang, padahal layar konsultasi adalah porsi mobile terbesar di Fase 2. Mitigasi yang diusulkan: kontrak OpenAPI konsultasi diterbitkan lebih dulu (contract-first), agar mobile tidak menunggu backend. Mitigasi ini adalah usulan teknis yang diputuskan Tech Lead saat pemecahan task, bukan perubahan scope.

---

## 11. Yang dikeluarkan dari fase berikutnya

| Fase | Butir yang dimajukan ke Fase 1 (jam-task bw) | Jumlah bw |
| --- | --- | --- |
| Fase 2 | F1-T67 3, F1-T75 4, F1-T76 4, F1-T79 4; K1-F2 12 (dihapus, digantikan ADR-032); US-202 15, US-203 12, US-204 12, US-205 21, US-206 12, US-207 21, US-207 AC5 12, US-208 AC8 6; EN-15 24, EN-17 8, EN-20 10, EN-24 8; US-801 15, US-802 30, US-803 21, US-806 21, US-808 21, US-809 12, US-812 12; US-1001 15, US-1003 6, UI-04 6; US-110 bagian backoffice 9 | **356** (dari 523) |
| Fase 3 | K2 177, K3 30; EN-21 30, US-1401 21, US-901 12; US-807 15, US-810 12, US-811 21; US-1103 6, US-1104 12; US-1405 12; US-1502 12, US-1503 12; US-1602 6, US-1603 21; US-1701 12 | **411** (dari ≤ 829) |

Yang tetap di Fase 2:
- konsultasi end-to-end (EN-16, EN-18, EN-19, US-107, US-301–US-311);
- US-804, US-805, US-1002, US-1406;
- F1-T57, F1-T77, F1-T78; CR-017 dan daftar ulang TOTP realm `nakes`;
- US-110 bagian aplikasi lain;
- seluruh porsi mobile (202).

Yang tetap di Fase 3:
- RME (EN-22, US-1301–US-1310, realm `rme`);
- klinik/lab pasien (US-401–US-406, US-601, US-602, US-902);
- portal rekanan (US-1201–US-1203);
- US-1102, US-1402–US-1404, US-1601, US-1604–US-1606, EN-23, EN-25, UI-05, US-108, US-109;
- porsi mobile (≥ 144).

---

## 12. Perubahan phase plan bila disetujui

Tidak diterapkan sekarang. Bila user menyetujui CR-047 dan tanggalnya, orkestrator menerapkan perubahan berikut sebagai phase plan v0.6:

| Bagian | Perubahan |
| --- | --- |
| Kepala dokumen, §1, §4 | Fase 1: "Fondasi + MVP + seluruh fitur Backoffice dan Web Korporat", berakhir di tanggal gerbang terpilih. Fase 2 dan Fase 3 mulai sesudahnya, dengan isi sesuai §11. Gerbang re-plan (G-05) dipindah ke tanggal gerbang baru |
| §4 kolom "Deliverable" Fase 1 | Tambah: alur Keuangan (harga, pajak, pembayaran sandbox, refund, mutasi bank, rekonsiliasi), korporat end-to-end (katalog → pesanan → invoice → lunas → jadwal → penerusan → ringkasan/hasil), BO akun dan rekanan, audit log, KPI. Uji end-to-end aplikasi pasien (F1-T70, F1-T80) diganti uji tingkat API + backoffice. E2e mobile diverifikasi saat repositori mobile siap `[KEPUTUSAN-535]` |
| §6.2 tabel v0.4, §6.8 | Baris baru per fase dengan jam-task §7 dan §10. Kebutuhan per hari kalender dihitung ulang dari tanggal gerbang terpilih. Effort total ±2.289 |
| §6.5, §6.8.5 | `v` gerbang = rata-rata 10 hari kalender terakhir sebelum gerbang baru. Titik pantau non-gerbang 2026-12-11: laporan `v` (2026-12-02 – 12-11), proyeksi ulang tanggal, keputusan PT-53 |
| §7.1, §7.3 | Task F1-T112 dst. hasil pemecahan gelombang 1–5 (§5.1). Nomor F1 untuk A32-T1–A32-T16. Baris F1-T67/F1-T75/F1-T76/F1-T79 kembali ke Fase 1. Definisi F1-T70/F1-T80 versi API |
| §7.4 | Jalur kritis Fase 1 dihitung ulang (perkiraan §5.2: ±182 untuk rantai CR-047) |
| §8.1, §8.2 | Butir §11 ditandai "→ Fase 1 (CR-047)". K1-F2 dihapus (digantikan ADR-032). Dependensi US-1905 dikoreksi ke CR-023 |
| §9 | G-05 tanggal baru. G-23 (PT-53) tetap bertenggat 2026-12-11. G-09, G-10, G-11, G-25, G-26 sekarang dibutuhkan sebelum gerbang Fase 1 |
| `docs/backlog.md` | Kolom Fase story terkait. Status CR-047 |
| `docs/traceability.md` | Bagian "Story → fase" |
| `docs/STATUS.md` | Baris Tahap 8 |

---

## 13. Definisi selesai untuk gerbang (usulan, Q-2)

- **Selesai:** Definition of Done backlog berlaku (`scripts/verify.sh` hijau, review sesuai kelas, test negatif untuk T1) `[DOK: backlog.md]` DoD. AC diuji lewat API, `web/backoffice`, dan `web/korporat`, dengan data sintetis.
- **AC bertahap** `[KEPUTUSAN-179]` dicatat eksplisit di backlog dan diverifikasi saat modul atau jawaban tersedia. Kategorinya:
  1. AC yang bergantung pada modul di luar scope: kaskade ke sesi konsultasi atau home visit (US-204 AC3, US-207 AC2), kejadian layanan pasien (US-806, US-807 AC1), KPI dari konsultasi dan pendaftaran (US-1701 AC1, AC3), tiket di portal (US-1104 AC2), jalur RME (US-1917).
  2. AC yang menunggu gerbang bisnis di §6. Struktur dibangun, sedangkan perilaku yang belum diputuskan ditolak gagal-tertutup.
  3. Layar mobile.

---

## 14. Pertanyaan terbuka untuk user

| # | Pertanyaan | Bawaan bila tidak dijawab | Memblokir |
| --- | --- | --- | --- |
| Q-1 | Apakah portal rekanan (EP-12, US-301) dan web RME (EP-13) **tidak** termasuk "fitur BO & Web Korporat"? | Tidak termasuk (§1, `[KEPUTUSAN-532]`) | Total jam-task |
| Q-2 | Apakah definisi selesai §13 (dengan AC bertahap untuk mobile, portal, dan jawaban bisnis yang belum ada) dapat diterima? | Diterapkan seperti §13 | Kriteria gerbang |
| Q-3 | Apakah butir BO yang tidak ada di daftar user ikut di Fase 1? Kelompok C: US-808, US-809, US-812, US-1003, US-110 BO, US-1405, US-1603, master layanan CR-023. Ditambah US-1916 sisa, US-207 AC5, dan US-208 AC8 | Ikut | Total jam-task (±117 + 6 + 18) |
| Q-4 | CR-023: harga rekanan per layanan diisi lewat portal rekanan atau lewat backoffice saat onboarding? | **Dijawab 2026-11-29 13:12: lewat Backoffice oleh staf Ruang Sehat saat onboarding rekanan** `[USER]` `[KEPUTUSAN-547]` | US-1905, C8; layar portal tidak ikut scope |
| Q-5 | Selama CR-047, apakah CR baru yang tidak memblokir (mis. tampilan situs) ditunda sampai setelah gerbang? | **Dijawab 2026-11-29 23:43: tidak ditunda, tetap dikerjakan langsung** `[USER]` `[KEPUTUSAN-573]`. Risiko ke target 2026-12-15 dan gerbang 2027-01-15 dipantau di titik pantau 2026-12-11 | Tanggal |
| Q-6 | Tanggal gerbang: A 2026-12-31, B 2027-01-15, atau C 2027-02-16? | — | Phase plan v0.6 |
| Q-7 | Apakah keputusan PT-53 (developer tambahan) tetap bertenggat 2026-12-11, walaupun gerbang mundur? | Tetap 2026-12-11 | Kapasitas Januari |

Butir `[TIDAK DIKETAHUI]` lain dari dokumen ini:
- penyebab jeda tanpa merge 2026-11-22 sampai 11-25;
- throughput dan tanggal mulai mobile;
- akses sandbox DOKU tanpa kontrak;
- sub-peran pengelola master layanan.

---

## 15. Register

| ID | Ringkas |
| --- | --- |
| `[KEPUTUSAN-531]` | Metode estimasi CR-047: kelas KEPUTUSAN-178, porsi mobile ±6 per story bermobile, US-110 dibagi 4, EN-17 8/8, kelas penyusun untuk US-1916 sisa dan C8, cadangan ADR-030 dan tech debt |
| `[KEPUTUSAN-532]` | Tafsiran batas "fitur BO & Web Korporat" (dikonfirmasi user lewat Q-1) |
| `[KEPUTUSAN-533]` | Prasyarat transaksi dan notifikasi dimajukan sebagai backend saja, diuji dengan data sintetis dan sandbox |
| `[KEPUTUSAN-534]` | Prasyarat integrasi minimum (EN-15, EN-21, US-1401, US-901). US-1402–US-1404 dan EN-22 tetap Fase 3. Dependensi US-1905 dikoreksi ke CR-023 |
| `[KEPUTUSAN-535]` | Metode kapasitas dan rumus tanggal. Kriteria gerbang: e2e pasien di tingkat API. Titik pantau 2026-12-11 |
| `[ASUMSI-03]` | Status task Fase 1 disimpulkan dari riwayat cabang dan register: 312 dari 324 jam-task backend/web |
| `[ASUMSI-04]` | Ukuran imputasi pekerjaan tak berukuran 2026-11-25 – 11-29 (±228) untuk memperkirakan kapasitas kotor |
| `[ASUMSI-05]` | Skenario laju 30/20/12 jam-task per hari kalender |

---

## 16. Rekomendasi penyusun

**Gerbang Fase 1: 2027-01-15 (kandidat B)**, dengan syarat:
1. CR baru yang tidak memblokir ditunda ke backlog sampai setelah gerbang (Q-5).
2. Jawaban Q-1–Q-4 dan gerbang bisnis K2 (PT-59/L-21, PT-62–PT-66) diusahakan sebelum 2026-12-15. ADR-032 diputuskan sebelum gelombang 0 berlanjut.
3. **Titik pantau 2026-12-11** (bukan gerbang): laporan `v` 2026-12-02 – 12-11, proyeksi ulang, dan keputusan PT-53. Bila `v` < 15, usulkan pindah ke C (2027-02-16). Bila `v` ≥ 28, tanggal dapat dimajukan.
4. Tanggal go-live baru tidak ditetapkan sekarang. Tanggal itu ditetapkan di gerbang dengan `v` terukur dan kemajuan jalur mobile (§10.2), sesuai CR-022.

Alasan memilih B: hanya skenario B yang menjaga go-live dalam jarak ±2–3 minggu dari 1 Maret 2027 tanpa mengandalkan laju yang belum pernah dicapai untuk task T1 korporat. Syaratnya, porsi kapasitas untuk scope terencana naik dari ±11% (minggu terakhir) ke ±45%. Hal itu bergantung pada keputusan user soal CR baru, bukan pada kemampuan teknis.

---

## 17. Keputusan tanggal user (2026-11-29)

- `[USER]` Telegram 2026-11-29 (setelah pertanyaan "apa yang membuat lama"): "saya mau kejar di 15 Desember 2026". Orkestrator menjawab bahwa ±937 jam-task dalam 16 hari (±58 per hari) tidak bisa dijanjikan, lalu menawarkan tiga pilihan.
- `[USER]` Telegram 2026-11-29 13:03: "A", yaitu "15 Des untuk prioritas utama, sisanya tetap mengejar 15 Jan. Prioritasnya: alur korporat inti (katalog, pesan, peserta, invoice, catat transfer, kehadiran) + BO kelola admin, keluhan, audit log". Ini menjawab Q-6: gerbang Fase 1 **2027-01-15** (kandidat B) `[KEPUTUSAN-540]`.

### 17.1 Set prioritas, target antara 2026-12-15 (bukan gerbang)

| Butir user | ID | BW |
| --- | --- | --- |
| Katalog | US-1905 | 12 |
| Pesan | US-1906 | 21 |
| Peserta | US-1907 (unggah daftar peserta) | 21 |
| Invoice | US-1909, ditambah email aplikasi korporat (outbox, templat invoice) | 21 + 12 |
| Catat transfer | US-1910, ditambah mutasi bank dan alokasi | 21 + 6 |
| ~~Kehadiran~~ | US-1912: **keluar dari set prioritas 2026-12-15** (D5 = A, `[KEPUTUSAN-1146]`); tetap wajib di Fase 1 sebelum gerbang 2027-01-15, sesudah US-1911 | ~~12~~ 0 |
| BO kelola admin | F1-T67 | 3 |
| BO keluhan | US-1104 | 12 |
| BO audit log | US-1502 | 12 |
| **Total** | | **±141** (semula ±153; US-1912 keluar, KEPUTUSAN-1146) |

Pembaruan 2026-12-05: user memutuskan D5 = A (`[USER]` Telegram 2026-12-05 23:35 UTC "D1 A, D5 A", `[KEPUTUSAN-1146]`): US-1912 keluar dari set prioritas target antara; tetap wajib di Fase 1 sebelum gerbang 2027-01-15 dan dikerjakan sesudah US-1911. Angka ±153 di bawah adalah perhitungan semula.

Pemetaan butir user ke ID dilakukan penyusun dari tabel §3 `[KEPUTUSAN-540]`. Undangan peserta (US-1908) tidak disebut user, jadi tidak masuk set prioritas.

±153 jam-task dalam 16 hari kalender (2026-11-30 – 12-15) butuh ±9,6 per hari, di atas laju 5 hari terakhir (±5,4) dan di bawah skenario B (20). Risiko set prioritas:
- US-1905 bergantung pada kanal harga rekanan CR-023. Q-4 dijawab user 2026-11-29 13:12: harga diisi staf Ruang Sehat lewat Backoffice saat onboarding rekanan `[KEPUTUSAN-547]`, sehingga master layanan dan harga rekanan (C8) dibangun di Backoffice sebelum katalog.
- US-1906/US-1909/US-1910 adalah modul kritis T1 (invoice B2B, mutasi bank) dan butuh review keamanan + DBA. Pengalaman F1-T101–F1-T103: 2–3 putaran.
- Gerbang bisnis K2 (PT-59/L-21, PT-62–PT-66) yang belum dijawab menjadi AC bertahap, bukan pemblokir target antara.

Titik pantau 2026-12-11 (§16 butir 3) tetap berlaku, ditambah laporan kemajuan set prioritas.

### 17.2 Keputusan user lanjutan (2026-11-29 – 11-30)

| Pertanyaan | Jawaban `[USER]` Telegram | Register |
| --- | --- | --- |
| Q-5 tunda CR tampilan | Tidak ditunda (2026-11-29 23:43, "B") | KEPUTUSAN-573 |
| Margin korporat | Sementara 10% hanya di demo (23:46, "A") | KEPUTUSAN-574 |
| Satuan harga | Per paket (2026-11-30 00:35, "B") | KEPUTUSAN-575 |
| Batas peserta paket | Minimal dan maksimal (00:43, "B") | KEPUTUSAN-576 |
| Pengelola master jenis layanan | Super Admin (01:04, "B") | KEPUTUSAN-577 |
| Pengisi layanan, harga, batas peserta rekanan | Super Admin, "agar satu pintu" (01:05, "C") | KEPUTUSAN-578 |
| Syarat tampil rekanan di katalog | Cukup status Aktif (01:24, "A") | KEPUTUSAN-579 |
| Audit pembukaan isi keluhan | Ya, E-05 (01:26, "A") | KEPUTUSAN-580 |
---

## 18. Catatan dampak dan rancangan C8 (master jenis layanan, pilihan layanan, harga rekanan) dan US-1905

Dibuat 2026-11-29 sebelum kode C8 (T1: harga dan margin, ADR-015). Dasar: CR-023 dan CR-024 `[DOK: backlog.md]`, `[KEPUTUSAN-547]` `[USER]` Telegram 2026-11-29 13:12, PRD US-1905, AB-10/AB-11a/AB-13/AB-80, KU-04, KU-08, DD A5.1/A6.1/A7.1/A20 dan §0.8. Keputusan implementasi bernomor `[KEPUTUSAN-548]`–`[KEPUTUSAN-555]` di `docs/decision-log.md`.

### 18.1 Model data (a)

Yang sudah dirancang di DD dan yang belum:

| Kebutuhan | Keadaan di DD v1.5 dan migrasi | Tindakan |
| --- | --- | --- |
| Rekanan | `partner` (A5.1) dirancang lengkap, **belum ada migrasi** (US-205 belum dikerjakan) | Dibuat sesuai A5.1 apa adanya sebagai dependensi. Tanpa endpoint tulis (pendaftaran rekanan tetap milik US-205) |
| Margin per rekanan | `margin_rule` (A6.1, pola §0.8) dirancang, **belum ada migrasi** | Dibuat sesuai A6.1. Tanpa endpoint tulis (milik US-809/C2, sub-peran Keuangan). Tanpa baris = rekanan tidak tampil (gagal-tertutup) |
| Master jenis layanan | **Tidak ada** di DD. A7.1 `partner_service` adalah salinan layanan dari sistem rekanan (`external_id`, `synced_at`), bertentangan dengan CR-023 | Tabel baru `service_type` (kelas M) |
| Rekanan memilih layanan | Tidak ada | Tabel baru `partner_service_offer` (kelas M) |
| Harga rekanan per layanan | A7.1 menyimpan satu `partner_price_idr` yang ditimpa sinkron | Tabel baru `partner_service_price` (kelas M berlaku-mulai, §0.8): setiap perubahan baris baru, baris yang sudah berlaku tidak dapat diubah atau dihapus (trigger `util.fn_effective_row_lock`), riwayat tersedia tanpa membaca audit |

Pola yang dipakai semuanya sudah ada standarnya: kelas M dengan soft delete (ADR-003), pola berlaku-mulai DD §0.8 (sama dengan `margin_rule`), UUIDv7 (ADR-002), snake_case (ADR-001). **Tidak ada pola baru, jadi tidak perlu ADR.** Nasib A7.1 `partner_service` dan A20 `corporate_package` (salinan lewat API) untuk EP-04/EP-06/EP-09 belum dianalisis; analisis dampak CR-023 yang dijadwalkan di backlog belum dikerjakan. Ini dicatat sebagai TD-90, bukan diputuskan di sini.

Rancangan kolom (rincian final di migrasi `20261130100000` dan DD A7.8–A7.10):
- `service_type`: `code` (unik di antara yang belum terhapus), `name`, `description`, `package_kind` (NULL = bukan paket korporat; selain itu `mass_vaccination`, `mass_mcu`, `mass_lab`, nilai dari DD A20). Granularitas master (jenis atau item pemeriksaan) `[TIDAK DIKETAHUI]` (CR-023); struktur ini tidak mengunci jawabannya.
- `partner_service_offer`: `partner_id`, `service_type_id`, `onsite_available`. Unik per rekanan dan jenis layanan yang belum terhapus.
- `partner_service_price`: `partner_service_offer_id`, `price_idr` (bigint, `>= 0`, harga rekanan per satuan), `effective_from`. Harga yang berlaku = baris dengan `effective_from <= now()` terbesar yang belum terhapus. Perubahan harga lewat API selalu berlaku segera; tanggal berlaku mendatang tidak dibangun (TD-92).

Harga ke HR dihitung server: harga rekanan + margin per satuan, margin persen dibulatkan ke Rupiah penuh terdekat (setengah ke atas) (AB-11a, AB-80). Margin tidak pernah ada di respons katalog (AB-13). Pajak tidak termasuk dan tampil sebagai baris terpisah di ringkasan pesanan (US-1906 AC1, AB-10a).

### 18.2 AC5 US-1905 bertentangan dengan CR-023 dan KEPUTUSAN-547 (b)

US-1905 AC5 berbunyi "rekanan mengirim paket dan harga lewat Partner Integration API ... harga tidak dapat diisi lewat portal rekanan (K-04 opsi a)". AB-80 dan BR-138 juga menyebut harga rekanan masuk lewat integrasi. Itu keputusan CR-021 `[USER] C21-P4`. CR-023 (`[USER]` 2026-11-20 "R") mengubahnya: jenis layanan dari master Ruang Sehat dan harga ditetapkan per rekanan per layanan, bukan dari API. `[KEPUTUSAN-547]` (2026-11-29, terbaru) menetapkan staf Ruang Sehat mengisinya lewat Backoffice saat onboarding, bukan portal rekanan. Yang paling baru berlaku: **AC5 dinyatakan direvisi oleh CR-023 dan KEPUTUSAN-547, dan API itu tidak dibangun** `[KEPUTUSAN-549]`. Penyelarasan teks PRD (AC5, AB-80, BR-138, DD A20 `corporate_package`) menjadi tugas dokumen orkestrator; task ini menandai revisi di backlog.

### 18.3 Butir `[TIDAK DIKETAHUI]` dan perlakuannya (c)

| Butir | Sumber | Perlakuan (CR-047 §13 kategori 2: struktur dibangun, perilaku yang belum diputuskan ditolak gagal-tertutup) |
| --- | --- | --- |
| Besaran margin korporat | PT-62, PT-17 | Tidak ada nilai bawaan dan tidak diisi. Tabel `margin_rule` ada, tanpa endpoint tulis. Rekanan tanpa margin berlaku tidak tampil di katalog (US-809 AC3). Margin 0 sah bila kelak diisi |
| Satuan harga | PT-62 | **Dijawab user (Telegram 2026-11-30 00:35, `[KEPUTUSAN-575]`): harga katalog korporat per paket (satu harga untuk satu kegiatan), bukan per peserta.** Layar web korporat memakai label "Harga per paket"; kolom dan nama API (`unit_price_idr`, harga rekanan "per satuan") tidak diubah di task ini. **Kapasitas paket dijawab user (Telegram 2026-11-30 00:43, `[KEPUTUSAN-576]`): setiap paket punya peserta minimum dan maksimum, diisi Super Admin (KEPUTUSAN-578) bersama harga saat memilih layanan rekanan.** Disimpan di `partner_service_price` (riwayat berlaku-mulai bersama harga), CHECK min >= 1, max >= min, max <= 100000; tampil di katalog sebagai "peserta X–Y orang". Pesanan (US-1906) wajib memvalidasi jumlah peserta di server (TD-92) |
| Peserta minimum dan maksimum | PT-62 | **Dijawab user (KEPUTUSAN-576): kolom `min_participants` dan `max_participants` ada di `partner_service_price`** (CHECK min >= 1, max >= min, max <= 100000), diisi Super Admin bersama harga dan tampil di katalog. Penegakan pada pesanan (jumlah peserta terhadap min/maks) oleh US-1906 di server (TD-92) |
| Sub-peran pengelola master jenis layanan | CR-047 §3.3 C8, CR-023 | **Dijawab user (Telegram 2026-11-30 01:04, `[KEPUTUSAN-577]`): hanya Super Admin yang menambah, mengubah, dan menghapus jenis layanan; membaca daftar tetap untuk semua admin.** Menggantikan jalur konfigurasi `SERVICE_MASTER_SUB_ROLES` (KEPUTUSAN-551): kini kebijakan statis, konfigurasi dan kode `4030501` dihapus (TD-91 selesai). Harga per rekanan juga hanya Super Admin (KEPUTUSAN-578, menggantikan KEPUTUSAN-550) |
| Sub-peran yang mengisi pilihan layanan, harga, dan kapasitas paket rekanan | tidak ada keputusan eksplisit di PRD; US-205 AC1: Verifikator mendaftarkan rekanan saat onboarding | **Dijawab user (Telegram 2026-11-30 01:05, `[KEPUTUSAN-578]`, menggantikan KEPUTUSAN-550): hanya Super Admin, satu pintu, rekanan mengikuti aturan Ruang Sehat.** Kebijakan statis `Policy::rs_admin(&[SuperAdmin])` untuk `/backoffice/v1/partners*`; Verifikator dan sub-peran lain 403. Ketegangan dengan US-205 AC1 (Verifikator onboarding rekanan): keputusan user KEPUTUSAN-578, PRD diselaraskan (TD-90); US-205 tetap milik Verifikator untuk pendaftaran dan verifikasi rekanan, sedangkan layanan dan harganya milik Super Admin |
| Syarat tampil di katalog korporat selain margin dan harga berlaku | US-205 AC2 (untuk pasien: izin, margin, integrasi Aktif); US-1905 AC3 hanya menyebut rekanan nonaktif | Rekanan tampil bila `lifecycle_status = active`; `integration_status` TIDAK disyaratkan (harga tidak lagi lewat integrasi). Diberi label `[KEPUTUSAN-552]`, **dikonfirmasi user (KEPUTUSAN-579)** |
| Layanan tanpa `package_kind` | — | Tidak tampil di katalog korporat |

Penolakan dilakukan di kebijakan endpoint dan di use case (pertahanan berlapis): kebijakan statis di middleware, dan use case master dan harga rekanan memeriksa sub-peran Super Admin lagi (`403` `4030001`). Test negatif: perusahaan tidak Aktif ditolak, sub-peran tak berhak ditolak, rekanan nonaktif tersembunyi, margin belum diputuskan menyembunyikan rekanan, isolasi tenant.

### 18.4 Cakupan dan batas task

Di dalam: tabel `partner`, `margin_rule`, `service_type`, `partner_service_offer`, `partner_service_price`; modul backend `catalog` (backoffice dan `/v1/corporate/catalog`); halaman backoffice `/layanan-master` dan `/rekanan-layanan` (tanpa mengubah navigasi); halaman `/katalog` di `web/korporat`; OpenAPI; test.
Di luar: pendaftaran dan verifikasi rekanan (US-205), endpoint margin (US-809), pemesanan (US-1906), analisis dampak CR-023 atas EP-04/06/09 (TD-90), tanggal berlaku harga mendatang (TD-92).

### 18.5 Hasil implementasi (commit `6a0bce0`)

- Backend: modul `catalog` (`apps/rs-backend/src/modules/catalog/`), migrasi `20261130100000_catalog_service_master_partner_price.sql`, kode respons `4090501`/`4090502`/`4090503` (docs/05-response-codes.md modul `05`; `4030501` dihentikan, KEPUTUSAN-577), OpenAPI `backoffice.json` dan `korporat.json`.
- Web: `/layanan-master` dan `/rekanan-layanan` di web backoffice (navigasi tidak diubah, tautan menunggu orkestrator), `/katalog` di web korporat (menu lima item keputusan user tidak diubah; tautan masuk menunggu keputusan user).
- AC US-1905: AC1–AC4 terpenuhi di tingkat API dan web; AC5 direvisi (§18.2). AC bertahap gagal-tertutup: hanya besaran margin yang masih belum diputuskan (rekanan tanpa margin tidak tampil); satuan harga (per paket), kapasitas paket, dan pengelola master/harga (Super Admin) sudah diputuskan user (§18.3).
- Review T1 (code-reviewer, keamanan, DBA) menyusul; keputusan user KEPUTUSAN-575 sampai KEPUTUSAN-578 sudah diterapkan.
